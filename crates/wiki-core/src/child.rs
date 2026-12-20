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

/// The first pause of the wait for a child that has closed its pipes but is
/// not reaped yet; each pause doubles, up to [`POLL`].
const FIRST_PAUSE: Duration = Duration::from_micros(50);

/// How long a child the run stops has to end by itself before it is killed,
/// as Python's `subprocess` waits after a `KeyboardInterrupt`.
const GRACE: Duration = Duration::from_millis(250);

/// The count of children [`run`] holds a pid of at once for [`live`]: more
/// than a run ever runs together.
const LIVE_SLOTS: usize = 16;

/// The pid of each child [`run`] has started and not reaped yet, zero in a
/// free slot.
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
    let mut child = command
        .spawn()
        .map_err(|error| spawn_failure(program, error))?;
    // The slot is freed as the run returns, once the child is reaped.
    let _held = Held::new(child.id());
    // NOTE: each reader holds a sender and sends nothing, so the channel
    // closes once both pipes are read to their end, and a wait on it wakes
    // then or at the next check of the interrupt, whichever comes first.
    let (sender, closed) = mpsc::channel::<Infallible>();
    // If a pipe worker cannot start, reap the child before returning.
    // Otherwise the child could wait forever for a reader or a writer.
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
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
        join(writer).map_err(RunChildError::Io)?;
    }
    Ok(Finished {
        status,
        stdout,
        stderr,
    })
}

/// Returns the pid of each child the engine has started and not reaped
/// yet, for a handler of a second signal to kill before the process ends,
/// as Python's `subprocess` kills its child on the way out. It loads atomics
/// alone and allocates nothing, so a signal handler may call it.
pub fn live() -> impl Iterator<Item = i32> {
    LIVE.iter()
        .map(|slot| slot.load(Ordering::Acquire))
        .filter(|&pid| pid > 0)
}

