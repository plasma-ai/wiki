//! The hermetic runner of git, for the tests that need a repository.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use crate::support::Sandbox;
use crate::support::TestResult;

impl Sandbox {
    /// Builds a Git command with a private home and fixed identity.
    ///
    /// The command sees no configuration but git's defaults, and commits
    /// under a fixed name and date.
    pub(crate) fn git_command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        command
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .env_clear()
            .env("HOME", self.home())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z");
        for name in ["PATH", "LLVM_PROFILE_FILE"] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    }

    /// Runs Git and returns stdout without the final line break.
    pub(crate) fn git(&self, dir: &Path, args: &[&str]) -> TestResult<String> {
        let output = self.git_command(dir, args).output()?;
        anyhow::ensure!(
            output.status.success(),
            "git {args:?} should succeed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout)?;
        Ok(stdout.strip_suffix('\n').unwrap_or(&stdout).to_owned())
    }
}

/// Returns the real git, the first on the tests' own `PATH`.
pub(crate) fn real_git() -> TestResult<PathBuf> {
    env::var_os("PATH")
        .and_then(|path| {
            env::split_paths(&path)
                .map(|folder| folder.join("git"))
                .find(|program| program.is_file())
        })
        .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))
}

/// Writes to `bin` a stand-in `git` that, for a call of `subcommand`, writes
/// its pid to the file `started` and then sleeps far past the test, and
/// hands every other call to the real git at `real`.
pub(crate) fn stand_in(bin: &Path, real: &Path, started: &Path, subcommand: &str) -> TestResult {
    fs::create_dir_all(bin)?;
    let program = bin.join("git");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\nfor arg; do if [ \"$arg\" = {subcommand} ]; then echo $$ > '{}'; exec sleep 60; fi; done\nexec '{}' \"$@\"\n",
            started.display(),
            real.display()
        ),
    )?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    Ok(())
}
