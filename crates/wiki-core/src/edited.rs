//! Tracked files edited since their `updated` stamp.
//!
//! [`status`] runs alongside the walk so the plan knows which original texts
//! to keep. Once the plan is ready, `edited_since_stamp` compares those
//! texts and stamps with HEAD in Git's order.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::str;

use wiki_pytext::path::PurePath;
use wiki_pytext::text;
use wiki_pytext::time::OutOfRangeError;
use wiki_pytext::unicode;

use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::filesystem::FileId;
use crate::git;
use crate::git::Git;
use crate::plan::Listed;
use crate::plan::Plan;
use crate::plan::Position;
use crate::relative::RelativePath;
use crate::settings::TimestampPolicy;
use crate::stamp;
use crate::stamp::StampError;

mod head;

/// The porcelain record starts with the index and worktree statuses and a space.
const STATUS_PREFIX_BYTES: usize = b"XY ".len();

/// Tracked changes in the scope, excluding deletions.
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// Paths relative to the wiki root, in Git's order and spelling.
    names: Vec<String>,
}

impl Status {
    /// Returns the names the plan uses to decide which texts to retain.
    pub fn listed(&self) -> Listed {
        Listed::new(self.names.iter().map(String::as_str))
    }
}

/// A failure reading Git's changes or deciding which files to restamp.
#[derive(Debug, thiserror::Error)]
pub enum EditedError {
    /// The `updated` stamp of the working file or HEAD cannot be read.
    #[error(transparent)]
    Stamp(#[from] StampError),
    /// The last write time or the end of the stamp's grace period falls
    /// outside the range of Python's `datetime`.
    #[error("date value out of range")]
    OutOfRange(OutOfRangeError),
    /// A startup or I/O failure from [`Git::run`].
    #[error(transparent)]
    Git(RunChildError),
    /// A requested object has no complete `git cat-file --batch` header.
    #[error("subsection not found")]
    BatchCutShort,
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(EditedError, RunChildError, Git);

/// Lists tracked changes in `scope` relative to the wiki at `root`.
///
/// Includes staged and unstaged changes. Omits deleted paths even if a
/// local draft now occupies the path. The plan cannot use names with a
/// newline or a non-UTF-8 wiki path. A missing repository, missing Git
/// or unsuccessful command gives an empty list.
///
/// # Errors
///
/// Returns [`EditedError::Git`] for startup or I/O errors and
/// [`EditedError::Interrupted`] when the run is asked to stop.
pub fn status(
    git: &Git,
    root: &Path,
    scope: &RelativePath,
    context: Context<'_>,
) -> Result<Status, EditedError> {
    if !git::in_repository(git, root) {
        return Ok(Status::default());
    }
    // An index refresh could make a concurrent `git add` or commit fail.
    // A literal pathspec keeps a question mark from matching a slash.
    let pathspec = format!("./{scope}");
    let args = [
        "--no-optional-locks",
        "--literal-pathspecs",
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--untracked-files=no",
        "--",
        &pathspec,
    ];
    let Some(output) = git.stdout(root, &args, None, context)? else {
        return Ok(Status::default());
    };
    let mut entries = output
        .split(|&byte| byte == 0)
        .filter_map(|entry| {
            let (status, name) = entry.split_at_checked(STATUS_PREFIX_BYTES)?;
            // DU and UD describe a merge conflict with one side still present.
            (!status.contains(&b'D') || status.contains(&b'U')).then_some(name)
        })
        .peekable();
    if entries.peek().is_none() {
        return Ok(Status::default());
    }
    // Git names paths from the repository root. Count components before
    // decoding the wiki-relative suffix, since the prefix can be non-UTF-8.
    let Some(prefix) = git.read(root, &["rev-parse", "--show-prefix"], context)? else {
        return Ok(Status::default());
    };
    let depth = PurePath::new(&String::from_utf8_lossy(&prefix))
        .parts()
        .count();
    let names = entries
        .filter(|entry| !entry.contains(&b'\n'))
        .filter_map(|entry| {
            let name = entry
                .splitn(depth + 1, |&byte| byte == b'/')
                .nth(depth)
                .unwrap_or_default();
            str::from_utf8(name).ok().map(str::to_owned)
        })
        .collect();
    Ok(Status { names })
}

/// Returns the planned files needing a fresh stamp, in Git's order.
///
/// A file qualifies if its content differs from HEAD, its stamp still
/// matches HEAD's and its last write falls outside that stamp's period and
/// grace. A carriage return also proves an outside write, regardless of time.
///
/// # Errors
///
/// Returns [`EditedError::Stamp`] for an unreadable stamp,
/// [`EditedError::OutOfRange`] for an unrepresentable time, or
/// [`EditedError::BatchCutShort`], [`EditedError::Git`] or
/// [`EditedError::Interrupted`] if the read of HEAD fails.
pub(crate) fn edited_since_stamp(
    git: &Git,
    root: &Path,
    plan: &Plan,
    status: &Status,
    policy: &TimestampPolicy,
    context: Context<'_>,
) -> Result<Vec<(Position, RelativePath)>, EditedError> {
    let candidates = candidates(root, plan, status);
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<_> = candidates.iter().map(|file| file.git_name).collect();
    let heads = head::texts(git, root, &names, context)?;
    let mut edited = Vec::new();
    for file in candidates {
        if let Some(head) = heads.get(file.git_name)
            && file.needs_restamp(root, head, policy)?
        {
            edited.push((file.position, file.path.clone()));
        }
    }
    Ok(edited)
}

/// A Git path paired with the spelling and original text kept by the plan.
struct Candidate<'a> {
    git_name: &'a str,
    position: Position,
    path: &'a RelativePath,
    text: &'a str,
    crlf: bool,
}

impl Candidate<'_> {
    fn needs_restamp(
        &self,
        root: &Path,
        head: &str,
        policy: &TimestampPolicy,
    ) -> Result<bool, EditedError> {
        // Git also reports mode and line-ending changes. Compare both
        // texts with the same newline normalization the plan uses.
        let head = text::universal_newlines(head);
        if head == self.text {
            return Ok(false);
        }
        let Some(stamp) = stamp::updated_stamp(Some(self.text))? else {
            return Ok(false);
        };
        if stamp::updated_stamp(Some(&head))?.as_deref() != Some(stamp.as_str()) {
            return Ok(false);
        }
        // The writer skips files that disappeared after planning.
        let Ok(modified) =
            fs::metadata(root.join(self.path.as_str())).and_then(|file| file.modified())
        else {
            return Ok(false);
        };
        // Wiki writes never leave a carriage return.
        Ok(self.crlf
            || !stamp::last_write_stamped(&stamp, modified, policy)
                .map_err(EditedError::OutOfRange)?)
    }
}

