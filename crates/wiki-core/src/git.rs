//! Git as the engine runs it: the helper every git call goes through, as
//! v1's `wiki/util/git.py` runs git, and the gitignore fence, which v1's
//! `Wiki` reads from one `git check-ignore` (`_check_ignore`).
//!
//! What a repository ignores is not wiki content, so the paths its ignore
//! rules match are an exclusion source beside `exclude.patterns`. A path is
//! matched by the patterns alone (`--no-index`), so a file that was tracked
//! all the same reads as fenced, and the user's own excludes file is left
//! out, so the fence is the repository's own and reads the same on every
//! clone.

use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::FileTypeExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::PoisonError;

use wiki_pytext::path;
use wiki_pytext::text;

use crate::child;
use crate::child::Finished;
use crate::child::RunChildError;
use crate::context::Context;
use crate::timing::Stage;
use crate::walk;
use crate::walk::INDEX;

/// The variables a caller sets to restrict git around the wiki, a discovery
/// ceiling and a lock-free read, which pass the scrub of git's variables.
const RESTRICTING: [&str; 2] = ["GIT_CEILING_DIRECTORIES", "GIT_OPTIONAL_LOCKS"];

/// The options every git call takes, as v1's `_GIT_OPTIONS`: git refuses a
/// bare repository it finds on its own, as a clone can commit one's files,
/// whose config names commands git runs, such as `core.fsmonitor`. git before
/// 2.38 ignores the setting.
pub(crate) const OPTIONS: [&str; 2] = ["-c", "safe.bareRepository=explicit"];

/// The arguments of the fence's probe: a lock-free read of the patterns
/// alone, with the user's own excludes file left out, of NUL-separated
/// paths on stdin.
const CHECK_IGNORE: [&str; 7] = [
    "--no-optional-locks",
    "-c",
    "core.excludesFile=/dev/null",
    "check-ignore",
    "-z",
    "--stdin",
    "--no-index",
];

/// How the engine runs git: in the run's environment, less the variables
/// that would point git at another repository.
///
/// The repository a command answers from is the one that encloses the
/// folder it runs in, never one the environment names: a git hook exports
/// `GIT_DIR`, and a caller may export one that names another repository, and
/// either would answer from that repository or change it. Every variable of
/// git but `GIT_CEILING_DIRECTORIES` and `GIT_OPTIONAL_LOCKS` is dropped:
/// those two only restrict git, so they pass and still hold. A name the
/// environment holds twice keeps its first value, as Python's `os.environ`
/// does.
#[derive(Debug, Clone)]
pub struct Git {
    /// The environment of each child.
    env: Vec<(OsString, OsString)>,
    /// The files git reads each path's attributes and ignore rules from,
    /// resolved once for the run ([`Git::inputs`]).
    inputs: Arc<Inputs>,
}

/// The files git reads the rules of each path a run asks about from, by
/// the path.
type Inputs = Mutex<HashMap<PathBuf, Arc<GitInputs>>>;

impl Git {
    /// Creates the helper of a run whose environment is `vars`.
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

