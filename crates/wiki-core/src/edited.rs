//! The files edited since their `updated` stamp, as v1's
//! `_edited_since_stamp` finds them with `_head_texts`: a tracked file whose
//! text differs from HEAD's while its stamp still reads as HEAD's, last
//! written after the period of that stamp and the grace after it, or
//! holding a carriage return, which no write of the tool leaves. `update`
//! stamps each again, as a write of the tool would.
//!
//! git answers three times. `git status` names the files that differ from
//! HEAD, which the plan asks about before it drops a text, so [`status`]
//! runs as the run starts, beside the walk, and its answer is held until v1
//! reads it. Once the plan is made (`edited_since_stamp`), `git ls-tree`
//! names the object of each such file the plan holds, and `git cat-file`
//! reads HEAD's text of each by its object.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::str;

use wiki_pytext::path::PurePath;
use wiki_pytext::text;
use wiki_pytext::time::OutOfRangeError;
use wiki_pytext::unicode;

use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::git;
use crate::git::Git;
use crate::plan::Kept;
use crate::plan::Listed;
use crate::plan::Plan;
use crate::plan::Position;
use crate::relative::RelativePath;
use crate::settings::TimestampPolicy;
use crate::stamp;
use crate::stamp::StampError;

/// The arguments of the read of the files that differ from HEAD, before the
/// scope's pathspec: staged and unstaged changes alike, each path as git
/// names it, with no rename paired and no untracked file. It reads the index
/// without the lock its refresh would take, which would fail a concurrent
/// `git add` or commit.
const STATUS: [&str; 7] = [
    "--no-optional-locks",
    "status",
    "--porcelain",
    "-z",
    "--no-renames",
    "--untracked-files=no",
    "--",
];

/// The arguments of the read of the folder of the root below the top of
/// its repository.
const SHOW_PREFIX: [&str; 2] = ["rev-parse", "--show-prefix"];

/// The arguments of the read of the files HEAD holds below a folder, before
/// its pathspec: each with its type and object, each path as git spells it
/// from the folder git runs in, ended by a NUL.
const LS_TREE: [&str; 5] = ["ls-tree", "-r", "-z", "HEAD", "--"];

/// The arguments of the read of HEAD's texts, one object named per line of
/// stdin.
const CAT_FILE: [&str; 2] = ["cat-file", "--batch"];

/// The bytes of the status code that open each entry of `git status
/// --porcelain`, its space among them.
const STATUS_CODE: usize = 3;

/// Tracked changes in the scope, excluding deletions.
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// Each file, relative to the wiki's root, as git spells it, in git's
    /// order. A name that holds a line break, or is not UTF-8, is left out:
    /// the read of HEAD's texts is framed by lines, and the plan holds no
    /// such name.
    names: Vec<String>,
}

impl Status {
    /// Returns the files as the plan asks about them before it drops a
    /// text.
    pub fn listed(&self) -> Listed {
        Listed::new(self.names.iter().map(String::as_str))
    }
}