/// A slot of [`LIVE`] that holds a child's pid until it is dropped, once the
/// child is reaped or given up. A child finds no slot only where more run
/// at once than [`LIVE_SLOTS`], and is then not killed by a second signal.
struct Held(Option<&'static AtomicI32>);

impl Held {
    /// Holds the pid `pid` in the first free slot.
    fn new(pid: u32) -> Self {
        Self(i32::try_from(pid).ok().and_then(|pid| {
            LIVE.iter().find(|slot| {
                slot.compare_exchange(0, pid, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok()
            })
        }))
    }
}

impl Drop for Held {
    /// Frees the slot.
    fn drop(&mut self) {
        if let Some(slot) = self.0 {
            slot.store(0, Ordering::Release);
        }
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

/// Kills `child`, whose answer the caller has given up, and reaps it, and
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
    use std::ffi::CStr;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::AtomicBool;

    use test_case::test_case;

    use super::*;

    /// Checks that the search tries the program in each entry of the
    /// `PATH` as Python's `subprocess` does: in `os.defpath` where the
    /// environment has no `PATH`, and as the bare name, in the working
    /// folder, for an empty entry.
    #[test_case(None, &[c"/bin/git", c"/usr/bin/git"]; "no path")]
    #[test_case(Some(""), &[c"git"]; "an empty path")]
    #[test_case(Some(":/a::/b/:"), &[c"git", c"/a/git", c"git", c"/b/git", c"git"]; "empty entries")]
    fn the_search_tries_each_entry_as_python_joins_it(
        path: Option<&str>,
        expected: &[&CStr],
    ) -> anyhow::Result<()> {
        let env = path
            .map(|path| (OsString::from("PATH"), OsString::from(path)))
            .into_iter()
            .chain([(OsString::from("NAME"), OsString::from("value"))])
            .collect::<Vec<_>>();

        let exec = Exec::new("git", &["--version"], &env)?;
        let candidates: Vec<&CStr> = exec.candidates.iter().map(CString::as_c_str).collect();
        assert_eq!(candidates, expected);
        Ok(())
    }

    /// Checks that a search none of whose candidates starts keeps Python's
    /// failure: the first that is neither a missing file nor a part of the
    /// path that is no folder, or else the last, its number negated as the
    /// search's mark. A run searches in a forked child, whose lines no
    /// coverage counts, so the test searches in its own process.
    #[test_case(&["nowhere", "file", "noshebang", "nowhere"], libc::ENOEXEC; "the first other failure")]
    #[test_case(&["noshebang", "noexec"], libc::ENOEXEC; "the first of two")]
    #[test_case(&["nowhere", "file"], libc::ENOTDIR; "the last of the missing")]
    #[test_case(&["file", "nowhere"], libc::ENOENT; "a missing file last")]
    fn a_search_that_starts_nothing_keeps_pythons_failure(
        entries: &[&str],
        expected: i32,
    ) -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::File::create(temp.path().join("file"))?;
        for (folder, mode) in [("noshebang", 0o755), ("noexec", 0o644)] {
            fs::create_dir(temp.path().join(folder))?;
            let program = temp.path().join(folder).join("git");
            #[expect(
                clippy::disallowed_methods,
                reason = "the test writes the files of the tree it builds, which nothing reads yet"
            )]
            fs::write(&program, "exit 0\n")?;
            fs::set_permissions(&program, fs::Permissions::from_mode(mode))?;
        }
        let path = entries
            .iter()
            .map(|entry| temp.path().join(entry).into_os_string())
            .collect::<Vec<_>>()
            .join(OsStr::new(":"));
        let exec = Exec::new("git", &["--version"], &[(OsString::from("PATH"), path)])?;

        assert_eq!(exec.search().raw_os_error(), Some(-expected));
        Ok(())
    }

    /// Checks that only the search's failure, marked by a negated number,
    /// names the program, as Python names it only where the exec fails: a
    /// fork or a pipe that fails at the start, which no test can cause in a
    /// real spawn, names no file.
    #[test_case(-libc::EMFILE, "[Errno 24] Too many open files: 'git'"; "the search's failure")]
    #[test_case(libc::EMFILE, "[Errno 24] Too many open files"; "a failure of the start")]
    fn only_the_searchs_failure_names_the_program(errno: i32, expected: &str) {
        let failed = spawn_failure("git", io::Error::from_raw_os_error(errno));

        assert_eq!(failed.to_string(), expected);
    }

    /// Checks that a NUL byte in a path of the search, an argument or a
    /// variable fails the start, since no C string can hold it, rather than
    /// cut the string short.
    #[test_case("a\0b", "--version", "value"; "a path")]
    #[test_case("/bin", "--ver\0sion", "value"; "an argument")]
    #[test_case("/bin", "--version", "val\0ue"; "a variable")]
    fn a_nul_byte_fails_the_start(path: &str, arg: &str, value: &str) {
        let env = [
            (OsString::from("PATH"), OsString::from(path)),
            (OsString::from("NAME"), OsString::from(value)),
        ];
        let interrupted = AtomicBool::new(false);

        let failed = run("git", &[arg], &env, None, Context::new(&interrupted)).err();
        assert!(matches!(
            failed,
            Some(RunChildError::Spawn { error, .. }) if error.kind() == io::ErrorKind::InvalidInput
        ));
    }

    /// Checks that a run lists its child for a second signal's kill while
    /// the child runs, and drops it from the list once the run has stopped
    /// and reaped it. The kill runs in a process the signal then ends, whose lines no
    /// coverage counts, so the test reads the list in its own process.
    #[test]
    fn a_run_lists_its_child_until_it_reaps_it() -> anyhow::Result<()> {
        let env = [(OsString::from("PATH"), OsString::from("/bin:/usr/bin"))];
        let interrupted = AtomicBool::new(false);

        let (listed, stopped) = thread::scope(|scope| {
            let running =
                scope.spawn(|| run("sleep", &["60"], &env, None, Context::new(&interrupted)));
            let begun = Instant::now();
            let mut listed = live().next();
            while listed.is_none() && begun.elapsed() < Duration::from_secs(10) {
                thread::sleep(POLL);
                listed = live().next();
            }
            // The interrupt stops the child whether or not it was listed, so
            // the scope never waits out its sleep.
            interrupted.store(true, Ordering::Release);
            (listed, running.join())
        });
        let pid = listed.ok_or_else(|| anyhow::anyhow!("the run should list its child"))?;
        assert!(matches!(stopped, Ok(Err(RunChildError::Interrupted(_)))));
        assert!(!live().any(|live| live == pid));
        Ok(())
    }

    /// Checks that a child past the slots goes unlisted, and that the end of
    /// its hold frees no slot of another.
    #[test]
    fn a_child_past_the_slots_goes_unlisted() {
        let pids: Vec<u32> = (4_000_000..).take(LIVE_SLOTS + 1).collect();
        let listed = || {
            live()
                .filter_map(|pid| u32::try_from(pid).ok())
                .collect::<Vec<_>>()
        };

        let held: Vec<Held> = pids[..LIVE_SLOTS]
            .iter()
            .map(|&pid| Held::new(pid))
            .collect();
        let past = Held::new(pids[LIVE_SLOTS]);
        assert!(!listed().contains(&pids[LIVE_SLOTS]));
        drop(past);
        assert_eq!(listed(), pids[..LIVE_SLOTS]);
        drop(held);
        assert!(listed().is_empty());
    }
}