    /// Returns the files git reads the attributes and ignore rules of
    /// `path` from, as v1's `Wiki._git_inputs` caches them for a run:
    /// resolved by the first call for `path` that a repository answers, and
    /// shared by the clones of this helper, so a run that makes the
    /// repository finds it. The global files are resolved too where
    /// `personal` asks for them, once.
    ///
    /// # Errors
    ///
    /// Returns [`RunChildError`] where git cannot be started for a reason
    /// other than a missing file (see [`Git::run`]), where a pipe fails, or
    /// where `context` asks the run to stop.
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
                if inputs.depth.is_some() {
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

    /// Runs git with `args` in the folder `cwd`, writes `input` to its
    /// stdin, and returns how it ended and what it wrote, as v1's `_git`
    /// does with `raw=True`.
    ///
    /// The status is the caller's to judge. A missing git, a search of the
    /// `PATH` that ends on a missing file, is no error: it returns `None`,
    /// as a failed command reads to a caller that reads its status, so the
    /// caller degrades to what it does without git, as v1 does on Python's
    /// `FileNotFoundError` alone.
    ///
    /// # Errors
    ///
    /// Returns [`RunChildError`] where the search ends on any other failure,
    /// where a pipe fails, or where `context` asks the run to stop.
    pub fn run<A: AsRef<OsStr>>(
        &self,
        cwd: &Path,
        args: &[A],
        input: Option<Vec<u8>>,
        context: Context<'_>,
    ) -> Result<Option<Finished>, RunChildError> {
        // NOTE: The folder is git's `-C`, as v1 hands it over, not the
        // child's working folder: a folder that is gone is then git's own
        // failure, which the caller judges by the status, where a working
        // folder that is gone fails the start, as a missing git does.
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

    /// Runs a git command that reads, in the folder `cwd`, and returns what
    /// it wrote on stdout, or `None` where it fails or git is missing, as
    /// v1's `_git` does with `check=False` and its `_git_read` at a wiki's
    /// root.
    ///
    /// The answer is v1's text as `os.fsencode` gives it back: the bytes of
    /// stdout without the white space Python's `str.strip` removes at either
    /// end of their `os.fsdecode`.
    ///
    /// # Errors
    ///
    /// Returns [`RunChildError`] where git cannot be started for a reason other
    /// than a missing file (see [`Git::run`]), where a pipe fails, or where
    /// `context` asks the run to stop.
    pub fn read<A: AsRef<OsStr>>(
        &self,
        cwd: &Path,
        args: &[A],
        context: Context<'_>,
    ) -> Result<Option<Vec<u8>>, RunChildError> {
        let finished = self.run(cwd, args, None, context)?;
        Ok(finished
            .filter(|finished| finished.status.success())
            .map(|finished| strip(&finished.stdout).to_vec()))
    }

    /// Returns the value of `GIT_CEILING_DIRECTORIES` the children get.
    fn ceiling_directories(&self) -> Option<&OsStr> {
        self.var("GIT_CEILING_DIRECTORIES")
    }

    /// Returns the value of the variable `name` the children get.
    fn var(&self, name: &str) -> Option<&OsStr> {
        self.env
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, value)| value.as_os_str())
    }
}

/// A kind of file git reads a path's rules from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// Its attributes: `.gitattributes`, `info/attributes` and
    /// `core.attributesFile`.
    Attributes,
    /// Its ignore patterns: `.gitignore`, `info/exclude` and
    /// `core.excludesFile`.
    Ignores,
}

impl Input {
    /// Returns the position of the kind in the files of [`GitInputs`].
    fn slot(self) -> usize {
        match self {
            Self::Attributes => 0,
            Self::Ignores => 1,
        }
    }
}

/// A file git reads for a run that is a FIFO, whose read would wait for a
/// writer, in the words the settings file is refused in.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Cannot read {shown} (not a regular file).")]
pub struct IrregularInput {
    /// The file, relative to the path it is read for, or as git names it
    /// outside the worktree.
    pub shown: String,
}

