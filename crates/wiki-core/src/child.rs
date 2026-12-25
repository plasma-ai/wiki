//! Interruptible child processes for every external command.
//!
//! Each pipe has a worker so a full pipe cannot prevent progress on another.
//! The caller handles cancellation while the workers and the child finish.

use std::convert::Infallible;
use std::ffi::CString;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::ffi::c_char;
use std::io;
use std::io::Read;
use std::io::Write as _;
use std::iter;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::CommandExt as _;
use std::panic;
use std::path::Path;
use std::process::Child;
use std::process::ChildStdin;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::ptr;
use std::sync::atomic::AtomicI32;
use std::sync::atomic::AtomicPtr;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::Sender;
use std::thread;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;

use rustix::io::retry_on_intr;
use rustix::process;
use rustix::process::Pid;
use rustix::process::Signal;
use rustix::process::WaitId;
use rustix::process::WaitIdOptions;
use wiki_pytext::codec;
use wiki_pytext::codec::OSError;

use crate::context::Context;
use crate::context::Interrupted;

/// Python's `os.defpath` when the child's environment has no `PATH`.
const DEFAULT_PATH: &[u8] = b"/bin:/usr/bin";

/// Maximum time between interrupt checks while waiting for a child.
const POLL: Duration = Duration::from_millis(20);

/// A child closing its pipes usually exits soon. Start with a short wait
/// and back off to [`POLL`] if the child or its writer takes longer.
const FIRST_PAUSE: Duration = Duration::from_micros(50);

/// Python's `subprocess` grace period after a `KeyboardInterrupt`.
const GRACE: Duration = Duration::from_millis(250);

/// Capacity of the signal handler's fixed registry. Children beyond this
/// limit still poll for cancellation but miss the second signal's kill.
const LIVE_SLOTS: usize = 16;

/// A free slot holds zero. The signal handler negates a pid while killing it,
/// so the run cannot reap the child and free its pid during the kill.
static LIVE: [AtomicI32; LIVE_SLOTS] = [const { AtomicI32::new(0) }; LIVE_SLOTS];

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
/// The message contains the full Python `OSError` text. Exposing the
/// `io::Error` as a source would repeat it in the rendered error chain.
#[derive(Debug, thiserror::Error)]
pub enum RunChildError {
    /// The program could not be started.
    #[error("{}", spawn_text(.program, .error))]
    Spawn {
        /// The program, as the caller named it.
        program: String,
        /// The operating system's error.
        error: io::Error,
    },
    /// The fork, a pipe, a worker thread or the wait failed.
    #[error("{}", codec::os_error_text(.0))]
    Io(io::Error),
    /// The run stopped before spawning or after reaping the child.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// Runs `program` with `args` and only the supplied environment.
///
/// The child searches `PATH` like Python's `subprocess`. It never falls
/// back to running a file without an interpreter through `sh`.
///
/// Without `input`, stdin reads EOF. A child that closes stdin early
/// still supplies its own exit status.
///
/// # Errors
///
/// Returns [`RunChildError::Spawn`] if execution fails, [`RunChildError::Io`]
/// for a fork, pipe, worker or wait failure, and [`RunChildError::Interrupted`]
/// when the caller stops the run.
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
    let exec = Exec::new(program, args, env).map_err(|error| RunChildError::Spawn {
        program: program.to_owned(),
        error,
    })?;
    // NOTE: The pre-exec hook always replaces the child or fails. It uses
    // the arguments and environment in `exec` before std can apply its own.
    let mut command = Command::new(program);
    command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    search_in_child(&mut command, exec);
    context.check_interrupt()?;
    if context.abandoned() {
        return Err(Interrupted.into());
    }
    let child = command
        .spawn()
        .map_err(|error| spawn_failure(program, error))?;
    communicate(&mut Held::new(child), input, context)
}

