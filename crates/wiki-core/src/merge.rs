//! Git's `wiki _merge %O %A %B %L %P` driver.
//!
//! The repository path (`%P`) selects the merge. Every `_index.md` under
//! a declared wiki root uses [`INDEX_MERGE`], even in an excluded folder.
//! Other files use Git's text merge. The driver can settle timestamps on
//! indexes and managed pages, but skips that step for wikis with a custom
//! hook. It never executes the hook.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitStatus;

use wiki_pytext::path;
use wiki_pytext::path::PurePath;

use crate::child;
use crate::child::RunChildError;
use crate::context::Context;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::git;
use crate::git::Git;
use crate::git::IgnoreProbe;
use crate::git::InputError;
use crate::read;
use crate::root::HOOK;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::stamp;
use crate::stamp::MergeBlocks;
use crate::walk;
use crate::walk::INDEX;

mod index;

pub use crate::merge::index::INDEX_MERGE;
pub use crate::merge::index::canonicalize_index;

/// Git stops a merge only for driver exits above 128.
const FATAL_EXIT: u8 = 255;

/// The files and conflict marker size Git passes to the driver.
#[derive(Debug, Clone, Copy)]
pub struct MergeFiles<'a> {
    /// The common ancestor's copy (`%O`).
    pub base: &'a Path,
    /// The current branch's copy (`%A`), which receives the merge.
    pub ours: &'a Path,
    /// The other branch's copy (`%B`).
    pub theirs: &'a Path,
    /// The size of a conflict marker (`%L`), as Git gives it.
    pub marker_size: &'a OsStr,
    /// The file's pathname (`%P`), relative to the top of the work tree.
    pub pathname: &'a OsStr,
}

/// The environment for the merge and its Git probes.
#[derive(Debug, Clone, Copy)]
pub struct MergeEnvironment<'a> {
    /// The driver's own environment, passed to the merge process.
    pub env: &'a [(OsString, OsString)],
    /// The Git configuration for probing ignore rules.
    pub git: &'a Git,
    /// The search path for named time zones.
    pub tzpath: &'a [PathBuf],
    /// The working folder, if available.
    pub cwd: Option<&'a Path>,
}

/// The result returned to Git.
#[derive(Debug)]
pub struct Merged {
    /// The merge process's exit code, except for exit 128 and unreadable
    /// inputs (255), binary conflicts (1) and signals (the low byte of
    /// the negated signal number).
    pub code: u8,
    /// What the merge wrote on stdout.
    pub stdout: Vec<u8>,
    /// What the merge wrote on stderr.
    pub stderr: Vec<u8>,
}

/// Merges Git's three inputs into `files.ours`.
///
/// A binary conflict or an unreadable input leaves all three files intact.
/// Stamp and index repairs are best effort and never change the merge verdict.
///
/// # Errors
///
/// Returns [`RunChildError`] if the merge process cannot start or run,
/// or if `context` asks the driver to stop.
pub fn merge(
    files: MergeFiles<'_>,
    environment: MergeEnvironment<'_>,
    context: Context<'_>,
) -> Result<Merged, RunChildError> {
    // Check every input before restamping can erase a NUL. Git's text
    // merge reports the same failure for binary files and read errors,
    // but only a read error should stop the whole merge.
    let paths = [files.ours, files.base, files.theirs];
    let mut sides: [Vec<u8>; 3] = Default::default();
    for (side, contents) in paths.into_iter().zip(&mut sides) {
        context.check_interrupt()?;
        let (code, message) = match read::read_regular(Path::new(""), side) {
            Ok(bytes) if !bytes.contains(&0) => {
                *contents = bytes;
                continue;
            }
            Ok(_) => (
                1,
                format!("Cannot merge binary files: {}", path::diagnostic(side)),
            ),
            Err(error) => (FATAL_EXIT, error.to_string()),
        };
        return Ok(Merged {
            code,
            stdout: Vec::new(),
            stderr: format!("error: {message}\n").into_bytes(),
        });
    }

    let wiki = wiki_file(files.pathname);
    let is_index = wiki.as_ref().is_some_and(|(_, file)| file.ends_with(INDEX));
    let mut keys = Vec::new();
    let mut canonicalize = false;
    if let Some((folder, relative)) = wiki
        && let Some(blocks) = editable_blocks(&sides)
    {
        if is_index {
            keys = index::generated_keys(&blocks);
        }
        if let Some(root) = resolve_root(&folder, environment.cwd) {
            let settings = Settings::new(root.clone(), environment.tzpath.to_vec());
            // Only restore canonical order if our original index already used it.
            let [ours, _, _] = &sides;
            canonicalize = is_index && str::from_utf8(ours).is_ok_and(index::is_canonical);
            if is_index || manages_page(&root, &relative, &settings, environment.git, context)? {
                merge_stamps(&settings, files, &mut sides, &blocks, context)?;
            }
        }
    }

    let (program, args) = if is_index {
        ("bash", index::args(paths, files.marker_size, &sides, keys))
    } else {
        ("git", text_args(paths, files.marker_size))
    };
    drop(sides);
    let finished = child::run(program, &args, environment.env, None, context)?;
    let code = driver_code(finished.status);
    if code == 0 && canonicalize {
        index::canonicalize_file(files.ours, context)?;
    }
    Ok(Merged {
        code,
        stdout: finished.stdout,
        stderr: finished.stderr,
    })
}