/// The failure of a git call that first judges the files git reads for it.
#[derive(Debug, thiserror::Error)]
pub enum InputError {
    /// A file git would read is a FIFO.
    #[error(transparent)]
    NotFile(#[from] IrregularInput),
    /// git cannot be started for a reason other than a missing file (see
    /// [`Git::run`]), a pipe to it fails, or the run was asked to stop.
    #[error(transparent)]
    Git(#[from] RunChildError),
}

/// The files git reads the attributes and ignore rules of a path from, as
/// v1's `GitInputs` resolves them.
///
/// git's read of a FIFO waits for a writer, so a git command that reads one
/// would hang: [`GitInputs::refuse`] judges a kind of these files first. git
/// reads the null device, which switches a global file off, as empty, and a
/// folder as no rules, so only a FIFO is refused. git reads the
/// `.gitattributes` and `.gitignore` of the repository's top folder and of
/// each folder down to the folder of each path it looks at, the repository's
/// own `info/attributes` and `info/exclude`, and the user's global
/// `core.attributesFile` and `core.excludesFile` (by default `attributes` and
/// `ignore` under `$XDG_CONFIG_HOME/git`, else `~/.config/git`). Their names
/// are resolved from one `git rev-parse`, and the global files' from one
/// `git config` where a caller asks for them
/// ([`GitInputs::resolve_personal`]); each judgment looks at the disk afresh.
/// The path may not exist yet, as at `init`: the nearest folder that does
/// answers for it. Outside a repository there is nothing to judge, and a file
/// that cannot be looked at is left to git.
#[derive(Debug)]
pub struct GitInputs {
    /// The path the files are read for.
    path: PathBuf,
    /// The nearest folder that exists, the path itself or a folder above it.
    start: PathBuf,
    /// The `../` of each name from the path up to `start`.
    lead: String,
    /// The folders from `start` up to the repository's top folder, or
    /// `None` outside a worktree.
    depth: Option<usize>,
    /// The repository's top folder, as `start` reaches it.
    top: PathBuf,
    /// Each kind's file in the repository's git folder, and its name as a
    /// refusal shows it.
    private: [(PathBuf, String); 2],
    /// Each kind's global file, where git reads one, once resolved.
    personal: OnceLock<[Option<PathBuf>; 2]>,
}

impl GitInputs {
    /// Resolves the files git reads for `path`.
    ///
    /// # Errors
    ///
    /// Returns [`RunChildError`] where git cannot be started for a reason
    /// other than a missing file (see [`Git::run`]), where a pipe fails, or
    /// where `context` asks the run to stop.
    pub fn resolve(git: &Git, path: &Path, context: Context<'_>) -> Result<Self, RunChildError> {
        // The nearest folder that exists answers for a path not yet made.
        let mut start = path;
        let mut lead = String::new();
        while !fs::metadata(start).is_ok_and(|metadata| metadata.is_dir()) {
            start = start
                .parent()
                .expect("a wiki's root should lie below the root of the file system");
            lead.push_str("../");
        }
        let mut inputs = Self {
            path: path.to_path_buf(),
            start: start.to_path_buf(),
            lead,
            depth: None,
            top: start.to_path_buf(),
            private: Default::default(),
            personal: OnceLock::new(),
        };
        let args = [
            "rev-parse",
            "--is-inside-work-tree",
            "--show-cdup",
            "--git-path",
            "info/attributes",
            "--git-path",
            "info/exclude",
        ];
        let Some(finished) = git
            .run(start, &args, None, context)?
            .filter(|finished| finished.status.success())
        else {
            return Ok(inputs);
        };
        let lines: Vec<&[u8]> = finished.stdout.split(|&byte| byte == b'\n').collect();
        // A git folder is no worktree, and git names no top folder from one.
        let [b"true", cdup, attributes, exclude, ..] = lines.as_slice() else {
            return Ok(inputs);
        };
        let cdup = Path::new(OsStr::from_bytes(cdup));
        inputs.depth = Some(cdup.components().count());
        inputs.top = start.join(cdup);
        // A path git names from the folder it ran in is shown from the path.
        for (slot, name) in [attributes, exclude].into_iter().enumerate() {
            let name = Path::new(OsStr::from_bytes(name));
            let shown = if name.is_absolute() {
                path::py_display(name)
            } else {
                format!("{}{}", inputs.lead, path::py_display(name))
            };
            inputs.private[slot] = (start.join(name), shown);
        }
        Ok(inputs)
    }

    /// Resolves the global file of each kind git reads one of, as v1's
    /// `GitInputs._personal_files` does: the last value of each key, read as
    /// git reads a path, else git's own default; git resolves a relative
    /// value from the top folder, where it runs. Read once; outside a
    /// worktree there is none.
    ///
    /// # Errors
    ///
    /// Returns [`RunChildError`] where git cannot be started for a reason
    /// other than a missing file (see [`Git::run`]), where a pipe fails, or
    /// where `context` asks the run to stop.
    pub fn resolve_personal(&self, git: &Git, context: Context<'_>) -> Result<(), RunChildError> {
        if self.depth.is_none() || self.personal.get().is_some() {
            return Ok(());
        }
        let args = [
            "config",
            "-z",
            "--path",
            "--get-regexp",
            r"^core\.(attributesfile|excludesfile)$",
        ];
        let mut values: [Option<&[u8]>; 2] = [None, None];
        let listed = git
            .run(&self.start, &args, None, context)?
            .filter(|finished| finished.status.success());
        let entries = listed.as_ref().map(|finished| finished.stdout.as_slice());
        for entry in entries.unwrap_or_default().split(|&byte| byte == 0) {
            let (key, value) = entry
                .iter()
                .position(|&byte| byte == b'\n')
                .map_or((entry, b"".as_slice()), |at| {
                    (&entry[..at], &entry[at + 1..])
                });
            match key {
                b"core.attributesfile" => values[0] = Some(value),
                b"core.excludesfile" => values[1] = Some(value),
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
        let mut personal = [None, None];
        for (slot, default) in ["attributes", "ignore"].into_iter().enumerate() {
            personal[slot] = match values[slot] {
                Some(value) if !value.is_empty() => Some(self.top.join(OsStr::from_bytes(value))),
                _ => config_home
                    .as_ref()
                    .map(|home| home.join("git").join(default)),
            };
        }
        self.personal.get_or_init(|| personal);
        Ok(())
    }

    /// Refuses a file of the kind `kind` that git reads for the path and that
    /// is a FIFO, or a link to one, as v1's `GitInputs.refuse` does.
    ///
    /// Judged in turn: the `.gitattributes` (or `.gitignore`) of the
    /// repository's top folder and of each folder down to the path, that of
    /// each of `folders`, relative to the path, the repository's
    /// `info/attributes` (or `info/exclude`), and the user's global file,
    /// unless `personal` is false, for a command that pins it out. The
    /// global file is judged where [`GitInputs::resolve_personal`] has found
    /// it.
    ///
    /// # Errors
    ///
    /// Returns [`IrregularInput`] for the first such file, named relative to
    /// the path, or by the path git names where git names it outside the
    /// worktree.
    pub fn refuse<F: AsRef<[u8]>>(
        &self,
        kind: Input,
        folders: &[F],
        personal: bool,
    ) -> Result<(), IrregularInput> {
        let Some(depth) = self.depth else {
            return Ok(());
        };
        let filename = match kind {
            Input::Attributes => ".gitattributes",
            Input::Ignores => ".gitignore",
        };
        // The kernel resolves each `..` as git walks the folders on disk, so a
        // link in the spelling of the path never misplaces the top folder.
        for up in (0..=depth).rev() {
            let name = format!("{}{filename}", "../".repeat(up));
            if is_fifo(&self.start.join(&name)) {
                return Err(IrregularInput {
                    shown: format!("{}{name}", self.lead),
                });
            }
        }
        for folder in folders {
            let file = Path::new(OsStr::from_bytes(folder.as_ref())).join(filename);
            if is_fifo(&self.path.join(&file)) {
                return Err(IrregularInput {
                    shown: path::py_display(&file),
                });
            }
        }
        let (private, shown) = &self.private[kind.slot()];
        if is_fifo(private) {
            return Err(IrregularInput {
                shown: shown.clone(),
            });
        }
        let global = self
            .personal
            .get()
            .and_then(|files| files[kind.slot()].as_ref());
        if personal
            && let Some(file) = global
            && is_fifo(file)
        {
            return Err(IrregularInput {
                shown: path::py_display(file),
            });
        }
        Ok(())
    }
}

/// Returns each folder of `names`, relative to a root and joined with `/`,
/// with every folder above it below the root, sorted and each once, as v1's
/// `_enclosing_folders` does.
pub(crate) fn enclosing_folders<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> Vec<Vec<u8>> {
    let mut seen: HashSet<&'a [u8]> = HashSet::new();
    for mut name in names {
        while !name.is_empty() && seen.insert(name) {
            name = walk::parent(name);
        }
    }
    let mut folders: Vec<Vec<u8>> = seen.into_iter().map(<[u8]>::to_vec).collect();
    folders.sort_unstable();
    folders
}

/// Returns whether `path` is a FIFO, or a link to one.
fn is_fifo(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.file_type().is_fifo())
}

/// What a probe of the repository's ignore rules found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreProbe {
    /// git answered: the candidates the rules match, each as it was given.
    Matched(HashSet<Vec<u8>>),
    /// git gave no answer, and no repository encloses the root: no fence
    /// applies.
    NoRepository,
    /// git gave no answer, or is missing, and a repository encloses the
    /// root: no fence applies, and the caller reports
    /// `git_fence_unavailable`, because indexing then adopts files the
    /// repository keeps out of version control.
    Unavailable,
}

impl IgnoreProbe {
    /// Returns whether the rules match the root and its index, as v1's
    /// `_gitignored_wiki` does: a wiki its repository ignores on purpose.
    ///
    /// The index must read as ignored too, since at the top of a repository
    /// git reads `.` as ignored under any `*` line, whatever lines after it
    /// take paths back.
    pub fn ignores_wiki(&self) -> bool {
        match self {
            Self::Matched(matched) => {
                matched.contains(b".".as_slice()) && matched.contains(INDEX.as_bytes())
            }
            Self::NoRepository | Self::Unavailable => false,
        }
    }

    /// Returns whether the probe fences `candidate`: false where no fence
    /// applies and in a wiki its repository ignores, as v1's direct probes
    /// read their answer.
    pub fn fences(&self, candidate: &[u8]) -> bool {
        match self {
            Self::Matched(matched) => !self.ignores_wiki() && matched.contains(candidate),
            Self::NoRepository | Self::Unavailable => false,
        }
    }

    /// Returns the paths the fence holds, as v1's `_gitignore_fence` does:
    /// what the rules match below the root, and nothing where no fence
    /// applies or the repository ignores the wiki, since a fenced root would
    /// fence the whole wiki out of itself.
    pub fn into_fence(self) -> HashSet<Vec<u8>> {
        if self.ignores_wiki() {
            return HashSet::new();
        }
        match self {
            Self::Matched(mut matched) => {
                matched.remove(b".".as_slice());
                matched
            }
            Self::NoRepository | Self::Unavailable => HashSet::new(),
        }
    }
}

/// Whether the repository's ignore rules fence one folder, as a direct
/// probe finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderFence {
    /// Whether the folder is fenced.
    pub fenced: bool,
    /// Whether git gave no answer inside a repository, which the caller
    /// reports as `git_fence_unavailable`.
    pub unavailable: bool,
}

/// Probes `candidates` against the ignore rules of the repository that
/// encloses `root`, in one `git check-ignore`, as v1's `_check_ignore` does.
///
/// Each candidate is a path relative to the root, as raw bytes, and goes to
/// git undecoded as `./<path>`, which git reads literally where a bare name
/// that opens with `:` would read as pathspec magic; the `./` git writes
/// back is dropped. git exits 0 where some candidate matched and 1 where
/// none did; any other status, such as 128 outside a repository, means no
/// fence applies. An ignore file the probe reads that is a FIFO is refused
/// first.
///
/// # Errors
///
/// Returns [`InputError::NotFile`] for such an ignore file, and
/// [`InputError::Git`] where git cannot be started for a reason other than a
/// missing file (see [`Git::run`]), where a pipe fails, or where `context`
/// asks the run to stop.
pub fn check_ignore<C: AsRef<[u8]>>(
    git: &Git,
    root: &Path,
    candidates: impl IntoIterator<Item = C>,
    context: Context<'_>,
) -> Result<IgnoreProbe, InputError> {
    let mut payload = Vec::new();
    for candidate in candidates {
        push_candidate(&mut payload, candidate.as_ref());
    }
    probe(git, root, payload, context)
}

/// Probes every path of a wiki against its repository's ignore rules, as
/// v1's `_gitignore_matches` does: the root, as `.`, its index, and each
/// path of `listing`, so one call answers both whether the repository
/// ignores the wiki ([`IgnoreProbe::ignores_wiki`]) and what the fence
/// holds ([`IgnoreProbe::into_fence`]).
///
/// `listing` is every entry below the root with no name on its path that
/// opens with a dot, a symlinked folder included and nothing below it, as a
/// walk that follows no link lists it, each relative to the root and joined
/// with `/`. It must be the whole listing: git refuses the whole batch for a
/// path beyond a symlinked folder, so no path may be added, and one left out
/// would read as unfenced.
///
/// # Errors
///
/// Returns the errors of [`check_ignore`].
pub fn gitignore_matches<C: AsRef<[u8]>>(
    git: &Git,
    root: &Path,
    listing: impl IntoIterator<Item = C>,
    context: Context<'_>,
) -> Result<IgnoreProbe, InputError> {
    let mut payload = Vec::new();
    push_candidate(&mut payload, b".");
    push_candidate(&mut payload, INDEX.as_bytes());
    for path in listing {
        push_candidate(&mut payload, path.as_ref());
    }
    probe(git, root, payload, context)
}

/// Runs [`gitignore_matches`] on a pre-built NUL-delimited `./<path>\0`
/// payload (already opened with `./.\0./_index.md\0`), avoiding intermediate
/// per-entry `Vec<u8>` allocations during large-wiki walks.
pub(crate) fn gitignore_matches_payload(
    git: &Git,
    root: &Path,
    payload: Vec<u8>,
    context: Context<'_>,
) -> Result<IgnoreProbe, InputError> {
    probe(git, root, payload, context)
}

/// Appends `./<folder>/<name>\0` (or `./<name>\0` when `folder` is empty) to
/// a fence-probe payload without allocating an intermediate path buffer.
pub(crate) fn push_joined_candidate(payload: &mut Vec<u8>, folder: &[u8], name: &[u8]) {
    payload.extend_from_slice(b"./");
    if !folder.is_empty() {
        payload.extend_from_slice(folder);
        payload.push(b'/');
    }
    payload.extend_from_slice(name);
    payload.push(0);
}

/// Probes whether the repository's ignore rules fence the folder `relative`
/// below `root`, which may not exist yet, as v1's `_probe_gitignore_fence`
/// does.
///
/// The probe asks about the index the folder would hold: git cannot read a
/// missing folder as one, so a pattern that names folders only (`scratch/`)
/// never applies to its bare path, but a folder on a probed path always
/// reads as a folder. A repository that ignores the index itself fences the
/// folder too, since that index could never be committed.
///
/// # Errors
///
/// Returns the errors of [`check_ignore`].
pub fn probe_gitignore_fence(
    git: &Git,
    root: &Path,
    relative: &[u8],
    context: Context<'_>,
) -> Result<FolderFence, InputError> {
    let mut index = relative.to_vec();
    index.push(b'/');
    index.extend_from_slice(INDEX.as_bytes());
    let probed: [&[u8]; 3] = [b".", INDEX.as_bytes(), &index];
    let probe = check_ignore(git, root, probed, context)?;
    Ok(FolderFence {
        fenced: probe.fences(&index),
        unavailable: probe == IgnoreProbe::Unavailable,
    })
}

/// Adds `candidate` to the stdin of a fence probe.
fn push_candidate(payload: &mut Vec<u8>, candidate: &[u8]) {
    payload.extend_from_slice(b"./");
    payload.extend_from_slice(candidate);
    payload.push(0);
}

/// Runs the fence's probe on `payload` at `root`, and reads its answer.
fn probe(
    git: &Git,
    root: &Path,
    payload: Vec<u8>,
    context: Context<'_>,
) -> Result<IgnoreProbe, InputError> {
    // An ignore file the probe reads that is a FIFO would hold it until a
    // writer came: git reads that of each folder from
    // the top down to each candidate's, and the probe pins the global one
    // out.
    let parents = payload
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| walk::parent(entry.strip_prefix(b"./").unwrap_or(entry)));
    let folders = enclosing_folders(parents);
    git.inputs(root, false, context)?
        .refuse(Input::Ignores, &folders, false)?;
    let finished = git.run(root, &CHECK_IGNORE, Some(payload), context)?;
    let Some(finished) = finished.filter(|finished| matches!(finished.status.code(), Some(0 | 1)))
    else {
        // NOTE: A repository on disk that the probe cannot read is a broken
        // fence, not a tree with none, so only the absence of a repository
        // goes unreported.
        return Ok(if in_repository(git, root) {
            IgnoreProbe::Unavailable
        } else {
            IgnoreProbe::NoRepository
        });
    };
    let matched = finished
        .stdout
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.strip_prefix(b"./").unwrap_or(entry).to_vec())
        .collect();
    Ok(IgnoreProbe::Matched(matched))
}

