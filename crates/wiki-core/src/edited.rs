//! The files edited since their `updated` stamp, as v1's
//! `_edited_since_stamp` finds them with `_head_texts`: a tracked file whose
//! text differs from HEAD's while its stamp still reads as HEAD's, last
//! written after the period of that stamp and the grace after it, or
//! holding a carriage return, which no write of the tool leaves. `update`
//! stamps each again, as a write of the tool would.
//!
//! git answers twice. `git status` names the files that differ from HEAD,
//! which the plan asks about before it drops a text, so [`status`] runs as
//! the run starts, beside the walk, and its answer is held until v1 reads
//! it. `git cat-file` reads HEAD's text of each such file the plan holds,
//! once the plan is made (`edited_since_stamp`).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::str;

use wiki_pytext::path::PurePath;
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

/// The arguments of the read of HEAD's texts, one object named per line of
/// stdin.
const CAT_FILE: [&str; 2] = ["cat-file", "--batch"];

/// The bytes of the status code that open each entry of `git status
/// --porcelain`, its space among them.
const STATUS_CODE: usize = 3;

/// The files of the scope that `git status` lists as changed from HEAD.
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

/// Returns the files of the folder `scope` of the wiki at `root` that `git
/// status` lists as changed from HEAD, staged or not, each relative to the
/// root, as v1's `_edited_since_stamp` reads them.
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
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.get(STATUS_CODE..).unwrap_or_default())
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
/// composed to NFC, as git may spell a name the walk read decomposed. A
/// file whose text the plan did not read, HEAD does not hold, or that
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
    let spelled: HashMap<&str, Position> = plan
        .files()
        .map(|(position, path)| (path.as_str(), position))
        .collect();
    let mut composed: Option<HashMap<String, Position>> = None;
    // Each file once, at its first place, with the last name that found it.
    let mut candidates: Vec<(Position, &str)> = Vec::new();
    let mut placed: HashMap<Position, usize> = HashMap::new();
    for name in &status.names {
        let position = match spelled.get(name.as_str()) {
            Some(&position) => Some(position),
            None => composed
                .get_or_insert_with(|| {
                    plan.files()
                        .map(|(position, path)| {
                            (unicode::nfc(path.as_str()).into_owned(), position)
                        })
                        .collect()
                })
                .get(unicode::nfc(name).as_ref())
                .copied(),
        };
        let Some(position) = position.filter(|&position| baseline(plan, position).is_some()) else {
            continue;
        };
        match placed.get(&position) {
            Some(&at) => candidates[at].1 = name,
            None => {
                placed.insert(position, candidates.len());
                candidates.push((position, name));
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<&str> = candidates.iter().map(|&(_, name)| name).collect();
    let heads = head_texts(git, root, &names, context)?;
    let paths: HashMap<Position, &RelativePath> = plan.files().collect();
    let mut edited = Vec::new();
    for (position, name) in candidates {
        let text = baseline(plan, position).expect("a candidate's text should be read");
        // git lists a change of line ends or of mode alone, which is no
        // edit: HEAD's text is read with its line ends made `\n`, as the
        // plan reads a file.
        let Some(head) = heads.get(name) else {
            continue;
        };
        if head.replace("\r\n", "\n").replace('\r', "\n") == text {
            continue;
        }
        let Some(stamp) = stamp::updated_stamp(Some(text))? else {
            continue;
        };
        if stamp::updated_stamp(Some(head))?.as_deref() != Some(stamp.as_str()) {
            continue;
        }
        let path = paths[&position];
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
/// the root `root` as git spells it, as v1's `_head_texts` reads them: in
/// one `git cat-file --batch`, each object's bytes read as UTF-8, a byte
/// that does not decode read as U+FFFD, so an ASCII stamp stays readable.
/// A name HEAD does not hold as a file has no text, and where git fails or
/// gives no answer none has.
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
    let payload: Vec<u8> = names
        .iter()
        .flat_map(|name| format!("HEAD:./{name}\n").into_bytes())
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
    for &name in names {
        // An object found is answered `<oid> <type> <size>`, then its bytes
        // and a line break; any other answer, `<name> missing`, holds none.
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