/// The failure of [`status`] and `edited_since_stamp`, where v1 raises.
#[derive(Debug, thiserror::Error)]
pub enum EditedError {
    /// The `updated` stamp of HEAD's text cannot be read.
    #[error(transparent)]
    Stamp(#[from] StampError),
    /// The time of a file's last write, or its stamp's moment with the grace
    /// after it, falls outside the years Python's `datetime` holds, as
    /// Python's `OverflowError` words it.
    #[error("date value out of range")]
    OutOfRange(OutOfRangeError),
    /// git cannot be run for a reason other than a missing file (see
    /// [`Git::run`]), or a pipe to it fails.
    #[error(transparent)]
    Git(RunChildError),
    /// git's answer to `cat-file --batch` ends before the line that answers
    /// a name it was asked about, as Python's `bytes.index` words it.
    #[error("subsection not found")]
    BatchCutShort,
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<RunChildError> for EditedError {
    fn from(error: RunChildError) -> Self {
        match error {
            RunChildError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Git(error),
        }
    }
}

/// Returns the tracked files of `scope` that `git status` lists as changed
/// from HEAD, staged or not, each relative to the wiki at `root`. Deleted
/// paths are left out even if a local draft now occupies the path.
///
/// git names each path from the top of its repository, so as many names
/// open each path as the root's folder has below that top, and they are
/// dropped. Outside a repository, and where git fails or gives no answer,
/// no file is listed.
///
/// # Errors
///
/// Returns [`EditedError::Git`] where git cannot be started for a reason other
/// than a missing file (see [`Git::run`]) or where a pipe fails, and
/// [`EditedError::Interrupted`] where `context` asks the run to stop.
pub fn status(
    git: &Git,
    root: &Path,
    scope: &RelativePath,
    context: Context<'_>,
) -> Result<Status, EditedError> {
    if !git::in_repository(git, root) {
        return Ok(Status::default());
    }
    // The scope goes as `./<path>`, which git reads literally.
    let pathspec = format!("./{scope}");
    let mut args: Vec<&OsStr> = STATUS.iter().map(OsStr::new).collect();
    args.push(OsStr::new(&pathspec));
    let Some(listed) = git
        .run(root, &args, None, context)?
        .filter(|finished| finished.status.success())
    else {
        return Ok(Status::default());
    };
    let entries: Vec<&[u8]> = listed
        .stdout
        .split(|&byte| byte == 0)
        .filter_map(|entry| {
            let (status, name) = entry.split_at_checked(STATUS_CODE)?;
            // A deletion can leave an untracked page at the same path.
            // DU and UD describe a merge conflict with one side still present.
            (!status.contains(&b'D') || status.contains(&b'U')).then_some(name)
        })
        .collect();
    if entries.is_empty() {
        return Ok(Status::default());
    }
    let Some(prefix) = git.read(root, &SHOW_PREFIX, context)? else {
        return Ok(Status::default());
    };
    // NOTE: git writes the prefix it names its paths from, so a name
    // without the line break that ends it is text.
    let depth = PurePath::new(&String::from_utf8_lossy(&prefix))
        .parts()
        .count();
    let names = entries
        .into_iter()
        .filter(|entry| !entry.contains(&b'\n'))
        .filter_map(|entry| {
            let below: Vec<&[u8]> = entry.split(|&byte| byte == b'/').skip(depth).collect();
            str::from_utf8(&below.join(&b'/')).ok().map(str::to_owned)
        })
        .collect();
    Ok(Status { names })
}

/// Returns the files of `plan` that `status` lists and that were edited
/// since their `updated` stamp, each with its position in the plan, in the
/// order git lists them, as v1's `_edited_since_stamp` judges them under the
/// timestamp policy `policy`.
///
/// A listed name is a file of the plan by its spelling, or else by its name
/// composed to NFC where both spellings reach the same file. A file whose
/// text the plan did not read, HEAD does not hold, or that
/// differs from HEAD's text in its line ends alone is no edit. Nor is one
/// whose `updated` stamp is missing or is not HEAD's: a write since HEAD
/// moved it. One whose last write falls within the stamp's period or the
/// grace after its moment ([`stamp::last_write_stamped`]) is the write that
/// stamped it, unless its bytes hold a carriage return, which no write of
/// the tool leaves; and one that is gone before its time is read is the
/// writer's to skip.
///
/// # Errors
///
/// Returns [`EditedError::Stamp`] where HEAD's stamp cannot be read,
/// [`EditedError::OutOfRange`] where a time falls outside the years Python
/// holds, and [`EditedError::Git`] and [`EditedError::Interrupted`] where
/// git's read of HEAD's texts fails or the run is asked to stop.
pub(crate) fn edited_since_stamp(
    git: &Git,
    root: &Path,
    plan: &Plan,
    status: &Status,
    policy: &TimestampPolicy,
    context: Context<'_>,
) -> Result<Vec<(Position, RelativePath)>, EditedError> {
    if status.names.is_empty() {
        return Ok(Vec::new());
    }
    // Scale lookup with Git's edited candidate count rather than building
    // whole-plan maps over every unchanged file.
    let mut exact: HashMap<&str, Option<(Position, &RelativePath)>> =
        HashMap::with_capacity(status.names.len());
    for name in &status.names {
        exact.entry(name.as_str()).or_insert(None);
    }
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
    // Git can compose a name the walk read decomposed. Keep only names
    // still missing, even when a change outside the plan triggers this pass.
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
    // Each file once, at its first place, with the last name that found it.
    let mut candidates: Vec<(Position, &RelativePath, &str)> = Vec::new();
    let mut placed: HashMap<Position, usize> = HashMap::new();
    for name in &status.names {
        let found = exact[name.as_str()].or_else(|| composed[unicode::nfc(name).as_ref()]);
        let Some((position, path)) =
            found.filter(|&(position, _)| baseline(plan, position).is_some())
        else {
            continue;
        };
        // On a filesystem that keeps the two spellings distinct, Git may
        // have named a page the walk excluded.
        if name != path.as_str() {
            let tracked = fs::symlink_metadata(root.join(name));
            let walked = fs::symlink_metadata(root.join(path.as_str()));
            if !matches!(
                (tracked, walked),
                (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino())
            ) {
                continue;
            }
        }
        match placed.get(&position) {
            Some(&at) => candidates[at].2 = name,
            None => {
                placed.insert(position, candidates.len());
                candidates.push((position, path, name));
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<&str> = candidates.iter().map(|&(_, _, name)| name).collect();
    let heads = head_texts(git, root, &names, context)?;
    let mut edited = Vec::new();
    for (position, path, name) in candidates {
        let text = baseline(plan, position).expect("a candidate's text should be read");
        // git lists a change of line ends or of mode alone, which is no
        // edit: HEAD's text is read with its line ends made `\n`, as the
        // plan reads a file.
        let Some(head) = heads.get(name) else {
            continue;
        };
        let head = text::universal_newlines(head);
        if head == text {
            continue;
        }
        let Some(stamp) = stamp::updated_stamp(Some(text))? else {
            continue;
        };
        if stamp::updated_stamp(Some(&head))?.as_deref() != Some(stamp.as_str()) {
            continue;
        }
        // A file gone since the plan is the writer's to skip, as it skips
        // any file changed since.
        let Ok(modified) =
            fs::metadata(root.join(path.as_str())).and_then(|metadata| metadata.modified())
        else {
            continue;
        };
        // No write of the tool leaves a carriage return, so a file that
        // holds one was edited whenever it was written, and the run rewrites
        // it for its line ends anyway: the write stamps it, once.
        if !crlf(plan, position)
            && stamp::last_write_stamped(&stamp, modified, policy)
                .map_err(EditedError::OutOfRange)?
        {
            continue;
        }
        edited.push((position, path.clone()));
    }
    Ok(edited)
}

/// Returns the text the plan read of the file at `position`, where it read
/// one and keeps it.
fn baseline(plan: &Plan, position: Position) -> Option<&str> {
    plan.kept(position).and_then(|kept| kept.baseline())
}

/// Returns whether the bytes the plan read of the file at `position` hold a
/// carriage return.
fn crlf(plan: &Plan, position: Position) -> bool {
    plan.kept(position).is_some_and(Kept::crlf)
}

/// Returns HEAD's text of each of `names` that HEAD holds, each relative to
/// the root `root` as git spells it, as v1's `_head_texts` reads them: each
/// object's bytes read as UTF-8, a byte that does not decode read as U+FFFD,
/// so an ASCII stamp stays readable. A name HEAD does not hold as a file has
/// no text, and where git fails or gives no answer none has.
///
/// One `git ls-tree` of the deepest folder that holds every name finds each
/// file's object, and one `git cat-file --batch` reads them. A name of the
/// form `HEAD:<path>` would make git read each folder above the file again
/// for each file, so many files of one large folder would cost time
/// quadratic in its size. `ls-tree` lists no folder, submodule or path
/// below a link as a blob, so none of them is a file, and a link's text is
/// the path it holds, as `HEAD:<path>` reads them.
///
/// # Errors
///
/// Returns [`EditedError::Git`] where git cannot be started for a reason other
/// than a missing file (see [`Git::run`]) or where a pipe fails,
/// [`EditedError::BatchCutShort`] where git's answer ends before the line that
/// answers a name, and [`EditedError::Interrupted`] where `context` asks the
/// run to stop.
fn head_texts<'n>(
    git: &Git,
    root: &Path,
    names: &[&'n str],
    context: Context<'_>,
) -> Result<HashMap<&'n str, String>, EditedError> {
    // List the files below the folder that holds every name, with their
    // objects. The pathspec goes as `./<path>`, which `ls-tree` matches
    // literally, by whole names, and holds only ASCII: git composes a
    // non-ASCII argument where `core.precomposeUnicode` is set, so a folder
    // HEAD spells decomposed would match nothing.
    let pathspec = format!("./{}", enclosing_folder(names));
    let mut args: Vec<&OsStr> = LS_TREE.iter().map(OsStr::new).collect();
    args.push(OsStr::new(&pathspec));
    let Some(listed) = git
        .run(root, &args, None, context)?
        .filter(|finished| finished.status.success())
    else {
        return Ok(HashMap::new());
    };
    // An entry reads `<mode> <type> <object>`, a tab and the path.
    let objects: HashMap<&[u8], &[u8]> = listed
        .stdout
        .split(|&byte| byte == 0)
        .filter_map(|entry| {
            let tab = entry.iter().position(|&byte| byte == b'\t')?;
            let fields: Vec<&[u8]> = entry[..tab].split(|&byte| byte == b' ').collect();
            match fields.as_slice() {
                [_, b"blob", object] => Some((&entry[tab + 1..], *object)),
                _ => None,
            }
        })
        .collect();
    let asked: Vec<(&'n str, &[u8])> = names
        .iter()
        .filter_map(|&name| objects.get(name.as_bytes()).map(|&object| (name, object)))
        .collect();
    if asked.is_empty() {
        return Ok(HashMap::new());
    }
    // Read each file's text by its object.
    let payload: Vec<u8> = asked
        .iter()
        .flat_map(|&(_, object)| [object, b"\n"])
        .flatten()
        .copied()
        .collect();
    let Some(read) = git
        .run(root, &CAT_FILE, Some(payload), context)?
        .filter(|finished| finished.status.success())
    else {
        return Ok(HashMap::new());
    };
    let output = read.stdout;
    let mut texts = HashMap::new();
    let mut offset = 0;
    for &(name, _) in &asked {
        // An object found is answered `<oid> <type> <size>`, then its bytes
        // and a line break; any other answer, `<oid> missing`, holds none.
        let end = output
            .get(offset..)
            .and_then(|rest| rest.iter().position(|&byte| byte == b'\n'))
            .map(|at| offset + at)
            .ok_or(EditedError::BatchCutShort)?;
        let parts: Vec<&[u8]> = output[offset..end].split(|&byte| byte == b' ').collect();
        offset = end + 1;
        // A size past what memory can index runs past the answer's end, as
        // it does in v1, so it is held at the largest index.
        let size = match parts.as_slice() {
            [_, _, size] if !size.is_empty() && size.iter().all(u8::is_ascii_digit) => {
                str::from_utf8(size)
                    .ok()
                    .map(|size| size.parse::<usize>().unwrap_or(usize::MAX))
            }
            _ => None,
        };
        let Some(size) = size else {
            continue;
        };
        if parts[1] == b"blob" {
            let data = output.get(offset..).unwrap_or_default();
            let data = &data[..size.min(data.len())];
            texts.insert(name, String::from_utf8_lossy(data).into_owned());
        }
        offset = offset.saturating_add(size).saturating_add(1);
    }
    Ok(texts)
}

/// Returns the deepest folder that holds each of `names` and whose path is
/// ASCII, relative to the root they are named from, or the empty path where
/// that is the root.
fn enclosing_folder(names: &[&str]) -> String {
    let mut folders = names.iter().map(|name| {
        name.rsplit_once('/')
            .map_or_else(Vec::new, |(folder, _)| folder.split('/').collect())
    });
    let mut common: Vec<&str> = folders.next().unwrap_or_default();
    for parts in folders {
        let shared = common
            .iter()
            .zip(&parts)
            .take_while(|(left, right)| left == right)
            .count();
        common.truncate(shared);
    }
    let ascii = common.iter().take_while(|part| part.is_ascii()).count();
    common.truncate(ascii);
    common.join("/")
}