/// Returns whether a git repository encloses `root`, as v1's
/// `_in_repository` does, from the file system alone.
///
/// The search stops where git's own discovery stops, below the nearest
/// folder of `GIT_CEILING_DIRECTORIES` above the root and where the file
/// system changes, so a repository that the ceiling or a mount point hides
/// from git hides here too. git's children never see
/// `GIT_DISCOVERY_ACROSS_FILESYSTEM` ([`Git::new`]), so the search does not
/// take it either. `root` is resolved.
pub fn in_repository(git: &Git, root: &Path) -> bool {
    // git checks the root itself whatever the ceiling.
    if root.join(".git").exists() {
        return true;
    }
    // The file system of the root, or of the nearest folder above it that
    // stands, as the root may not be made yet.
    let root_device = root.ancestors().find_map(device);
    let ceilings = ceilings(git.ceiling_directories().unwrap_or_default());
    for ancestor in root.ancestors().skip(1) {
        if ceilings.iter().any(|ceiling| ceiling.as_path() == ancestor)
            || device(ancestor).is_some_and(|found| Some(found) != root_device)
        {
            return false;
        }
        if ancestor.join(".git").exists() {
            return true;
        }
    }
    false
}

/// Returns each folder from `path` up that holds a `.git`, file or folder,
/// the innermost first, as v1's `_git_folders` does. The walk stops at the
/// nearest folder of `GIT_CEILING_DIRECTORIES` above `path`, as git's own
/// search does, but not where the file system changes: git run in a folder
/// that holds a `.git` finds that one first, so it never crosses a mount
/// point to find it. `path` is resolved.
pub(crate) fn repository_folders(git: &Git, path: &Path) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    // git checks the folder itself whatever the ceiling.
    if path.join(".git").exists() {
        folders.push(path.to_path_buf());
    }
    let ceilings = ceilings(git.ceiling_directories().unwrap_or_default());
    for ancestor in path.ancestors().skip(1) {
        if ceilings.iter().any(|ceiling| ceiling.as_path() == ancestor) {
            break;
        }
        if ancestor.join(".git").exists() {
            folders.push(ancestor.to_path_buf());
        }
    }
    folders
}

