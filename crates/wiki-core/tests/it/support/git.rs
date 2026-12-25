//! How a test's run finds git.

use std::env;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use wiki_core::git::Git;

use crate::support::TestResult;

/// Returns the tests' own `PATH`, empty where it is not set.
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

/// Runs a competing edit at a Git boundary, then hands the call to the real Git.
pub(crate) fn intercept_git(
    home: &Path,
    root: &Path,
    operation: &str,
    action: &str,
) -> TestResult<Git> {
    let bin = home.join("bin");
    fs::create_dir_all(&bin)?;
    let program = bin.join("git");
    fs::write(
        &program,
        format!(
            r#"#!/bin/sh
set -e
PATH="${{PATH#*:}}"
for arg; do
    if [ "$arg" = '{operation}' ]; then
        {action}
        break
    fi
done
exec git "$@"
"#
        ),
    )?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    let search = env::join_paths([bin].into_iter().chain(env::split_paths(&path())))?;
    let mut vars = vars(home, search);
    vars.push(("root".into(), root.as_os_str().to_owned()));
    Ok(Git::new(vars))
}
