//! A child process, run to its end while the run can still stop it.
//!
//! `run` is the one function of the engine that starts a process: git
//! goes through it, and so does every program the engine runs. It feeds the
//! child's stdin and reads its stdout and stderr on threads of their own, and
//! the run's thread waits on the child by checking the run's interrupt, so
//! an interrupt stops the child rather than wait for it to end.

use std::convert::Infallible;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::io;
use std::io::Read;
use std::io::Write as _;
use std::panic;
use std::process::Child;
use std::process::ChildStdin;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::sync::mpsc;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::Sender;
use std::thread;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;

use wiki_pytext::codec::OSError;

use crate::context::Context;
use crate::context::Interrupted;
use crate::path_error::os_error_text;

/// The longest the run waits on a child between two checks of its
/// interrupt.
const POLL: Duration = Duration::from_millis(20);

/// The first pause of the wait for a child that has closed its pipes but is
/// not reaped yet; each pause doubles, up to [`POLL`].
const FIRST_PAUSE: Duration = Duration::from_micros(50);

/// How long a child the run stops has to end by itself before it is killed,
/// as Python's `subprocess` waits after a `KeyboardInterrupt`.
const GRACE: Duration = Duration::from_millis(250);

/// A child that ran to its end.
#[derive(Debug)]
pub struct Finished {
    /// How it ended.
    pub status: ExitStatus,
    /// What it wrote on stdout.
    pub stdout: Vec<u8>,
    /// What it wrote on stderr.
    pub stderr: Vec<u8>,
}

/// The failure of a child process the engine runs.
///
/// Each message is the text of the `OSError` Python's `subprocess` raises
/// for the same failure, and the whole of what the error says: the
/// `io::Error` it is built from is no `source`, so a renderer that prints
/// each cause prints Python's line alone.
#[derive(Debug, thiserror::Error)]
pub enum RunChildError {
    /// The program could not be started: it is missing, say, or no one may
    /// run it.
    #[error("{}", spawn_text(.program, .error))]
    Spawn {
        /// The program, as the caller named it.
        program: String,
        /// The operating system's error.
        error: io::Error,
    },
    /// A pipe to or from the child, or the wait for it, failed.
    #[error("{}", os_error_text(.0))]
    Io(io::Error),
    /// The run was asked to stop while the child ran. The child is stopped
    /// and reaped.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// Runs `program` with `args` in an environment of `env` alone, writes
/// `input` to its stdin, and returns how it ended and what it wrote.
///
/// The program is found on the `PATH` of `env`. Without `input` its stdin is
/// closed. A child that ends before it reads all of `input` is no failure of
/// the run: what it did is read from its status, as Python's `communicate`
/// reads it.
///
/// # Errors
///
/// Returns [`RunChildError::Spawn`] where the program cannot be started,
/// [`RunChildError::Io`] where a pipe or the wait fails, and
/// [`RunChildError::Interrupted`] where `context` asks the run to stop
/// while the child runs, whatever the status the child ends with.
#[expect(
    clippy::disallowed_methods,
    reason = "this is the one place that starts a process"
)]
pub(crate) fn run<A: AsRef<OsStr>>(
    program: &str,
    args: &[A],
    env: &[(OsString, OsString)],
    input: Option<Vec<u8>>,
    context: Context<'_>,
) -> Result<Finished, RunChildError> {
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| RunChildError::Spawn {
            program: program.to_owned(),
            error,
        })?;
    // NOTE: each reader holds a sender and sends nothing, so the channel
    // closes once both pipes are read to their end, and a wait on it wakes
    // then or at the next check of the interrupt, whichever comes first.
    let (sender, closed) = mpsc::channel::<Infallible>();
    let writer = child
        .stdin
        .take()
        .zip(input)
        .map(|(pipe, input)| thread::spawn(move || write_input(pipe, &input)));
    let stdout = child
        .stdout
        .take()
        .map(|pipe| read_output(pipe, sender.clone()));
    let stderr = child
        .stderr
        .take()
        .map(|pipe| read_output(pipe, sender.clone()));
    drop(sender);
    loop {
        match closed.recv_timeout(POLL) {
            Ok(never) => match never {},
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                if let Err(interrupted) = context.check_interrupt() {
                    return Err(stop(&mut child, interrupted));
                }
                if context.abandoned() {
                    return Err(abandon(&mut child));
                }
            }
        }
    }
    let status = wait(&mut child, context)?;
    // NOTE: A Ctrl-C reaches the child too, and a child it killed has ended
    // by the time the run reads the flag, so its status is the interrupt's
    // and no answer; a pipe it broke is the interrupt's too.
    context.check_interrupt()?;
    let stdout = joined(stdout).map_err(RunChildError::Io)?;
    let stderr = joined(stderr).map_err(RunChildError::Io)?;
    if let Some(writer) = writer {
        join(writer).map_err(RunChildError::Io)?;
    }
    Ok(Finished {
        status,
        stdout,
        stderr,
    })
}

