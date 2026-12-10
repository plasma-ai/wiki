//! The values the binary reads from its environment.

use std::env;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

use wiki_core::git::Git;
use wiki_pytext::time;

/// The environment, read once at startup.
#[derive(Debug)]
pub(crate) struct Config {
    /// The user's home directory, when `HOME` names one, which `install`
    /// reads.
    pub(crate) home: Option<PathBuf>,
    /// The user's home directory as Python's `expanduser` reads `~`, which
    /// the resolution of a wiki's root reads: `HOME`, even empty, or the
    /// user's entry in the user database where `HOME` is not set.
    pub(crate) user_home: Option<PathBuf>,
    /// The user's config home, when `WIKI_CONFIG_DIR` names one in place of
    /// `.wiki` in the home directory.
    pub(crate) config_dir: Option<PathBuf>,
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
    /// The value of `WIKI_FREEZE_TIME`, which `app::clock::pinned_now` judges
    /// as each command starts, as v1 does.
    pub(crate) freeze_time: Option<OsString>,
    /// How the engine runs git: in this environment, less the variables
    /// that would point git at another repository.
    pub(crate) git: Git,
    /// The value of `WIKI_THREADS`, the size of the engine's thread pool,
    /// which `app::threads::build_pool` judges as each command starts.
    pub(crate) threads: Option<OsString>,
    /// The file the wall time of each stage of a run is appended to, when
    /// `WIKI_TIMINGS` names one.
    pub(crate) timings: Option<PathBuf>,
    /// The environment as the binary was given it, which `init` and
    /// `config` read `OFFLINE_MODE` from and run `curl` in.
    pub(crate) env: Vec<(OsString, OsString)>,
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
            // NOTE: Python reads a `HOME` that is set, even empty, and only
            // where it is not set the user's own entry, through
            // `pwd.getpwuid`. std reads an empty `HOME` as not set, so it
            // serves for the entry alone, which it reads through
            // `getpwuid_r`.
            user_home: env::var_os("HOME")
                .map(PathBuf::from)
                .or_else(env::home_dir),
            config_dir: env::var_os("WIKI_CONFIG_DIR")
                .filter(|config_dir| !config_dir.is_empty())
                .map(PathBuf::from),
            trace: env::var_os("WIKI_TRACE")
                .filter(|trace| !trace.is_empty())
                .map(PathBuf::from),
            tzpath: time::tzpath(env::var_os("PYTHONTZPATH").as_deref()),
            temp: env::temp_dir(),
            cwd: env::current_dir(),
            freeze_time: env::var_os("WIKI_FREEZE_TIME"),
            git: Git::new(env::vars_os()),
            threads: env::var_os("WIKI_THREADS").filter(|threads| !threads.is_empty()),
            timings: env::var_os("WIKI_TIMINGS")
                .filter(|timings| !timings.is_empty())
                .map(PathBuf::from),
            env: env::vars_os().collect(),
        }
    }
}
