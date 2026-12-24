//! The readers of a tree a test compares before and after a run.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use crate::support::TestResult;

/// A file's mode includes its type. Keep its bytes or the raw link target.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    mode: u32,
    contents: Option<Vec<u8>>,
}

/// Returns every entry below `root` with what it is and its mode, a link
/// with its target and a file with its bytes, in the order of their paths.
/// git's own folder is left out but for its config, which the wiring of the
/// merge driver writes.
pub(crate) fn tree(root: &Path) -> TestResult<Vec<(PathBuf, Entry)>> {
    let mut entries = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root)?.to_path_buf();
            if relative.starts_with(".git")
                && relative != Path::new(".git")
                && relative != Path::new(".git/config")
            {
                continue;
            }
            let metadata = fs::symlink_metadata(&path)?;
            let mode = metadata.permissions().mode();
            let contents = if metadata.is_symlink() {
                Some(fs::read_link(&path)?.into_os_string().into_encoded_bytes())
            } else if metadata.is_file() {
                match fs::read(path) {
                    Ok(bytes) => Some(bytes),
                    Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => None,
                    Err(error) => return Err(error.into()),
                }
            } else {
                if metadata.is_dir() {
                    pending.push(path);
                }
                None
            };
            entries.push((relative, Entry { mode, contents }));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}
