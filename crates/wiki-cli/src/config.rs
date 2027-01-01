//! The values the binary reads from its environment.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::PathBuf;

use wiki_core::git::Git;
use wiki_core::root::Places;
use wiki_core::settings::Settings;
use wiki_pytext::time;

/// The environment, read once at startup.
#[derive(Debug)]
pub(crate) struct Config {
    /// Home for root discovery and skill installation.
    pub(crate) user_home: Option<PathBuf>,
    /// Destination for the binary identity record (`WIKI_TRACE`).
    pub(crate) trace: Option<PathBuf>,
    /// Time zone search path from `TZDIR` or the system defaults.
    pub(crate) tzpath: Vec<PathBuf>,
    /// Defer lookup errors until a command needs the working directory.
    /// Commands using absolute paths can still run from a deleted directory.
    pub(crate) cwd: Result<PathBuf, io::Error>,
    /// The shell's logical path, including any symlinks a write must check.
    pub(crate) pwd: Option<PathBuf>,
    /// Optional clock override, validated before every public command.
    pub(crate) freeze_time: Option<OsString>,
    /// Git environment without overrides pointing at another repository.
    pub(crate) git: Git,
    /// Worker count requested by `WIKI_THREADS`.
    pub(crate) threads: Option<OsString>,
    /// Destination for stage timings (`WIKI_TIMINGS`).
    pub(crate) timings: Option<PathBuf>,
    /// Destination for structured passage retrieval traces (`WIKI_SEARCH_TRACE`).
    pub(crate) search_trace: Option<PathBuf>,
    /// Optional caller-supplied correlation identifier (`WIKI_SEARCH_TRACE_ID`).
    pub(crate) search_trace_id: Option<String>,
    /// Original environment for offline mode, curl and the merge driver.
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
        let env: Vec<(OsString, OsString)> = env::vars_os().collect();
        let search_trace = env::var_os("WIKI_SEARCH_TRACE")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        let search_trace_id = search_trace.as_ref().and_then(|_| {
            env::var_os("WIKI_SEARCH_TRACE_ID")
                .and_then(|v| v.into_string().ok())
                .filter(|v| !v.is_empty())
        });
        Self {
            // An explicitly empty HOME must not redirect an install to the
            // account's home directory. Only look up a missing variable.
            user_home: env::var_os("HOME")
                .map(PathBuf::from)
                .or_else(env::home_dir),
            trace: env::var_os("WIKI_TRACE")
                .filter(|trace| !trace.is_empty())
                .map(PathBuf::from),
            tzpath: time::tzpath(env::var_os("TZDIR").as_deref()),
            cwd: env::current_dir(),
            pwd: logical_cwd(env::var_os("PWD")),
            freeze_time: env::var_os("WIKI_FREEZE_TIME"),
            git: Git::new(env.iter().cloned()),
            threads: env::var_os("WIKI_THREADS").filter(|threads| !threads.is_empty()),
            timings: env::var_os("WIKI_TIMINGS")
                .filter(|timings| !timings.is_empty())
                .map(PathBuf::from),
            search_trace,
            search_trace_id,
            env,
        }
    }

    /// Settings are read lazily, using the time zone path from startup.
    pub(crate) fn settings(&self, root: PathBuf) -> Settings {
        Settings::new(root, self.tzpath.clone())
    }

    /// Borrows both locations used for root discovery.
    pub(crate) fn places(&self) -> Places<'_> {
        Places {
            cwd: self.cwd.as_deref(),
            home: self.user_home.as_deref(),
        }
    }
}

/// Accepts an absolute `PWD` without dot components that names the current directory.
fn logical_cwd(pwd: Option<OsString>) -> Option<PathBuf> {
    let pwd = PathBuf::from(pwd?);
    let dotted = pwd
        .as_os_str()
        .as_bytes()
        .split(|&byte| byte == b'/')
        .any(|part| part == b"." || part == b"..");
    if !pwd.is_absolute() || dotted {
        return None;
    }
    let named = fs::metadata(&pwd).ok()?;
    let here = fs::metadata(".").ok()?;
    ((named.dev(), named.ino()) == (here.dev(), here.ino())).then_some(pwd)
}
