//! The readers of a tree a test compares before and after a run.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use crate::support::TestResult;

/// Returns every entry below `root` with what it is and its mode, a link
/// with its target and a file with its bytes, in the order of their paths.
/// git's own folder is left out but for its config, which the wiring of the
/// merge driver writes.
pub(crate) fn tree(root: &Path) -> TestResult<Vec<(PathBuf, String)>> {
    let mut entries = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root)?.to_path_buf();
            if relative.starts_with(".git") && relative != Path::new(".git/config") {
                if relative == Path::new(".git") {
                    pending.push(path);
                }
                continue;
            }
            let metadata = fs::symlink_metadata(&path)?;
            let mode = metadata.permissions().mode();
            let kind = if metadata.is_symlink() {
                format!("link to {}", fs::read_link(&path)?.display())
            } else if metadata.is_dir() {
                pending.push(path.clone());
                "folder".to_owned()
            } else if metadata.is_file() {
                match fs::read(&path) {
                    Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    Err(_) => "unreadable".to_owned(),
                }
            } else {
                "other".to_owned()
            };
            entries.push((relative, format!("{mode:o} {kind}")));
        }
    }
    entries.sort();
    Ok(entries)
}

/// Returns every entry below `root` read through its links, a file with its
/// bytes and a folder with none, in the order of their paths: a linked
/// folder is walked and a linked file read, so a tree reads as it would
/// with each link's target in its place.
pub(crate) fn resolved(root: &Path) -> TestResult<Vec<(PathBuf, Option<Vec<u8>>)>> {
    let mut entries = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root)?.to_path_buf();
            if fs::metadata(&path)?.is_dir() {
                pending.push(path);
                entries.push((relative, None));
            } else {
                entries.push((relative, Some(fs::read(&path)?)));
            }
        }
    }
    entries.sort();
    Ok(entries)
}
