//! Files Git reads for attributes and ignore rules.
//!
//! Reading a FIFO can block forever. Resolve paths once, then check their
//! current file types before each command that reads them.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::FileTypeExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;

use wiki_pytext::path;

use crate::child::RunChildError;
use crate::context::Context;
use crate::git;
use crate::git::Git;
use crate::walk;

/// A category of rules Git reads for a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// `.gitattributes`, `info/attributes` and `core.attributesFile`.
    Attributes,
    /// `.gitignore`, `info/exclude` and `core.excludesFile`.
    Ignores,
}

/// A FIFO that could block Git waiting for a writer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Cannot read {shown} (not a regular file).")]
pub struct IrregularInput {
    /// The file relative to the requested path, or as Git names it outside
    /// the worktree.
    pub shown: String,
}

/// A failure checking Git's inputs or running the command.
#[derive(Debug, thiserror::Error)]
pub enum InputError {
    /// A file Git would read is a FIFO.
    #[error(transparent)]
    NotFile(#[from] IrregularInput),
    /// A startup failure, I/O error or interrupt from [`Git::run`].
    #[error(transparent)]
    Git(#[from] RunChildError),
}

/// The files Git reads for a path inside a worktree.
///
/// Outside a worktree there are no inputs to check. Global files are
/// resolved on demand by [`Self::resolve_personal`].
#[derive(Debug)]
pub struct GitInputs {
    worktree: Option<Worktree>,
}

impl GitInputs {
    /// Resolves Git's inputs from the nearest existing folder at or above
    /// `path`. This allows `init` to check a wiki before creating it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Git::run`] when running `git rev-parse`.
    ///
    /// # Panics
    ///
    /// Panics if neither `path` nor any ancestor is an existing folder.
    pub fn resolve(git: &Git, path: &Path, context: Context<'_>) -> Result<Self, RunChildError> {
        let start = git::existing_ancestor(path);
        let args = [
            "rev-parse",
            "--is-inside-work-tree",
            "--show-cdup",
            "--git-path",
            "info",
        ];
        let worktree = git
            .read(start, &args, context)?
            .and_then(|output| Worktree::from_rev_parse(path, start, &output));
        Ok(Self { worktree })
    }

    pub(super) fn is_in_worktree(&self) -> bool {
        self.worktree.is_some()
    }

    /// Resolves the user's global files once per worktree lookup.
    ///
    /// Git uses the last value of each config key and resolves relative
    /// paths from the worktree root. The defaults are `attributes` and
    /// `ignore` in `$XDG_CONFIG_HOME/git` or `~/.config/git`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Git::run`] when running `git config`.
    pub fn resolve_personal(&self, git: &Git, context: Context<'_>) -> Result<(), RunChildError> {
        let Some(tree) = &self.worktree else {
            return Ok(());
        };
        if tree.personal.get().is_some() {
            return Ok(());
        }
        let args = [
            "config",
            "-z",
            "--path",
            "--get-regexp",
            r"^core\.(attributesfile|excludesfile)$",
        ];
        let output = git
            .stdout(&tree.start, &args, None, context)?
            .unwrap_or_default();
        let personal = tree.personal_files(git, &output);
        tree.personal.get_or_init(|| personal);
        Ok(())
    }

    /// Checks the files of `kind` that Git would read for `folders`.
    ///
    /// Checks from the worktree root down to the starting folder, then the
    /// requested folders in order, then the repository's private file. If
    /// `personal` is set, also checks the resolved global file, if any.
    ///
    /// # Errors
    ///
    /// Returns [`IrregularInput`] for the first FIFO or link to one. Git
    /// treats directories as absent and reads the null device as empty.
    /// Files whose metadata cannot be read are left to Git.
    pub fn refuse<F: AsRef<[u8]>>(
        &self,
        kind: Input,
        folders: &[F],
        personal: bool,
    ) -> Result<(), IrregularInput> {
        let Some(tree) = &self.worktree else {
            return Ok(());
        };
        let filename = match kind {
            Input::Attributes => ".gitattributes",
            Input::Ignores => ".gitignore",
        };
        // Let the kernel resolve each `..` so a symlink in the starting
        // path cannot move the check to another folder.
        for up in (0..=tree.depth).rev() {
            let name = format!("{}{filename}", "../".repeat(up));
            if is_fifo(&tree.start.join(&name)) {
                return Err(IrregularInput {
                    shown: format!("{}{name}", tree.lead),
                });
            }
        }
        for folder in folders {
            let file = Path::new(OsStr::from_bytes(folder.as_ref())).join(filename);
            if is_fifo(&tree.path.join(&file)) {
                return Err(IrregularInput {
                    shown: path::diagnostic(&file).into_owned(),
                });
            }
        }
        let (private, shown) = tree.private.get(kind);
        if is_fifo(private) {
            return Err(IrregularInput {
                shown: shown.clone(),
            });
        }
        if personal
            && let Some(files) = tree.personal.get()
            && let Some(file) = files.get(kind)
            && is_fifo(file)
        {
            return Err(IrregularInput {
                shown: path::diagnostic(file).into_owned(),
            });
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Worktree {
    /// The requested path, which may not exist yet.
    path: PathBuf,
    /// The existing folder where Git runs.
    start: PathBuf,
    /// One `../` per missing component, for diagnostics relative to `path`.
    lead: String,
    /// The number of folders from `start` up to the worktree root.
    depth: usize,
    top: PathBuf,
    /// Each private file's location and its spelling in diagnostics.
    private: RuleFiles<(PathBuf, String)>,
    personal: OnceLock<RuleFiles<Option<PathBuf>>>,
}

impl Worktree {
    fn from_rev_parse(path: &Path, start: &Path, output: &[u8]) -> Option<Self> {
        // Only the first two fields are line-oriented. The shared info
        // directory of a linked worktree can itself contain newlines.
        let mut lines = output.splitn(3, |&byte| byte == b'\n');
        // Inside the Git directory itself there is no worktree root.
        if lines.next()? != b"true" {
            return None;
        }
        let cdup = Path::new(OsStr::from_bytes(lines.next()?));
        let lead = "../".repeat(
            path.ancestors()
                .take_while(|&folder| folder != start)
                .count(),
        );
        let info = Path::new(OsStr::from_bytes(lines.next()?));
        let private_file = |name: &str| {
            let file = info.join(name);
            let shown = path::diagnostic(&Path::new(&lead).join(&file)).into_owned();
            (start.join(file), shown)
        };
        let private = RuleFiles {
            attributes: private_file("attributes"),
            ignores: private_file("exclude"),
        };
        Some(Self {
            path: path.to_path_buf(),
            start: start.to_path_buf(),
            lead,
            depth: cdup.components().count(),
            top: start.join(cdup),
            private,
            personal: OnceLock::new(),
        })
    }

    fn personal_files(&self, git: &Git, output: &[u8]) -> RuleFiles<Option<PathBuf>> {
        let mut attributes = None;
        let mut ignores = None;
        // With `-z`, only the first newline separates key and value. A
        // configured file name can itself contain newlines.
        for entry in output.split(|&byte| byte == 0) {
            let mut parts = entry.splitn(2, |&byte| byte == b'\n');
            let key = parts.next().unwrap_or_default();
            let value = parts.next().filter(|value| !value.is_empty());
            match key {
                b"core.attributesfile" => attributes = value,
                b"core.excludesfile" => ignores = value,
                _ => {}
            }
        }
        let config_home = match git.var("XDG_CONFIG_HOME") {
            Some(home) if !home.is_empty() => Some(PathBuf::from(home)),
            _ => git
                .var("HOME")
                .filter(|home| !home.is_empty())
                .map(|home| Path::new(home).join(".config")),
        };
        let resolve = |value: Option<&[u8]>, default: &str| match value {
            Some(value) => Some(self.top.join(OsStr::from_bytes(value))),
            None => config_home
                .as_ref()
                .map(|home| home.join("git").join(default)),
        };
        RuleFiles {
            attributes: resolve(attributes, "attributes"),
            ignores: resolve(ignores, "ignore"),
        }
    }
}

#[derive(Debug)]
struct RuleFiles<T> {
    attributes: T,
    ignores: T,
}

impl<T> RuleFiles<T> {
    fn get(&self, kind: Input) -> &T {
        match kind {
            Input::Attributes => &self.attributes,
            Input::Ignores => &self.ignores,
        }
    }
}

fn is_fifo(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.file_type().is_fifo())
}

/// Returns the named folders and their ancestors below the root, sorted
/// and deduplicated.
pub(crate) fn enclosing_folders<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> Vec<Vec<u8>> {
    let mut seen = HashSet::new();
    for mut name in names {
        while !name.is_empty() && seen.insert(name) {
            name = walk::parent(name);
        }
    }
    let mut folders: Vec<Vec<u8>> = seen.into_iter().map(<[u8]>::to_vec).collect();
    folders.sort_unstable();
    folders
}
