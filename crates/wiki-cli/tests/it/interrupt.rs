//! Tests for SIGINT and SIGTERM, sent to a probe that waits for its next
//! request.

use std::io;
use std::io::BufRead as _;
use std::io::BufReader;
use std::io::Read as _;
use std::io::Write as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Child;
use std::process::ChildStdin;
use std::process::ChildStdout;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;

/// The number of SIGINT.
const SIGINT: i32 = 2;

/// The number of SIGTERM.
const SIGTERM: i32 = 15;

/// One request of the probe.
const REQUEST: &str = "{\"name\": \"py_repr\", \"args\": {\"text\": \"x\"}}\n";

/// The answer to [`REQUEST`].
const ANSWER: &str = "{\"returned\":\"'x'\"}\n";

/// How long a signal is given to arrive, and a run to end.
const PATIENCE: Duration = Duration::from_millis(300);

/// Checks that SIGINT lets the run go on to its next check of the signal,
/// where it stops: the request read after the signal is not answered, the
/// run prints `Interrupted.` and exits 130, as v1 does.
#[test]
fn sigint_stops_the_run_at_its_next_check_and_exits_130() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut probe = Probe::start(&sandbox)?;
    signal::send(&probe.child, "INT")?;
    probe.assert_running()?;
    probe.stdin.write_all(REQUEST.as_bytes())?;
    let (status, stdout, stderr) = probe.finish()?;
    assert_eq!(status.code(), Some(130), "{stderr}");
    assert_eq!((stdout.as_str(), stderr.as_str()), ("", "Interrupted.\n"));
    Ok(())
}

/// Checks that SIGTERM lets the run unwind, and that the run then ends by
/// the signal, with nothing printed.
#[test]
fn sigterm_unwinds_and_ends_the_run_by_the_signal() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut probe = Probe::start(&sandbox)?;
    signal::send(&probe.child, "TERM")?;
    probe.assert_running()?;
    let (status, stdout, stderr) = probe.finish()?;
    assert_eq!(status.signal(), Some(SIGTERM), "{stderr}");
    assert_eq!((stdout.as_str(), stderr.as_str()), ("", ""));
    Ok(())
}

/// Checks that SIGINT still prints `Interrupted.` and exits 130, as v1 does,
/// when the reader closes stdout while an answer waits to be written to it.
#[test]
fn sigint_exits_130_after_stdout_closes_on_a_held_answer() -> TestResult {
    let sandbox = Sandbox::new()?;
    let Probe {
        mut child,
        mut stdin,
        stdout,
    } = Probe::start(&sandbox)?;
    // Nothing reads the answers, so they fill the pipe, and the probe then
    // waits on the write of one; the requests fail once the run has ended.
    let writer = thread::spawn(move || -> io::Result<()> {
        for _ in 0..100_000 {
            stdin.write_all(REQUEST.as_bytes())?;
        }
        Ok(())
    });
    thread::sleep(PATIENCE);
    signal::send(&child, "INT")?;
    thread::sleep(PATIENCE);
    anyhow::ensure!(child.try_wait()?.is_none(), "the run ended");
    drop(stdout);
    let output = child.wait_with_output()?;
    assert!(writer.join().is_ok_and(|written| written.is_err()));
    let stderr = String::from_utf8(output.stderr)?;
    assert_eq!(output.status.code(), Some(130), "{stderr}");
    assert_eq!(stderr, "Interrupted.\n");
    Ok(())
}

/// Checks that SIGINT whose `Interrupted.` meets a closed stderr ends the
/// run with exit 1, as v1's parser ends a run whose write meets a closed
/// pipe outside the command body.
#[test]
fn sigint_exits_1_when_stderr_is_closed() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut probe = Probe::start(&sandbox)?;
    drop(probe.child.stderr.take());
    signal::send(&probe.child, "INT")?;
    probe.assert_running()?;
    probe.stdin.write_all(REQUEST.as_bytes())?;
    let (status, stdout, _) = probe.finish()?;
    assert_eq!(status.code(), Some(1));
    assert_eq!(stdout, "");
    Ok(())
}

