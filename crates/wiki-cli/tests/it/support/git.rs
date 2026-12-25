//! The hermetic runner of git, for the tests that need a repository.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::thread;
use std::time::Instant;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;
use crate::support::spawned::Spawned;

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

    /// Puts a replacement Git on the command's PATH. Scripts can forward to REAL_GIT.
    pub(crate) fn substitute_git(&self, command: &mut Command, script: &str) -> TestResult {
        let bin = self.home().join("bin");
        fs::create_dir(&bin)?;
        let program = bin.join("git");
        fs::write(&program, format!("#!/bin/sh\n{script}\n"))?;
        fs::set_permissions(program, fs::Permissions::from_mode(0o755))?;
        command
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("REAL_GIT", real_git()?);
        Ok(())
    }

    /// Starts a command and waits for the Git child that a signal should interrupt.
    pub(crate) fn pause_at_git(
        &self,
        mut command: Command,
        operation: &str,
    ) -> TestResult<(Spawned, String)> {
        let script = r#"for arg; do
    if [ "$arg" = "$OPERATION" ]; then
        echo $$ > "$HOME/started"
        exec sleep "$PAUSE"
    fi
done
exec "$REAL_GIT" "$@""#;
        self.substitute_git(&mut command, script)?;
        command
            .env("OPERATION", operation)
            .env("PAUSE", (signal::DEADLINE * 2).as_secs().to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let run = Spawned::new(command)?;
        let started = self.home().join("started");
        let start = Instant::now();
        loop {
            if let Ok(text) = fs::read_to_string(&started)
                && let Some(pid) = text.strip_suffix('\n')
            {
                return Ok((run, pid.to_owned()));
            }
            anyhow::ensure!(
                start.elapsed() < signal::DEADLINE,
                "git {operation} did not start"
            );
            thread::sleep(signal::POLL);
        }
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
