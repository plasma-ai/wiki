//! Filesystem fixtures and root paths shared by the comparison probes.

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::process;

use wiki_pytext::path;

use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// The page name used by probes that supply their own file.
pub(super) const PAGE: &str = "page.md";

/// Runs one probe in a fresh directory and removes it even on a request error.
pub(super) fn in_temp<T>(
    arguments: &Arguments<'_>,
    run: impl FnOnce(&Path) -> Result<T, InvalidRequestError>,
) -> Result<T, InvalidRequestError> {
    let folder = fresh(&arguments.config.temp).map_err(InvalidRequestError::Unbuilt)?;
    let result = run(&folder);
    // A request error takes precedence over a cleanup error.
    let removed = fs::remove_dir_all(&folder);
    let value = result?;
    removed.map_err(InvalidRequestError::Unbuilt)?;
    Ok(value)
}

fn fresh(temp: &Path) -> io::Result<PathBuf> {
    let mut count = 0_u32;
    loop {
        let folder = temp.join(format!("wiki-probe-{}-{count}", process::id()));
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => count += 1,
            Err(error) => return Err(error),
        }
    }
}

/// Reads and resolves the request's `root` argument.
pub(super) fn root(arguments: &mut Arguments<'_>) -> Result<PathBuf, InvalidRequestError> {
    let root = arguments.text("root")?;
    resolve(Path::new(root), arguments.cwd()?)
}

pub(super) fn resolve(folder: &Path, cwd: &Path) -> Result<PathBuf, InvalidRequestError> {
    path::realpath(folder, cwd)
        .map_err(|error| InvalidRequestError::Unbuilt(io::Error::other(error)))
}

/// Replaces a complete root prefix so replies from two working trees compare equal.
pub(super) fn rooted(resolved: &str, real: &str) -> String {
    match resolved.strip_prefix(real) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("<root>{rest}"),
        _ => resolved.to_owned(),
    }
}
