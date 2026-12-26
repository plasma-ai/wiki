//! Helpers shared by the tests in this binary: the hermetic runner of `wiki`.

use std::env;
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;

use tempfile::TempDir;

mod build_script;
pub(crate) mod git;
pub(crate) mod retrieval;
mod shell;
pub(crate) mod signal;
pub(crate) mod spawned;
pub(crate) mod tree;

/// The result a fallible test returns.
pub(crate) type TestResult<T = ()> = anyhow::Result<T>;

/// A fixed publication time for tests that compare the written stamps.
pub(crate) const NOW: &str = "2026-03-04T05:06:07Z";

/// The diagnostic emitted on every command with a fixed clock.
pub(crate) const CLOCK_WARNING: &str =
    "warning: WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n";

/// The native error text that the CLI includes in its diagnostics.
pub(crate) fn os_error(errno: i32) -> String {
    io::Error::from_raw_os_error(errno).to_string()
}

/// Returns a TZif file with one UTC+05:45 type and no transitions.
pub(crate) fn east_zone() -> Vec<u8> {
    let mut zone = b"TZif".to_vec();
    zone.extend([0; 16]);
    for count in [0_u32, 0, 0, 0, 1, 4] {
        zone.extend(count.to_be_bytes());
    }
    zone.extend(20_700_i32.to_be_bytes());
    zone.extend(b"\x00\x00ABC\x00");
    zone
}

/// A test's own root directory, holding the home, temporary and working
/// directories the binary runs with.
pub(crate) struct Sandbox {
    _guard: TempDir,
    root: PathBuf,
}

impl Sandbox {
    /// Creates the root and its three directories.
    pub(crate) fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        // A temporary directory is often behind a symlink, and the binary
        // prints real paths.
        let root = guard.path().canonicalize()?;
        for dir in ["home", "tmp", "work"] {
            fs::create_dir(root.join(dir))?;
        }
        Ok(Self {
            _guard: guard,
            root,
        })
    }

    /// Creates a declared wiki with an empty index in the working directory.
    pub(crate) fn wiki() -> TestResult<Self> {
        let sandbox = Self::new()?;
        let root = sandbox.work();
        fs::create_dir(root.join(".wiki"))?;
        fs::write(root.join(".wiki/settings.json"), "{}")?;
        fs::write(root.join("_index.md"), "")?;
        Ok(sandbox)
    }

    /// Returns the home directory the binary sees.
    pub(crate) fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// Returns the directory the binary runs in.
    pub(crate) fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    /// Builds the command that runs the binary with `args`.
    ///
    /// Use a private home and Git environment. Downloads are off unless a
    /// test supplies its own curl. Pass through the profile path so coverage
    /// includes the child without adding files to its working directory.
    pub(crate) fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wiki"));
        command
            .args(args)
            .current_dir(self.work())
            .stdin(Stdio::null())
            .env_clear()
            .env("HOME", self.home())
            .env("TMPDIR", self.root.join("tmp"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", &self.root)
            .env("OFFLINE_MODE", "true")
            .env("COLUMNS", "80");
        for name in ["PATH", "LLVM_PROFILE_FILE"] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    }

    /// Runs the binary with `args` and returns what a user would observe.
    pub(crate) fn run(&self, args: &[&str]) -> TestResult<RunOutput> {
        self.observe(self.command(args))
    }

    /// Runs `command` and returns what a user would observe.
    pub(crate) fn observe(&self, mut command: Command) -> TestResult<RunOutput> {
        let output = command.output()?;
        Ok(RunOutput {
            stdout: self.normalize(output.stdout)?,
            stderr: self.normalize(output.stderr)?,
            status: output.status,
        })
    }

    /// Checks a timely preflight refusal, including files reached through
    /// links into the private home. A blocked input must not hang the suite.
    pub(crate) fn assert_refused(&self, mut command: Command, expected: &[&str]) -> TestResult {
        let project = tree::tree(&self.work())?;
        let home = tree::tree(&self.home())?;
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let output = spawned::Spawned::new(command)?.finish()?;
        let stderr = self.normalize(output.stderr)?;
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(output.stdout.is_empty(), "{:?}", output.stdout);
        assert!(stderr.contains("error: "), "{stderr}");
        for text in expected {
            assert!(stderr.contains(text), "missing {text:?} in {stderr}");
        }
        assert_eq!(tree::tree(&self.work())?, project, "{stderr}");
        assert_eq!(tree::tree(&self.home())?, home, "{stderr}");
        Ok(())
    }

    /// Replaces only the temporary root. Whitespace is part of the command's data.
    fn normalize(&self, stream: Vec<u8>) -> TestResult<String> {
        Ok(String::from_utf8(stream)?.replace(&self.root.display().to_string(), "[ROOT]"))
    }
}

/// What a run of the binary showed: both streams and the exit status.
#[must_use]
pub(crate) struct RunOutput {
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) status: ExitStatus,
}

/// Renders the run as one string for a snapshot: stdout, then stderr under a
/// rule when it is not empty, then the status when it is not zero.
impl fmt::Display for RunOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.stdout)?;
        if !self.stderr.is_empty() {
            writeln!(f, "------- stderr -------")?;
            f.write_str(&self.stderr)?;
        }
        match self.status.code() {
            Some(0) => Ok(()),
            Some(code) => writeln!(f, "[exit status: {code}]"),
            None => writeln!(f, "[{}]", self.status),
        }
    }
}