/// Writes `input` to the child's stdin and closes it.
///
/// A child that has closed its end has stopped reading, which is no failure.
fn write_input(mut pipe: ChildStdin, input: &[u8]) -> io::Result<()> {
    match pipe.write_all(input) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        written => written,
    }
}

/// Reads `pipe` to its end on a thread of its own, which drops `closed` when
/// it is done.
fn read_output<R: Read + Send + 'static>(
    mut pipe: R,
    closed: Sender<Infallible>,
) -> JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut output = Vec::new();
        let read = pipe.read_to_end(&mut output);
        drop(closed);
        read.map(|_| output)
    })
}

/// Waits for a child that has closed its pipes, and returns how it ended.
///
/// Such a child is ending, so the wait checks for it at once and then at
/// pauses that grow, checking the run's interrupt between them.
fn wait(child: &mut Child, context: Context<'_>) -> Result<ExitStatus, RunChildError> {
    let mut pause = FIRST_PAUSE;
    loop {
        if let Some(status) = child.try_wait().map_err(RunChildError::Io)? {
            return Ok(status);
        }
        if let Err(interrupted) = context.check_interrupt() {
            return Err(stop(child, interrupted));
        }
        if context.abandoned() {
            return Err(abandon(child));
        }
        thread::sleep(pause);
        pause = (pause * 2).min(POLL);
    }
}

/// Stops `child` and reaps it, and returns the error the run then fails
/// with: `interrupted`, or the error of the kill or of the wait.
///
/// The child has [`GRACE`] to end by itself, as a child that the same
/// Ctrl-C reached does, cleaning up after itself; a child that has not
/// ended by then is killed, with no chance to clean up.
fn stop(child: &mut Child, interrupted: Interrupted) -> RunChildError {
    let deadline = Instant::now() + GRACE;
    let mut pause = FIRST_PAUSE;
    let stopped = loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(pause);
                pause = (pause * 2).min(POLL);
            }
            Ok(None) => break child.kill().and_then(|()| child.wait()).map(drop),
            ended => break ended.map(drop),
        }
    };
    match stopped {
        Ok(()) => RunChildError::Interrupted(interrupted),
        Err(error) => RunChildError::Io(error),
    }
}

/// Kills `child`, whose answer the caller no longer wants, and reaps it, and
/// returns the error the run then reads, as an interrupt's.
///
/// No signal reached the child, so it has no grace: it would not end by
/// itself.
fn abandon(child: &mut Child) -> RunChildError {
    match child.kill().and_then(|()| child.wait()) {
        Ok(_) => RunChildError::Interrupted(Interrupted),
        Err(error) => RunChildError::Io(error),
    }
}

/// Returns what the thread of a pipe read, or nothing where the child had no
/// such pipe.
fn joined(reader: Option<JoinHandle<io::Result<Vec<u8>>>>) -> io::Result<Vec<u8>> {
    reader.map_or_else(|| Ok(Vec::new()), join)
}

/// Returns what the thread `handle` returned, and goes on with its panic
/// where it panicked.
fn join<T>(handle: JoinHandle<T>) -> T {
    handle
        .join()
        .unwrap_or_else(|payload| panic::resume_unwind(payload))
}

/// Returns the text Python gives the `OSError` of a program that cannot be
/// started: `[Errno 2] No such file or directory: 'git'`.
fn spawn_text(program: &str, error: &io::Error) -> String {
    error.raw_os_error().map_or_else(
        || error.to_string(),
        |errno| {
            OSError {
                errno,
                filename: program.to_owned(),
            }
            .to_string()
        },
    )
}