fn communicate(
    child: &mut Held,
    input: Option<Vec<u8>>,
    context: Context<'_>,
) -> Result<Finished, RunChildError> {
    // Neither reader sends a message. Dropping both senders wakes the
    // caller immediately when stdout and stderr are drained.
    let (sender, closed) = mpsc::channel::<Infallible>();
    let stdin = child.process.stdin.take();
    let stdout = child.process.stdout.take().expect("stdout is piped");
    let stderr = child.process.stderr.take().expect("stderr is piped");
    // A child missing a worker could wait forever for a reader or writer.
    let mut worker_error = |error| {
        let _ = abandon(child);
        RunChildError::Io(error)
    };
    let writer = stdin
        .zip(input)
        .map(|(pipe, input)| thread::Builder::new().spawn(move || write_input(pipe, &input)))
        .transpose()
        .map_err(&mut worker_error)?;
    let stdout = read_output(stdout, sender.clone()).map_err(&mut worker_error)?;
    let stderr = read_output(stderr, sender).map_err(worker_error)?;
    let status = wait(child, &closed, context)?;
    // NOTE: Ctrl-C may have killed the child and broken a pipe before
    // we saw the flag. Report the interrupt ahead of either result.
    context.check_interrupt()?;
    let stdout = join(stdout)?;
    let stderr = join(stderr)?;
    if let Some(writer) = writer {
        // The writer usually finishes as the child exits, but a descendant
        // can hold stdin open without reading it. Keep checking for interrupts.
        let mut pause = FIRST_PAUSE;
        while !writer.is_finished() {
            context.check_interrupt()?;
            if context.abandoned() {
                return Err(Interrupted.into());
            }
            backoff(&mut pause);
        }
        join(writer)?;
    }
    Ok(Finished {
        status,
        stdout,
        stderr,
    })
}

/// Returns a snapshot of registered child pids, which may be reused after
/// the lookup. A handler that kills children must use [`kill_live`].
pub fn live() -> impl Iterator<Item = i32> {
    LIVE.iter()
        .map(|slot| slot.load(Ordering::Acquire))
        .filter(|&pid| pid > 0)
}

/// Kills the registered children on a second signal. Only atomic operations
/// and `kill` run in the handler. A slot already taken is left to its owner.
pub fn kill_live() {
    for slot in &LIVE {
        kill_registered(slot);
    }
}

/// Claims a live pid until the signal has been sent. The reaper cannot
/// release the pid for reuse while this handler owns it.
fn kill_registered(slot: &AtomicI32) {
    let pid = slot.load(Ordering::Acquire);
    if pid > 0
        && slot
            .compare_exchange(pid, -pid, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
    {
        if let Some(child) = Pid::from_raw(pid) {
            let _ = process::kill_process(child, Signal::KILL);
        }
        slot.store(pid, Ordering::Release);
    }
}

/// A child and its slot in [`LIVE`], if one was available at spawn.
struct Held {
    process: Child,
    slot: Option<&'static AtomicI32>,
}

impl Held {
    /// Holds the child's pid in the first free slot.
    fn new(process: Child) -> Self {
        let pid = Pid::from_child(&process).as_raw_pid();
        let slot = LIVE.iter().find(|slot| {
            slot.compare_exchange(0, pid, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        });
        Self { process, slot }
    }

    /// Checks for exit without reaping, so the pid stays reserved until
    /// the handler has given it up.
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let pid = Pid::from_child(&self.process);
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        if retry_on_intr(|| process::waitid(WaitId::Pid(pid), options))?.is_none() {
            return Ok(None);
        }
        self.reap().map(Some)
    }

    /// Kills the child and reaps it.
    fn kill(&mut self) -> io::Result<()> {
        self.process.kill()?;
        self.reap().map(drop)
    }

    /// Releases the slot before the operating system can reuse the pid.
    fn reap(&mut self) -> io::Result<ExitStatus> {
        self.release();
        self.process.wait()
    }

    /// Waits only if the signal handler has claimed this pid.
    fn release(&mut self) {
        if let Some(slot) = self.slot.take() {
            let pid = Pid::from_child(&self.process).as_raw_pid();
            while slot
                .compare_exchange(pid, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                std::hint::spin_loop();
            }
        }
    }
}

impl Drop for Held {
    /// Frees the slot on a failed wait.
    fn drop(&mut self) {
        self.release();
    }
}

/// Installs the path search in the child. Its error propagates through
/// `Command::spawn` alongside std's own startup errors.
#[expect(
    unsafe_code,
    reason = "Python's path search must run in the child after the fork"
)]
fn search_in_child(command: &mut Command, exec: Exec) {
    // SAFETY: the closure runs in the child of a fork, where only calls safe
    // after a fork may run: the search allocates nothing, and `execve` is
    // safe there. std sets the environment only after the closure, so the
    // search passes its own.
    unsafe { command.pre_exec(move || Err(exec.search())) };
}

