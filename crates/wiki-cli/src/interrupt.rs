//! SIGINT, SIGTERM, SIGHUP and SIGQUIT as a flag, so an interrupted command
//! unwinds.

use std::ffi::c_int;
use std::io;
use std::mem::MaybeUninit;
use std::process::ExitCode;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use signal_hook::consts::SIGCHLD;
use signal_hook::consts::SIGHUP;
use signal_hook::consts::SIGINT;
use signal_hook::consts::SIGQUIT;
use signal_hook::consts::SIGTERM;
use signal_hook::flag;
use signal_hook::low_level;
use wiki_core::Context;
use wiki_core::child;

/// The record of a signal that asked the process to stop.
#[derive(Debug)]
pub(crate) struct Interrupt {
    /// Set once a signal has arrived, which lets a second one end the process.
    received: Arc<AtomicBool>,
    /// The number of the signal that arrived, or zero.
    signal: Arc<AtomicUsize>,
}

impl Interrupt {
    /// Creates a record that no signal sets until [`Self::watch`] is called.
    pub(crate) fn new() -> Self {
        Self {
            received: Arc::new(AtomicBool::new(false)),
            signal: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// The first signal requests cleanup. The second kills live children
    /// and terminates immediately. Register only once or a single signal
    /// could trigger both actions.
    ///
    /// Respect ignored signals inherited from the shell, such as SIGINT
    /// for background jobs and SIGHUP under `nohup`.
    pub(crate) fn watch(&self) -> io::Result<()> {
        // Ignoring SIGCHLD lets the kernel reap a child and reuse its pid
        // while the run still holds it. Catch it so the run can wait for
        // the child's status and release the pid before reaping it.
        if ignored(SIGCHLD)? {
            flag::register(SIGCHLD, Arc::new(AtomicBool::new(false)))?;
        }
        for signal in [SIGINT, SIGTERM, SIGHUP, SIGQUIT] {
            if ignored(signal)? {
                continue;
            }
            // Handlers run in registration order. On a second signal kill
            // children before terminating. On the first, publish the number
            // before the flag so a reader that sees the flag can report it.
            kill_children_again(signal, Arc::clone(&self.received))?;
            flag::register_conditional_default(signal, Arc::clone(&self.received))?;
            flag::register_usize(
                signal,
                Arc::clone(&self.signal),
                usize::try_from(signal).map_err(io::Error::other)?,
            )?;
            flag::register(signal, Arc::clone(&self.received))?;
        }
        Ok(())
    }

    /// Returns the flag a signal sets, for the writer of the run's output.
    pub(crate) fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.received)
    }

    /// Returns the context that carries this record's check into the engine.
    pub(crate) fn context(&self) -> Context<'_> {
        Context::new(&self.received)
    }

    /// Returns the signal that arrived, if one has.
    pub(crate) fn signal(&self) -> Option<c_int> {
        match self.signal.load(Ordering::Relaxed) {
            0 => None,
            signal => c_int::try_from(signal).ok(),
        }
    }
}

/// Kill live children before restoring the default action on a second signal.
#[expect(
    unsafe_code,
    reason = "no safe interface registers a signal handler that kills the children"
)]
fn kill_children_again(signal: c_int, received: Arc<AtomicBool>) -> io::Result<()> {
    let action = move || {
        if received.load(Ordering::Acquire) {
            child::kill_live();
        }
    };
    // A flag alone cannot stop the children before the next handler exits.
    // SAFETY: the action uses atomics and calls `kill`, each safe in a
    // signal handler, and allocates nothing.
    unsafe { low_level::register(signal, action) }?;
    Ok(())
}

/// Returns whether the action the process holds for `signal` is to ignore it.
#[expect(
    unsafe_code,
    reason = "no safe interface reads the current action of a signal"
)]
fn ignored(signal: c_int) -> io::Result<bool> {
    let mut action = MaybeUninit::<libc::sigaction>::zeroed();
    // SAFETY: a null new action makes `sigaction` only write the current one
    // into `action`, which is valid for that write.
    let status = unsafe { libc::sigaction(signal, ptr::null(), action.as_mut_ptr()) };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so it wrote the whole action.
    let action = unsafe { action.assume_init() };
    Ok(action.sa_sigaction == libc::SIG_IGN)
}

/// Ends the process by `signal`, as if no handler had been installed: the
/// default action is restored and the signal raised again, so the parent
/// sees the signal that stopped the run, as a shell that stops a loop on it
/// and reports 130 for Ctrl-C needs.
pub(crate) fn terminate(signal: c_int) -> ExitCode {
    // The default action of each signal watched ends the process, so this
    // returns only when that action could not be taken.
    let _ = low_level::emulate_default_handler(signal);
    ExitCode::from(2)
}
