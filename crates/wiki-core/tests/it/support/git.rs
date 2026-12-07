//! How a test's run finds git.

use std::env;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::path::Path;

use wiki_core::git::Git;

/// Returns the tests' own `PATH`, empty where it is not set.
#[expect(
    clippy::disallowed_methods,
    reason = "the tests find git and other programs on their own `PATH`"
)]
pub(crate) fn path() -> OsString {
    env::var_os("PATH").unwrap_or_default()
}

/// Returns how a run runs git, found on the tests' own `PATH`.
pub(crate) fn git() -> Git {
    git_on(&path())
}

/// Returns how a run runs git, found on `path`.
pub(crate) fn git_on(path: &OsStr) -> Git {
    Git::new([(OsString::from("PATH"), path.to_owned())])
}

/// Returns the environment of a run whose `PATH` is `path` and whose home,
/// git's own config folder among it, is `home`: `PATH`, `HOME` and
/// `XDG_CONFIG_HOME`.
pub(crate) fn vars(home: &Path, path: OsString) -> Vec<(OsString, OsString)> {
    let home = home.as_os_str().to_owned();
    vec![
        (OsString::from("PATH"), path),
        (OsString::from("HOME"), home.clone()),
        (OsString::from("XDG_CONFIG_HOME"), home),
    ]
}
