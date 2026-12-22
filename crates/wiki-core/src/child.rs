//! A child process, run to its end while the run can still stop it.
//!
//! `run` is the one function of the engine that starts a process: git
//! goes through it, and so does every program the engine runs. It finds the
//! program on the `PATH` as Python's `subprocess` does, feeds the child's
//! stdin and reads its stdout and stderr on threads of their own, and the
//! run's thread waits on the child by checking the run's interrupt, so an
//! interrupt stops the child rather than wait for it to end.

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

/// The search path Python's `subprocess` reads where the child's
/// environment has no `PATH` (`os.defpath`).
const DEFAULT_PATH: &[u8] = b"/bin:/usr/bin";

/// The longest the run waits on a child between two checks of its
/// interrupt.
const POLL: Duration = Duration::from_millis(20);

/// The first pause while a child or its pipe worker finishes.
const FIRST_PAUSE: Duration = Duration::from_micros(50);

/// How long a child the run stops has to end by itself before it is killed,
/// as Python's `subprocess` waits after a `KeyboardInterrupt`.
const GRACE: Duration = Duration::from_millis(250);

/// The count of children [`run`] holds a pid of at once for [`live`]: more
/// than a run ever runs together.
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
    /// The start of the child failed before its search ran, at the fork or
    /// at a pipe; or a pipe to or from the child, or the wait for it,
    /// failed.
    #[error("{}", codec::os_error_text(.0))]
    Io(io::Error),
    /// The run was asked to stop while the child ran. The child is stopped
    /// and reaped.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// Runs `program` with `args` in an environment of `env` alone, writes
/// `input` to its stdin, and returns how it ended and what it wrote.
///
/// The program, a bare name, is found as Python's `subprocess` finds it:
/// the child tries it in each entry of the `PATH` of `env`, or of
/// `/bin:/usr/bin` where `env` has none, and runs the first that starts. A
/// file that is no program fails to start, where libc's search would run it
/// through `sh`. Where none starts, the failure is the first that is neither
/// a missing file nor a part of the path that is no folder, or else the last
/// entry's.
///
/// Without `input` its stdin is closed. A child that ends before it reads
/// all of `input` is no failure of the run: what it did is read from its
/// status, as Python's `communicate` reads it.
///
/// # Errors
///
/// Returns [`RunChildError::Spawn`] where the program cannot be started,
/// [`RunChildError::Io`] where the fork, a pipe or the wait fails, and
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
    let exec = Exec::new(program, args, env).map_err(|error| RunChildError::Spawn {
        program: program.to_owned(),
        error,
    })?;
    // NOTE: The child runs the search itself and never returns from it, so
    // the program std is given is never run, and the arguments and the
    // environment are the search's alone.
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
    let mut child = Held::new(child);
    // NOTE: each reader holds a sender and sends nothing, so the channel
    // closes once both pipes are read to their end, and a wait on it wakes
    // then or at the next check of the interrupt, whichever comes first.
    let (sender, closed) = mpsc::channel::<Infallible>();
    // If a pipe worker cannot start, reap the child before returning.
    // Otherwise the child could wait forever for a reader or a writer.
    let stdin = child.process.stdin.take();
    let stdout = child.process.stdout.take();
    let stderr = child.process.stderr.take();
    let mut worker_error = |error| {
        let _ = abandon(&mut child);
        RunChildError::Io(error)
    };
    let writer = stdin
        .zip(input)
        .map(|(pipe, input)| thread::Builder::new().spawn(move || write_input(pipe, &input)))
        .transpose()
        .map_err(&mut worker_error)?;
    let stdout = stdout
        .map(|pipe| read_output(pipe, sender.clone()))
        .transpose()
        .map_err(&mut worker_error)?;
    let stderr = stderr
        .map(|pipe| read_output(pipe, sender.clone()))
        .transpose()
        .map_err(&mut worker_error)?;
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
        join(writer).map_err(RunChildError::Io)?;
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

/// A child and its slot in [`LIVE`]. A child finds no slot only where more run
/// at once than [`LIVE_SLOTS`], and is then not killed by a second signal.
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

