//! The values the binary reads from its environment.

use std::env;
use std::io;
use std::path::PathBuf;

use wiki_pytext::time;

/// The environment, read once at startup.
#[derive(Debug)]
pub(crate) struct Config {
    /// The user's home directory, when `HOME` names one.
    pub(crate) home: Option<PathBuf>,
    /// The file the identity record is appended to, when `WIKI_TRACE` names
    /// one.
    pub(crate) trace: Option<PathBuf>,
    /// The folders a named zone's file is looked for in, as v1's `zoneinfo`
    /// reads them from `PYTHONTZPATH`.
    pub(crate) tzpath: Vec<PathBuf>,
    /// The folder for temporary files, which `TMPDIR` names.
    pub(crate) temp: PathBuf,
    /// The working folder, which a relative path is read from, or the error
    /// of its read: Python reads it only when it resolves such a path, so a
    /// command that resolves none runs in a folder that is gone, and one
    /// that resolves one prints the error's own text.
    pub(crate) cwd: Result<PathBuf, io::Error>,
}

impl Config {
    /// Reads the environment variables the binary uses, and the working
    /// folder.
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the one place that reads the environment and the working folder"
    )]
    pub(crate) fn from_env() -> Self {
        Self {
            home: env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(PathBuf::from),
            trace: env::var_os("WIKI_TRACE")
                .filter(|trace| !trace.is_empty())
                .map(PathBuf::from),
            tzpath: time::tzpath(env::var_os("PYTHONTZPATH").as_deref()),
            temp: env::temp_dir(),
            cwd: env::current_dir(),
        }
    }
}