fn candidates<'a>(root: &Path, plan: &'a Plan, status: &'a Status) -> Vec<Candidate<'a>> {
    if status.names.is_empty() {
        return Vec::new();
    }
    // Keep the lookup proportional to the changed files, even on a large wiki.
    let mut exact: HashMap<_, _> = status
        .names
        .iter()
        .map(|name| (name.as_str(), None))
        .collect();
    let mut unmatched = exact.len();
    for (position, path) in plan.files() {
        if let Some(slot) = exact.get_mut(path.as_str()) {
            if slot.is_none() {
                unmatched -= 1;
            }
            *slot = Some((position, path));
            if unmatched == 0 {
                break;
            }
        }
    }
    // Git may compose a name the walk read decomposed. Only normalize
    // the plan if some Git names have no exact match.
    let mut composed = HashMap::with_capacity(unmatched);
    if unmatched > 0 {
        for (&name, file) in &exact {
            if file.is_none() {
                composed.insert(unicode::nfc(name), None);
            }
        }
        for (position, path) in plan.files() {
            if let Some(slot) = composed.get_mut(unicode::nfc(path.as_str()).as_ref()) {
                *slot = Some((position, path));
            }
        }
    }
    // Each file keeps its first position in Git's order and the last
    // spelling that identified it.
    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    let mut placed: HashMap<Position, usize> = HashMap::new();
    for name in &status.names {
        let Some((position, path)) =
            exact[name.as_str()].or_else(|| composed[unicode::nfc(name).as_ref()])
        else {
            continue;
        };
        let Some(kept) = plan.kept(position) else {
            continue;
        };
        let Some(text) = kept.baseline() else {
            continue;
        };
        if name != path.as_str() && !is_same_file(root, name, path) {
            continue;
        }
        match placed.get(&position) {
            Some(&at) => candidates[at].git_name = name,
            None => {
                placed.insert(position, candidates.len());
                candidates.push(Candidate {
                    git_name: name,
                    position,
                    path,
                    text,
                    crlf: kept.crlf(),
                });
            }
        }
    }
    candidates
}

/// On filesystems that distinguish the two spellings, Git may have named
/// an excluded page. Never transfer its edit to a different file.
fn is_same_file(root: &Path, name: &str, path: &RelativePath) -> bool {
    let tracked = fs::symlink_metadata(root.join(name));
    let walked = fs::symlink_metadata(root.join(path.as_str()));
    matches!((tracked, walked), (Ok(a), Ok(b)) if FileId::of(&a) == FileId::of(&b))
}