fn write_input(mut pipe: ChildStdin, input: &[u8]) -> io::Result<()> {
    match pipe.write_all(input) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        written => written,
    }
}

fn read_output<R: Read + Send + 'static>(
    mut pipe: R,
    closed: Sender<Infallible>,
) -> io::Result<JoinHandle<io::Result<Vec<u8>>>> {
    thread::Builder::new().spawn(move || {
        let mut output = Vec::new();
        let read = pipe.read_to_end(&mut output);
        drop(closed);
        read.map(|_| output)
    })
}

/// Propagates the worker's panic or I/O failure to the calling thread.
fn join<T>(handle: JoinHandle<io::Result<T>>) -> Result<T, RunChildError> {
    handle
        .join()
        .unwrap_or_else(|payload| panic::resume_unwind(payload))
        .map_err(RunChildError::Io)
}

fn backoff(pause: &mut Duration) {
    thread::sleep(*pause);
    *pause = (*pause * 2).min(POLL);
}

/// Waits for both output pipes, then for the child itself.
fn wait(
    child: &mut Held,
    closed: &Receiver<Infallible>,
    context: Context<'_>,
) -> Result<ExitStatus, RunChildError> {
    while let Err(RecvTimeoutError::Timeout) = closed.recv_timeout(POLL) {
        check_cancellation(child, context)?;
    }
    let mut pause = FIRST_PAUSE;
    loop {
        if let Some(status) = child.try_wait().map_err(RunChildError::Io)? {
            return Ok(status);
        }
        check_cancellation(child, context)?;
        backoff(&mut pause);
    }
}

fn check_cancellation(child: &mut Held, context: Context<'_>) -> Result<(), RunChildError> {
    if let Err(interrupted) = context.check_interrupt() {
        return Err(stop(child, interrupted));
    }
    if context.abandoned() {
        return Err(abandon(child));
    }
    Ok(())
}

/// Gives a child reached by the same Ctrl-C time to clean up before killing it.
fn stop(child: &mut Held, interrupted: Interrupted) -> RunChildError {
    let deadline = Instant::now() + GRACE;
    let mut pause = FIRST_PAUSE;
    let stopped = loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => {
                backoff(&mut pause);
            }
            Ok(None) => break child.kill(),
            ended => break ended.map(drop),
        }
    };
    match stopped {
        Ok(()) => RunChildError::Interrupted(interrupted),
        Err(error) => RunChildError::Io(error),
    }
}

/// An abandoned request sends no signal to the child. Kill it immediately.
fn abandon(child: &mut Held) -> RunChildError {
    match child.kill() {
        Ok(()) => RunChildError::Interrupted(Interrupted),
        Err(error) => RunChildError::Io(error),
    }
}

/// The path search and its arguments, allocated before the fork because
/// the child of a multithreaded process cannot safely allocate.
struct Exec {
    /// The paths the search tries, in order: the program in each entry of
    /// the `PATH`.
    candidates: Vec<CString>,
    /// The arguments, the program first.
    argv: CStrings,
    /// The environment, each variable as `NAME=value`.
    envp: CStrings,
}

impl Exec {
    /// An empty `PATH` entry tries the bare name in the working folder,
    /// following Python's `os.path.join`.
    fn new<A: AsRef<OsStr>>(
        program: &str,
        args: &[A],
        env: &[(OsString, OsString)],
    ) -> io::Result<Self> {
        let entries = env
            .iter()
            .find(|(name, _)| name == "PATH")
            .map_or(DEFAULT_PATH, |(_, value)| value.as_bytes());
        let candidates = entries
            .split(|&byte| byte == b':')
            .map(|entry| {
                let candidate = Path::new(OsStr::from_bytes(entry)).join(program);
                CString::new(candidate.as_os_str().as_bytes())
            })
            .collect::<Result<_, _>>()?;
        let argv = CStrings::new(
            iter::once(program.as_bytes()).chain(args.iter().map(|arg| arg.as_ref().as_bytes())),
        )?;
        let envp = CStrings::new(
            env.iter()
                .map(|(name, value)| [name.as_bytes(), b"=", value.as_bytes()].concat()),
        )?;
        Ok(Self {
            candidates,
            argv,
            envp,
        })
    }