/// Makes the child of `command` run Python's search of `exec`'s
/// candidates, in place of std's run of its program.
///
/// std hands back the failure the search returns as the error of the spawn,
/// beside its own failures to start the child.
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
) -> io::Result<JoinHandle<io::Result<Vec<u8>>>> {
    thread::Builder::new().spawn(move || {
        let mut output = Vec::new();
        let read = pipe.read_to_end(&mut output);
        drop(closed);
        read.map(|_| output)
    })
}

/// Double the pause until it reaches the interrupt polling interval.
fn backoff(pause: &mut Duration) {
    thread::sleep(*pause);
    *pause = (*pause * 2).min(POLL);
}

/// Waits for a child that has closed its pipes, and returns how it ended.
///
/// Such a child is ending, so the wait checks for it at once and then at
/// pauses that grow, checking the run's interrupt between them.
fn wait(child: &mut Held, context: Context<'_>) -> Result<ExitStatus, RunChildError> {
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
        backoff(&mut pause);
    }
}

/// Stops `child` and reaps it, and returns the error the run then fails
/// with: `interrupted`, or the error of the kill or of the wait.
///
/// The child has [`GRACE`] to end by itself, as a child that the same
/// Ctrl-C reached does, cleaning up after itself; a child that has not
/// ended by then is killed, with no chance to clean up.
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

/// Kills `child`, whose answer the caller has given up, and reaps it, and
/// returns the error the run then reads, as an interrupt's.
///
/// No signal reached the child, so it has no grace: it would not end by
/// itself.
fn abandon(child: &mut Held) -> RunChildError {
    match child.kill() {
        Ok(()) => RunChildError::Interrupted(Interrupted),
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

/// What the child of a run execs, built before the fork, since the child of
/// a process that runs threads may not allocate.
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
    /// Builds what the child of a run of `program` with `args` in an
    /// environment of `env` alone execs.
    ///
    /// An entry of the `PATH` joins the program as Python's `os.path.join`
    /// does, so an empty entry tries the bare name in the working folder.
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

    /// Execs each candidate in turn, and returns the failure Python's
    /// search keeps where none starts: the first that is neither a missing
    /// file nor a part of the path that is no folder, or else the last.
    ///
    /// The failure's number is negated, which marks it as the search's
    /// beside std's own failures to start the child, as [`spawn_failure`]
    /// reads it.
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

/// Returns the failure of a run whose spawn failed with `error`.
///
/// Only the search's failure, which [`Exec::search`] marks by a negated
/// number, names the program, as Python names it only where the exec
/// fails: a fork or a pipe that fails names no file.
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
    use std::env;
    use std::error::Error as _;
    use std::ffi::OsStr;
    use std::fs;
    use std::io;
    use std::os::unix::ffi::OsStrExt as _;
    use std::process::Command;

    use test_case::test_case;

    use super::Exec;
    use super::Held;
    use super::RunChildError;
    use super::spawn_failure;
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

    /// Checks that searching with raw argument and environment bytes keeps
    /// the permission error even when the last directory is missing.
    #[test]
    fn a_failed_exec_names_the_denied_program() -> anyhow::Result<()> {
        let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = temp.path();
        // Only a directory and a missing path are tried, so execve cannot
        // replace this process. A forked search never returns to the caller.
        fs::create_dir(root.join("tool"))?;
        let path = env::join_paths([root, &root.join("missing")])?;
        let bytes = OsStr::from_bytes(b"caf\xe9");
        let vars = [("PATH".into(), path), ("LABEL".into(), bytes.to_owned())];
        let exec = Exec::new("tool", &[bytes], &vars)?;
        let error = spawn_failure("tool", exec.search());
        assert_eq!(error.to_string(), "[Errno 13] Permission denied: 'tool'");
        Ok(())
    }

    /// Checks that only an error from the executable search names the
    /// program, and that neither startup failure repeats its cause.
    #[test_case(-libc::EMFILE, "[Errno 24] Too many open files: 'git'"; "search")]
    #[test_case(libc::EMFILE, "[Errno 24] Too many open files"; "pipe creation")]
    fn startup_errors_distinguish_the_program_from_the_pipe(errno: i32, message: &str) {
        let error = spawn_failure("git", io::Error::from_raw_os_error(errno));
        assert_eq!(error.to_string(), message);
        assert!(error.source().is_none());
    }
}
