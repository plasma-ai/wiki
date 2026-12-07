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

use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::path;
use wiki_pytext::text;

use crate::child;
use crate::child::Finished;
use crate::child::RunChildError;
use crate::context::Context;
use crate::timing::Stage;
use crate::walk::INDEX;

/// The variables a caller sets to restrict git around the wiki, a discovery
/// ceiling and a lock-free read, which pass the scrub of git's variables.
const RESTRICTING: [&str; 2] = ["GIT_CEILING_DIRECTORIES", "GIT_OPTIONAL_LOCKS"];

/// The search path Python's `subprocess` reads where the child's
/// environment has no `PATH` (`os.defpath`).
const DEFAULT_PATH: &[u8] = b"/bin:/usr/bin";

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
/// those two only restrict git, so they pass and still hold.
#[derive(Debug, Clone)]
pub struct Git {
    /// The environment of each child.
    env: Vec<(OsString, OsString)>,
}

impl Git {
    /// Creates the helper of a run whose environment is `vars`.
    pub fn new(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        let env = vars
            .into_iter()
            .filter(|(name, _)| {
                !name.as_bytes().starts_with(b"GIT_") || RESTRICTING.iter().any(|kept| name == kept)
            })
            .collect();
        Self { env }
    }

    /// Runs git with `args` in the folder `cwd`, writes `input` to its
    /// stdin, and returns how it ended and what it wrote, as v1's `_git`
    /// does with `raw=True`.
    ///
    /// The status is the caller's to judge. A missing git is no error: it
    /// returns `None`, as a failed command reads to a caller that reads its
    /// status, so the caller degrades to what it does without git.
    ///
    /// # Errors
    ///
    /// Returns [`RunChildError`] where git is found but cannot be started,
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
        let mut argv: Vec<&OsStr> = vec![OsStr::new("-C"), cwd.as_os_str()];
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
            Err(RunChildError::Spawn { program, error })
                if error.kind() == io::ErrorKind::NotFound =>
            {
                match self.search_error() {
                    None => Ok(None),
                    Some(error) => Err(RunChildError::Spawn { program, error }),
                }
            }
            ran => ran.map(Some),
        }
    }

    /// Returns the failure Python's search of the `PATH` ends with where
    /// git is on no entry of it, or `None` where that failure is a missing
    /// file, as std's search reports.
    ///
    /// Python tries each entry of the child's `PATH`, or of `/bin:/usr/bin`
    /// where it has none, and reports the first failure that is neither a
    /// missing file nor a part of the path that is no folder, or else the
    /// failure of the last entry. libc reports a missing file for both, so
    /// a last entry that leads through a file would read as a missing git
    /// where v1 fails the command. Since libc found no git it can run, the
    /// failure of each entry is the one its file's metadata gives, and an
    /// entry whose file is there failed to start as a missing file, as a
    /// script whose interpreter is gone does.
    fn search_error(&self) -> Option<io::Error> {
        let entries = self
            .env
            .iter()
            .find(|(name, _)| name == "PATH")
            .map_or(DEFAULT_PATH, |(_, value)| value.as_bytes());
        let mut last = None;
        for entry in entries.split(|&byte| byte == b':') {
            let Err(error) = Path::new(OsStr::from_bytes(entry)).join("git").metadata() else {
                last = None;
                continue;
            };
            if !matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) {
                return Some(error);
            }
            last = Some(error);
        }
        last.filter(|error| error.kind() != io::ErrorKind::NotFound)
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
    /// Returns [`RunChildError`] where git is found but cannot be started,
    /// where a pipe fails, or where `context` asks the run to stop.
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
        self.env
            .iter()
            .find(|(name, _)| name == "GIT_CEILING_DIRECTORIES")
            .map(|(_, value)| value.as_os_str())
    }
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
/// fence applies.
///
/// # Errors
///
/// Returns [`RunChildError`] where git is found but cannot be started,
/// where a pipe fails, or where `context` asks the run to stop.
pub fn check_ignore<C: AsRef<[u8]>>(
    git: &Git,
    root: &Path,
    candidates: impl IntoIterator<Item = C>,
    context: Context<'_>,
) -> Result<IgnoreProbe, RunChildError> {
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
/// Returns [`RunChildError`] where git is found but cannot be started,
/// where a pipe fails, or where `context` asks the run to stop.
pub fn gitignore_matches<C: AsRef<[u8]>>(
    git: &Git,
    root: &Path,
    listing: impl IntoIterator<Item = C>,
    context: Context<'_>,
) -> Result<IgnoreProbe, RunChildError> {
    let mut payload = Vec::new();
    push_candidate(&mut payload, b".");
    push_candidate(&mut payload, INDEX.as_bytes());
    for path in listing {
        push_candidate(&mut payload, path.as_ref());
    }
    probe(git, root, payload, context)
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
/// Returns [`RunChildError`] where git is found but cannot be started,
/// where a pipe fails, or where `context` asks the run to stop.
pub fn probe_gitignore_fence(
    git: &Git,
    root: &Path,
    relative: &[u8],
    context: Context<'_>,
) -> Result<FolderFence, RunChildError> {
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
) -> Result<IgnoreProbe, RunChildError> {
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
/// folder of `GIT_CEILING_DIRECTORIES` above the root, so a repository that
/// the ceiling hides from git hides here too. `root` is resolved.
pub fn in_repository(git: &Git, root: &Path) -> bool {
    // git checks the root itself whatever the ceiling.
    if root.join(".git").exists() {
        return true;
    }
    let ceilings = ceilings(git.ceiling_directories().unwrap_or_default());
    for ancestor in root.ancestors().skip(1) {
        if ceilings.iter().any(|ceiling| ceiling.as_path() == ancestor) {
            return false;
        }
        if ancestor.join(".git").exists() {
            return true;
        }
    }
    false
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
