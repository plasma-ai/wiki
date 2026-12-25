//! Searches below a candidate wiki root.
//!
//! The search for a declared wiki includes links and skips unreadable
//! folders. The search for a disconnected index skips links, sorts names
//! and reports listing failures. Keep these distinct because the first
//! match or failure determines the diagnostic.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;
use wiki_pytext::path;

use crate::context::Context;
use crate::context::Interrupted;
use crate::root::ResolveWikiError;
use crate::walk::INDEX;

/// Checks whether the project contains an indexed folder of its own.
pub(super) fn has_index(root: &Path, context: Context<'_>) -> Result<bool, Interrupted> {
    find(root, context, |folder| Ok(folder.join(INDEX).is_file())).map(|found| found.is_some())
}

/// Tests each folder's children in listing order before descending into
/// them in the same order. As in `os.walk`, links to folders are candidates
/// but the search never descends into them.
pub(super) fn find<E: From<Interrupted>>(
    root: &Path,
    context: Context<'_>,
    mut matches: impl FnMut(&Path) -> Result<bool, E>,
) -> Result<Option<PathBuf>, E> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        context.check_interrupt()?;
        let Some(children) = subfolders(&folder) else {
            continue;
        };
        for child in &children {
            if matches(child)? {
                return Ok(Some(child.clone()));
            }
        }
        stack.extend(
            children
                .into_iter()
                .rev()
                .filter(|child| !child.is_symlink()),
        );
    }
    Ok(None)
}

/// A failed listing discards even the entries read before the error.
fn subfolders(folder: &Path) -> Option<Vec<PathBuf>> {
    let mut children = Vec::new();
    for entry in fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        if entry.file_name().as_bytes().starts_with(b".") {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()) {
            children.push(entry.path());
        }
    }
    Some(children)
}

/// Finds an indexed subtree separated from `root` by an unindexed folder.
/// Check siblings in name order, then visit the last subtree first.
pub(super) fn island(
    root: &Path,
    context: Context<'_>,
) -> Result<Option<PathBuf>, ResolveWikiError> {
    let mut stack = vec![(root.to_path_buf(), true)];
    while let Some((folder, connected)) = stack.pop() {
        context.check_interrupt()?;
        let mut names = list(&folder).map_err(|error| ResolveWikiError::ListFolder {
            text: format!(
                "{}: {}",
                codec::os_error_text(&error),
                path::py_repr(&folder)
            ),
        })?;
        // Python sorts by code point. An undecodable byte sorts as its
        // surrogate, so byte order could report a different island.
        names.sort_by(|left, right| {
            codec::decode_surrogateescape(left.as_bytes())
                .cmp(codec::decode_surrogateescape(right.as_bytes()))
        });
        for name in names {
            if name.as_bytes().starts_with(b".") {
                continue;
            }
            let child = folder.join(name);
            if child.is_symlink() || !child.is_dir() {
                continue;
            }
            let indexed = child.join(INDEX).is_file();
            if indexed && !connected {
                return Ok(Some(child));
            }
            stack.push((child, connected && indexed));
        }
    }
    Ok(None)
}

fn list(folder: &Path) -> io::Result<Vec<OsString>> {
    fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect()
}
