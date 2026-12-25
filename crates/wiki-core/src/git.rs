//! Git invocation, repository discovery and rule files.

use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use wiki_pytext::path;
use wiki_pytext::text;

use crate::child;
use crate::child::Finished;
use crate::child::RunChildError;
use crate::context::Context;
use crate::timing::Stage;

mod ignore;
mod inputs;

pub use crate::git::ignore::FolderFence;
pub use crate::git::ignore::IgnoreProbe;
pub(crate) use crate::git::ignore::candidate_folders;
pub use crate::git::ignore::check_ignore;
pub(crate) use crate::git::ignore::gitignore_matches;
pub use crate::git::ignore::probe_gitignore_fence;
pub(crate) use crate::git::ignore::push_candidate;
pub use crate::git::inputs::GitInputs;
pub use crate::git::inputs::Input;
pub use crate::git::inputs::InputError;
pub use crate::git::inputs::IrregularInput;
pub(crate) use crate::git::inputs::enclosing_folders;

/// Git variables the caller may use to bound discovery and suppress index locks.
const RESTRICTING: [&str; 2] = ["GIT_CEILING_DIRECTORIES", "GIT_OPTIONAL_LOCKS"];

/// Git 2.38 and later refuse to discover a bare repository inside a checkout.
/// Its committed config could otherwise run commands such as `core.fsmonitor`.
pub(crate) const OPTIONS: [&str; 2] = ["-c", "safe.bareRepository=explicit"];

/// Runs Git in the repository enclosing each command's working folder.
///
/// A hook can export `GIT_DIR` and other settings that would redirect reads
/// or writes. Children inherit only `GIT_CEILING_DIRECTORIES` and
/// `GIT_OPTIONAL_LOCKS` among `GIT_*` variables. The first value of each
/// variable wins, as in Python's `os.environ`.
#[derive(Debug, Clone)]
pub struct Git {
    env: Vec<(OsString, OsString)>,
    inputs: Arc<InputCache>,
}

/// Clones share the rule files resolved for each path during a run.
type InputCache = Mutex<HashMap<PathBuf, Arc<GitInputs>>>;

impl Git {
    /// Creates a Git runner from the environment of this run.
    pub fn new(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        let mut seen = HashSet::new();
        let env = vars
            .into_iter()
            .filter(|(name, _)| {
                (!name.as_bytes().starts_with(b"GIT_")
                    || RESTRICTING.iter().any(|kept| name == kept))
                    && seen.insert(name.clone())
            })
            .collect();
        Self {
            env,
            inputs: Arc::default(),
        }
    }

    /// Resolves the attribute and ignore files for `path`, including global
    /// files when `personal` is set.
    ///
    /// Only worktree lookups are cached so a repository created during this
    /// run is visible on the next call.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Git::run`] during repository or config lookup.
    ///
    /// # Panics
    ///
    /// Panics if neither `path` nor any ancestor is an existing folder.
    pub fn inputs(
        &self,
        path: &Path,
        personal: bool,
        context: Context<'_>,
    ) -> Result<Arc<GitInputs>, RunChildError> {
        let mut cached = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        let inputs = match cached.get(path) {
            Some(inputs) => Arc::clone(inputs),
            None => {
                let inputs = Arc::new(GitInputs::resolve(self, path, context)?);
                if inputs.is_in_worktree() {
                    cached.insert(path.to_path_buf(), Arc::clone(&inputs));
                }
                inputs
            }
        };
        if personal {
            inputs.resolve_personal(self, context)?;
        }
        Ok(inputs)
    }

    /// Runs Git with `args` in `cwd` and sends `input` to stdin.
    ///
    /// Returns `None` only when the search for Git ends with a missing file.
    /// The caller interprets the exit status, including nonzero codes that
    /// convey a result.
    ///
    /// # Errors
    ///
    /// Returns [`RunChildError::Spawn`] for other execution failures,
    /// [`RunChildError::Io`] for fork, pipe, worker or wait failures, and
    /// [`RunChildError::Interrupted`] when the caller stops the run.
    pub fn run<A: AsRef<OsStr>>(
        &self,
        cwd: &Path,
        args: &[A],
        input: Option<Vec<u8>>,
        context: Context<'_>,
    ) -> Result<Option<Finished>, RunChildError> {
        // NOTE: With `-C`, a missing folder is a Git exit status. Setting the
        // child's working directory would make it look like a missing binary.
        let mut argv: Vec<&OsStr> = OPTIONS.iter().map(OsStr::new).collect();
        argv.extend([OsStr::new("-C"), cwd.as_os_str()]);
        argv.extend(args.iter().map(AsRef::as_ref));
        let ran = context.time(
            || Stage::Git {
                args: args
                    .iter()
                    .map(|arg| arg.as_ref().to_string_lossy().into_owned())
                    .collect(),
            },
            || child::run("git", &argv, &self.env, input, context),
        );
        match ran {
            Err(RunChildError::Spawn { error, .. }) if error.kind() == io::ErrorKind::NotFound => {
                Ok(None)
            }
            ran => ran.map(Some),
        }
    }