/// Finds the nearest declared wiki and the file's path below it. Git runs
/// the driver at the work tree root. Drop empty and `.` components while
/// preserving `..` and arbitrary filename bytes.
fn wiki_file(pathname: &OsStr) -> Option<(PathBuf, PathBuf)> {
    let path: PathBuf = Path::new(pathname)
        .components()
        .filter(|&component| component != Component::CurDir)
        .collect();
    let folder = path
        .parent()?
        .ancestors()
        .find(|folder| folder.join(SETTINGS).is_file())?;
    let relative = path
        .strip_prefix(folder)
        .expect("the folder is an ancestor");
    Some((folder.to_owned(), relative.to_owned()))
}

/// Both kinds of merge write keys at column zero. Inserting a key there
/// would break a flow or indented mapping even if the YAML is readable.
fn editable_blocks(sides: &[Vec<u8>; 3]) -> Option<MergeBlocks> {
    let blocks = sides
        .each_ref()
        .map(|side| wiki_format::parse_page(&String::from_utf8_lossy(side)).0);
    if blocks
        .iter()
        .flatten()
        .any(|block| block.is_unaddressable() || block.is_nonmapping())
    {
        return None;
    }
    Some(blocks)
}

fn resolve_root(folder: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
    if folder.join(HOOK).exists() {
        return None;
    }
    path::realpath(folder, cwd?).ok()
}

/// An unreadable policy or an unavailable ignore probe leaves the page to Git.
fn manages_page(
    root: &Path,
    relative: &Path,
    settings: &Settings,
    git: &Git,
    context: Context<'_>,
) -> Result<bool, RunChildError> {
    let Some(relative) = relative.to_str() else {
        return Ok(false);
    };
    if !walk::is_page(relative) || PurePath::name_of(relative) == INDEX {
        return Ok(false);
    }
    if relative.split('/').any(|part| part.starts_with('.')) {
        return Ok(false);
    }
    match settings.exclude() {
        Ok(exclude) if exclude.exclusions.excluded_by(relative).is_none() => {}
        _ => return Ok(false),
    }
    let candidates = [".", INDEX, relative];
    match git::check_ignore(git, root, candidates, context) {
        Ok(IgnoreProbe::Unavailable) => Ok(false),
        Ok(probe) => Ok(!probe.fences(relative.as_bytes())),
        Err(InputError::Git(RunChildError::Interrupted(interrupted))) => Err(interrupted.into()),
        Err(_) => Ok(false),
    }
}

/// Stops at the first failed rewrite and leaves the remaining work to Git.
fn merge_stamps(
    settings: &Settings,
    files: MergeFiles<'_>,
    sides: &mut [Vec<u8>; 3],
    blocks: &MergeBlocks,
    context: Context<'_>,
) -> Result<(), RunChildError> {
    // The script can copy undecodable bytes. Restamping requires all
    // three texts to match the blocks read with lossy decoding.
    let [Ok(ours), Ok(_), Ok(theirs)] = sides.each_ref().map(|side| str::from_utf8(side)) else {
        return Ok(());
    };
    let Ok(policy) = settings.timestamp() else {
        return Ok(());
    };
    let Ok((ours_settled, theirs_settled)) = stamp::settle_parsed(blocks, ours, theirs, policy)
    else {
        return Ok(());
    };
    // A multiline stamp can move the closing fence. The script must get
    // the boundaries of what was actually written on each side.
    let [ours, _, theirs] = sides;
    for (path, side, settled) in [
        (files.ours, ours, ours_settled),
        (files.theirs, theirs, theirs_settled),
    ] {
        if settled.as_bytes() == side.as_slice() {
            continue;
        }
        if !write(path, &settled, context)? {
            break;
        }
        *side = settled.into_bytes();
    }
    Ok(())
}

/// Only an interruption can abort the merge during a best-effort repair.
fn write(path: &Path, text: &str, context: Context<'_>) -> Result<bool, RunChildError> {
    match filesystem::write_atomic(path, text.as_bytes(), context) {
        Ok(()) => Ok(true),
        Err(WriteAtomicError::Interrupted(interrupted)) => Err(interrupted.into()),
        Err(_) => Ok(false),
    }
}

fn text_args(paths: [&Path; 3], marker_size: &OsStr) -> Vec<OsString> {
    let mut args: Vec<OsString> = git::OPTIONS.iter().map(OsString::from).collect();
    let mut marker = OsString::from("--marker-size=");
    marker.push(marker_size);
    args.extend([OsString::from("merge-file"), marker]);
    args.extend(["-L", "ours", "-L", "base", "-L", "theirs"].map(OsString::from));
    args.extend(paths.map(OsString::from));
    args
}

/// `git merge-file` counts conflicts up to 127. Its exit 128 means failure,
/// which Git would mistake for a conflict from a driver. Signal exits
/// follow Python's `SystemExit` convention modulo 256.
fn driver_code(status: ExitStatus) -> u8 {
    match status.code() {
        Some(128) => FATAL_EXIT,
        code => code
            .or_else(|| status.signal().map(i32::wrapping_neg))
            .map_or(1, |code| code.to_le_bytes()[0]),
    }
}