    /// Tries each candidate, keeping the first error other than `ENOENT`
    /// or `ENOTDIR`, or the last error if all candidates were missing.
    /// Negating the error number lets [`spawn_failure`] distinguish an
    /// execution failure from a fork or pipe failure.
    ///
    /// It allocates nothing, so a child of a fork may run it. A candidate
    /// that starts replaces the process and never returns.
    #[expect(
        unsafe_code,
        reason = "Python's path search requires an `execve` of each candidate"
    )]
    fn search(&self) -> io::Error {
        let mut errno = libc::ENOENT;
        for candidate in &self.candidates {
            // SAFETY: the path and each string of the two arrays are C
            // strings, and each array ends in a null pointer, all owned by
            // `self`, which outlives the call.
            unsafe { libc::execve(candidate.as_ptr(), self.argv.as_ptr(), self.envp.as_ptr()) };
            if matches!(errno, libc::ENOENT | libc::ENOTDIR) {
                errno = io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(libc::EINVAL);
            }
        }
        io::Error::from_raw_os_error(-errno)
    }
}

/// An array of C strings as `execve` reads one: a pointer to each string,
/// then a null pointer.
struct CStrings {
    /// The strings, which only the pointers read.
    _strings: Vec<CString>,
    /// A pointer to each string, then a null pointer. An `AtomicPtr` has the
    /// layout of a raw pointer and, unlike one, is `Send` and `Sync`, as
    /// `pre_exec` asks of what its closure holds.
    pointers: Vec<AtomicPtr<c_char>>,
}

impl CStrings {
    /// Builds the array of `strings`.
    fn new<S: Into<Vec<u8>>>(strings: impl IntoIterator<Item = S>) -> io::Result<Self> {
        let strings = strings
            .into_iter()
            .map(CString::new)
            .collect::<Result<Vec<_>, _>>()?;
        let pointers = strings
            .iter()
            .map(|string| AtomicPtr::new(string.as_ptr().cast_mut()))
            .chain(iter::once(AtomicPtr::new(ptr::null_mut())))
            .collect();
        Ok(Self {
            _strings: strings,
            pointers,
        })
    }

    /// Returns the array, as `execve` takes it.
    fn as_ptr(&self) -> *const *const c_char {
        self.pointers.as_ptr().cast()
    }
}

/// Python names the program only for an execution failure marked by
/// [`Exec::search`].
fn spawn_failure(program: &str, error: io::Error) -> RunChildError {
    match error.raw_os_error() {
        Some(marked) if marked < 0 => RunChildError::Spawn {
            program: program.to_owned(),
            error: io::Error::from_raw_os_error(-marked),
        },
        _ => RunChildError::Io(error),
    }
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

#[cfg(test)]
mod tests {
    use std::io;
    use std::process::Command;

    use super::Held;
    use super::RunChildError;
    use super::stop;
    use crate::context::Interrupted;

    /// Checks that an interrupt gives an exiting child time to finish
    /// with its own status, while the caller still gets the interrupt.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "checking the child's exit status requires its process handle"
    )]
    fn an_interrupted_child_can_exit_on_its_own() -> io::Result<()> {
        let mut child = Held::new(Command::new("/bin/sh").args(["-c", "exit 23"]).spawn()?);
        let error = stop(&mut child, Interrupted);
        assert_eq!(child.process.wait()?.code(), Some(23));
        assert!(matches!(error, RunChildError::Interrupted(_)));
        Ok(())
    }

    /// Checks that a second interrupt kills a registered process and the
    /// waiting thread can still collect its signal status.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "checking the child's signal status requires its process handle"
    )]
    fn a_second_interrupt_allows_the_child_to_be_reaped() -> io::Result<()> {
        use std::os::unix::process::ExitStatusExt as _;

        let mut child = Held::new(Command::new("/bin/sleep").arg("5").spawn()?);
        super::kill_registered(child.slot.expect("the child should be registered"));
        assert_eq!(child.reap()?.signal(), Some(libc::SIGKILL));
        Ok(())
    }
}