    /// Returns stdout with Python's `str.strip` whitespace removed from
    /// both ends, preserving undecodable bytes.
    ///
    /// A missing Git binary or an unsuccessful exit gives `None`. A
    /// successful read of an empty value gives `Some` with an empty buffer.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Git::run`].
    pub fn read<A: AsRef<OsStr>>(
        &self,
        cwd: &Path,
        args: &[A],
        context: Context<'_>,
    ) -> Result<Option<Vec<u8>>, RunChildError> {
        Ok(self
            .stdout(cwd, args, None, context)?
            .map(|bytes| strip(&bytes).to_vec()))
    }

    /// Returns raw stdout only on success. Paths and binary records can
    /// contain significant leading or trailing whitespace.
    pub(crate) fn stdout<A: AsRef<OsStr>>(
        &self,
        cwd: &Path,
        args: &[A],
        input: Option<Vec<u8>>,
        context: Context<'_>,
    ) -> Result<Option<Vec<u8>>, RunChildError> {
        Ok(self
            .run(cwd, args, input, context)?
            .filter(|finished| finished.status.success())
            .map(|finished| finished.stdout))
    }

    fn var(&self, name: &str) -> Option<&OsStr> {
        self.env
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, value)| value.as_os_str())
    }

    /// Callers check the starting folder separately, even if it is a ceiling.
    fn ancestors_below_ceiling<'p>(&self, path: &'p Path) -> impl Iterator<Item = &'p Path> {
        let ceilings = ceilings(self.var("GIT_CEILING_DIRECTORIES").unwrap_or_default());
        path.ancestors()
            .skip(1)
            .take_while(move |&ancestor| !ceilings.iter().any(|ceiling| ceiling == ancestor))
    }
}

/// Detects an enclosing repository without running Git.
///
/// Starts at the resolved `root` and stops before a discovery ceiling or
/// a change of filesystem. [`Git::new`] strips `GIT_DISCOVERY_ACROSS_FILESYSTEM`.
pub fn in_repository(git: &Git, root: &Path) -> bool {
    if root.join(".git").exists() {
        return true;
    }
    // The root may not exist yet. Use the nearest existing ancestor's device.
    let root_device = root.ancestors().find_map(device);
    for ancestor in git.ancestors_below_ceiling(root) {
        if device(ancestor).is_some_and(|found| Some(found) != root_device) {
            return false;
        }
        if ancestor.join(".git").exists() {
            return true;
        }
    }
    false
}

/// Lists every repository enclosing the resolved `path`, innermost first.
///
/// The caller runs Git in each folder containing a `.git` entry, so no
/// individual discovery needs to cross a mount point.
pub(crate) fn repository_folders(git: &Git, path: &Path) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if path.join(".git").exists() {
        folders.push(path.to_path_buf());
    }
    for ancestor in git.ancestors_below_ceiling(path) {
        if ancestor.join(".git").exists() {
            folders.push(ancestor.to_path_buf());
        }
    }
    folders
}

/// Returns the nearest existing folder for a wiki that may not exist yet.
pub(crate) fn existing_ancestor(path: &Path) -> &Path {
    path.ancestors()
        .find(|ancestor| ancestor.is_dir())
        .expect("a wiki's root should lie below the root of the file system")
}

fn device(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|metadata| metadata.dev())
}

/// Git resolves absolute ceiling entries until the first empty entry.
fn ceilings(value: &OsStr) -> Vec<PathBuf> {
    let mut ceilings = Vec::new();
    let mut resolve = true;
    for entry in value.as_bytes().split(|&byte| byte == b':') {
        if entry.is_empty() {
            resolve = false;
            continue;
        }
        let ceiling = Path::new(OsStr::from_bytes(entry));
        if !ceiling.is_absolute() {
            continue;
        }
        if resolve {
            ceilings.extend(path::realpath(ceiling, Path::new("/")).ok());
        } else if !opens_with_two_separators(ceiling) {
            ceilings.push(ceiling.to_path_buf());
        }
    }
    ceilings
}

/// Python's `pathlib` treats exactly two leading slashes as a distinct
/// anchor. A literal ceiling with that anchor cannot match a resolved root.
fn opens_with_two_separators(path: &Path) -> bool {
    let bytes = path.as_os_str().as_bytes();
    bytes.starts_with(b"//") && !bytes.starts_with(b"///")
}

/// Invalid bytes survive Python's `os.fsdecode` as non-whitespace surrogates.
/// Only valid text at the outer edges can be stripped.
pub(crate) fn strip(output: &[u8]) -> &[u8] {
    let mut chunks = output.utf8_chunks();
    let Some(first) = chunks.next() else {
        return output;
    };
    if first.invalid().is_empty() {
        return text::strip(first.valid()).as_bytes();
    }
    let start = first.valid().len() - text::lstrip(first.valid()).len();
    let trailing = match chunks.last() {
        Some(last) if last.invalid().is_empty() => {
            last.valid().len() - text::rstrip(last.valid()).len()
        }
        _ => 0,
    };
    &output[start..output.len() - trailing]
}
