//! The values the binary reads from its environment.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::PathBuf;

use wiki_core::git::Git;
use wiki_pytext::time;

/// The environment, read once at startup.
#[derive(Debug)]
pub(crate) struct Config {
    /// The user's home directory as Python's `expanduser` reads `~`, which
    /// the resolution of a wiki's root and `install` read: `HOME`, even
    /// empty, or the user's entry in the user database where `HOME` is not
    /// set.
    pub(crate) user_home: Option<PathBuf>,
    /// The file the identity record is appended to, when `WIKI_TRACE` names
    /// one.
    pub(crate) trace: Option<PathBuf>,
    /// The folders a named zone's file is looked for in: the one `TZDIR`
    /// names, or the system's.
    pub(crate) tzpath: Vec<PathBuf>,
    #[cfg(feature = "probe")]
    /// The folder for temporary files, which `TMPDIR` names.
    pub(crate) temp: PathBuf,
    /// The working folder, which a relative path is read from, or the error
    /// of its read: Python reads it only when it resolves such a path, so a
    /// command that resolves none runs in a folder that is gone, and one
    /// that resolves one prints the error's own text.
    pub(crate) cwd: Result<PathBuf, io::Error>,
    /// The working folder as the shell reached it, from `PWD`, where `PWD`
    /// names it ([`logical_cwd`]): a command that writes in the wiki checks
    /// the symlinks on it, since the working folder's own path shows none.
    pub(crate) pwd: Option<PathBuf>,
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
    /// `config` read `OFFLINE_MODE` from and run `curl` in, and the merge
    /// driver runs its merge in.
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
        Self {
            // NOTE: Python reads a `HOME` that is set, even empty, and only
            // where it is not set the user's own entry, through
            // `pwd.getpwuid`. std reads an empty `HOME` as not set, so it
            // serves for the entry alone, which it reads through
            // `getpwuid_r`.
            user_home: env::var_os("HOME")
                .map(PathBuf::from)
                .or_else(env::home_dir),
            trace: env::var_os("WIKI_TRACE")
                .filter(|trace| !trace.is_empty())
                .map(PathBuf::from),
            tzpath: time::tzpath(env::var_os("TZDIR").as_deref()),
            #[cfg(feature = "probe")]
            temp: env::temp_dir(),
            cwd: env::current_dir(),
            pwd: logical_cwd(env::var_os("PWD")),
            freeze_time: env::var_os("WIKI_FREEZE_TIME"),
            git: Git::new(env.iter().cloned()),
            threads: env::var_os("WIKI_THREADS").filter(|threads| !threads.is_empty()),
            timings: env::var_os("WIKI_TIMINGS")
                .filter(|timings| !timings.is_empty())
                .map(PathBuf::from),
            env,
        }
    }
}

/// Returns `pwd`, the value of `PWD`, where it names the working folder, as
/// v1's `_logical_cwd` reads it and `pwd -L` does: an absolute path with no
/// `.` or `..` part, of the working folder's device and inode.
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

#[cfg(test)]
mod tests {
    use std::os::unix;

    use super::*;

    /// Checks that a valid shell path keeps its symlink spelling and a stale or dotted one is ignored.
    #[test]
    fn pwd_preserves_the_route_to_the_working_directory() -> anyhow::Result<()> {
        let project = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let alias = project.path().join("checkout");
        // Cargo runs this test in the package directory.
        let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        unix::fs::symlink(&here, &alias)?;
        for path in [&here, &alias] {
            assert_eq!(
                logical_cwd(Some(path.as_os_str().to_owned())).as_ref(),
                Some(path)
            );
        }
        for path in [
            alias.join("."),
            alias.join("src/.."),
            alias.join("src"),
            project.path().join("missing"),
            PathBuf::from("src/.."),
        ] {
            assert_eq!(
                logical_cwd(Some(path.as_os_str().to_owned())),
                None,
                "{path:?}"
            );
        }
        assert_eq!(logical_cwd(None), None);
        Ok(())
    }
}