/// Returns the device of the file system `path` is on, or `None` where
/// nothing stands at `path`.
fn device(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|metadata| metadata.dev())
}

/// Returns the folders of `value`, a `GIT_CEILING_DIRECTORIES`, that git
/// honors: each absolute entry, resolved unless an empty entry comes before
/// it.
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
            // An absolute path is resolved from no working folder, and the
            // environment holds no NUL.
            ceilings.extend(path::realpath(ceiling, Path::new("/")).ok());
        } else if !opens_with_two_separators(ceiling) {
            ceilings.push(ceiling.to_path_buf());
        }
    }
    ceilings
}

/// Returns whether `path` opens with exactly two separators, which `pathlib`
/// keeps as an anchor of their own: such a path equals no folder above a
/// resolved root, whose anchor is one separator.
fn opens_with_two_separators(path: &Path) -> bool {
    let bytes = path.as_os_str().as_bytes();
    bytes.starts_with(b"//") && !bytes.starts_with(b"///")
}

/// Returns `output` without the white space at either end, as Python's
/// `str.strip` removes it from `os.fsdecode(output)`: a byte that is no UTF-8
/// decodes to a surrogate, which is no white space.
fn strip(output: &[u8]) -> &[u8] {
    let mut start = 0;
    for chunk in output.utf8_chunks() {
        let kept = text::lstrip(chunk.valid());
        start += chunk.valid().len() - kept.len();
        if !kept.is_empty() || !chunk.invalid().is_empty() {
            break;
        }
    }
    let mut end = start;
    let mut offset = 0;
    for chunk in output.utf8_chunks() {
        let kept = text::rstrip(chunk.valid());
        if !kept.is_empty() {
            end = offset + kept.len();
        }
        offset += chunk.valid().len() + chunk.invalid().len();
        if !chunk.invalid().is_empty() {
            end = offset;
        }
    }
    &output[start..end.max(start)]
}
