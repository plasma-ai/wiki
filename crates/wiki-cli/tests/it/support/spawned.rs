//! The guard of a run a test spawns, which may go on for ever.

use std::env;
use std::io;
use std::io::Read;
use std::os::unix::process::CommandExt as _;
use std::panic;
use std::process::Child;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;
use std::thread;
use std::thread::JoinHandle;
use std::time::Instant;

use crate::support::TestResult;
use crate::support::signal;

/// A run of the binary that a test spawned: in a process group of its own,
/// which is killed and the run reaped when the guard is dropped, whatever
/// way the test ends, since a [`Child`] does not kill on drop.
pub(crate) struct Spawned {
    /// The run, until it is reaped.
    child: Option<Child>,
}

impl Spawned {
    /// Spawns `command` in a process group of its own.
    pub(crate) fn new(mut command: Command) -> TestResult<Self> {
        command.process_group(0);
        Ok(Self {
            child: Some(command.spawn()?),
        })
    }

    /// Returns the run.
    pub(crate) fn child(&mut self) -> &mut Child {
        self.child
            .as_mut()
            .expect("a run is held until it is reaped")
    }

    /// Waits for the run to end, up to [`signal::DEADLINE`], and returns how
    /// it ended with what it printed on each pipe the test has not taken.
    /// Each pipe is read on a thread of its own while the run is waited
    /// for, as [`Child::wait_with_output`] reads them, so a run that fills a
    /// pipe still ends.
    ///
    /// # Errors
    ///
    /// Fails where the run outlasts the deadline, which the guard then
    /// kills, or where a pipe cannot be read.
    pub(crate) fn finish(mut self) -> TestResult<Output> {
        let child = self.child();
        let stdout = child.stdout.take().map(read);
        let stderr = child.stderr.take().map(read);
        let begun = Instant::now();
        let status = loop {
            if let Some(status) = self.child().try_wait()? {
                break status;
            }
            anyhow::ensure!(
                begun.elapsed() < signal::DEADLINE,
                "the run should end within {:?}",
                signal::DEADLINE
            );
            thread::sleep(signal::POLL);
        };
        self.child = None;
        Ok(Output {
            status,
            stdout: joined(stdout)?,
            stderr: joined(stderr)?,
        })
    }
}

impl Drop for Spawned {
    /// Kills the run's process group and reaps the run, where it is held.
    #[expect(
        clippy::disallowed_methods,
        reason = "the harness finds `kill` on its own `PATH`"
    )]
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let mut command = Command::new("kill");
        command
            .args(["-s", "KILL", "--", &format!("-{}", child.id())])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .env_clear();
        if let Some(path) = env::var_os("PATH") {
            command.env("PATH", path);
        }
        // A group that has ended already makes `kill` fail, which is no
        // failure here.
        let _ = command.status();
        // A run outside its group, or one that has ended, is killed here or
        // needs no kill.
        let _ = child.kill();
        // The wait reaps the run; one that cannot be waited for is gone.
        let _ = child.wait();
    }
}

/// Reads `pipe` to its end on a thread of its own.
fn read(mut pipe: impl Read + Send + 'static) -> JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).map(|_| bytes)
    })
}

/// Returns what the reader `reader` read, or nothing where the pipe was
/// not the guard's to read.
fn joined(reader: Option<JoinHandle<io::Result<Vec<u8>>>>) -> TestResult<Vec<u8>> {
    match reader {
        Some(reader) => Ok(reader
            .join()
            .unwrap_or_else(|payload| panic::resume_unwind(payload))?),
        None => Ok(Vec::new()),
    }
}