/// Checks that a second signal ends the run at once, though it has not
/// reached a check of the first.
#[test]
fn a_second_signal_ends_the_run_at_once() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut probe = Probe::start(&sandbox)?;
    signal::send(&probe.child, "INT")?;
    probe.assert_running()?;
    signal::send(&probe.child, "INT")?;
    let deadline = Instant::now() + 10 * PATIENCE;
    let status = loop {
        if let Some(status) = probe.child.try_wait()? {
            break status;
        }
        anyhow::ensure!(Instant::now() < deadline, "the run did not end");
        thread::sleep(PATIENCE / 10);
    };
    assert_eq!(status.signal(), Some(SIGINT));
    Ok(())
}

/// Checks that SIGINT or SIGTERM the run inherited as ignored stays
/// ignored, as v1 leaves it: the run answers its next request and ends as it
/// would have.
#[test]
fn a_signal_inherited_as_ignored_is_ignored() -> TestResult {
    for name in ["INT", "TERM"] {
        let sandbox = Sandbox::new()?;
        let mut probe = Probe::spawn(ignoring(&sandbox, name))?;
        signal::send(&probe.child, name)?;
        probe.assert_running()?;
        probe.stdin.write_all(REQUEST.as_bytes())?;
        let mut line = String::new();
        probe.stdout.read_line(&mut line)?;
        assert_eq!(line, ANSWER, "{name}");
        let (status, stdout, stderr) = probe.finish()?;
        assert_eq!(status.code(), Some(0), "{name}: {stderr}");
        assert_eq!((stdout.as_str(), stderr.as_str()), ("", ""), "{name}");
    }
    Ok(())
}

/// Builds the command that runs the probe from a shell that ignores the
/// signal `name`, as a shell starts a background job with SIGINT ignored.
#[expect(
    clippy::disallowed_methods,
    reason = "the shell execs the probe, so its wait is the probe's"
)]
fn ignoring(sandbox: &Sandbox, name: &str) -> Command {
    let probe = sandbox.command(&["_probe"]);
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(format!("trap '' {name}; exec \"$0\" _probe"))
        .arg(probe.get_program())
        .current_dir(sandbox.work())
        .env_clear();
    for (variable, value) in probe.get_envs() {
        if let Some(value) = value {
            command.env(variable, value);
        }
    }
    command
}

/// A probe that has answered one request and waits for the next, so it
/// watches for signals.
struct Probe {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Probe {
    /// Starts the probe and has it answer one request.
    fn start(sandbox: &Sandbox) -> TestResult<Self> {
        Self::spawn(sandbox.command(&["_probe"]))
    }

    /// Starts the probe `command` runs and has it answer one request.
    fn spawn(mut command: Command) -> TestResult<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
        let mut stdout = BufReader::new(stdout);
        stdin.write_all(REQUEST.as_bytes())?;
        let mut line = String::new();
        stdout.read_line(&mut line)?;
        anyhow::ensure!(line == ANSWER, "the probe answered {line:?}");
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    /// Checks that the probe still runs once a signal has had time to arrive.
    fn assert_running(&mut self) -> TestResult {
        thread::sleep(PATIENCE);
        anyhow::ensure!(self.child.try_wait()?.is_none(), "the run ended");
        Ok(())
    }

    /// Closes stdin and waits for the probe to end; returns its status and
    /// what it printed after its first answer.
    fn finish(mut self) -> TestResult<(ExitStatus, String, String)> {
        drop(self.stdin);
        let mut stdout = Vec::new();
        self.stdout.read_to_end(&mut stdout)?;
        let mut stderr = Vec::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            pipe.read_to_end(&mut stderr)?;
        }
        let status = self.child.wait()?;
        Ok((
            status,
            String::from_utf8(stdout)?,
            String::from_utf8(stderr)?,
        ))
    }
}
