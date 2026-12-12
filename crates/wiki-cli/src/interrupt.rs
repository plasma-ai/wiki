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

    /// Makes SIGINT, SIGTERM, SIGHUP and SIGQUIT set this record instead of
    /// ending the process, so a closed terminal or `Ctrl-\` leaves no
    /// temporary file, as Ctrl-C leaves none.
    ///
    /// A second signal kills each live child of the run and ends the process
    /// at once, as v1 kills its child on the way out. A signal the process
    /// inherited as ignored stays ignored, as v1 leaves it: Python installs
    /// its SIGINT handler, and v1 its SIGTERM handler, only over the default
    /// action, a shell starts a background job with SIGINT ignored, and
    /// `nohup` starts its command with SIGHUP ignored. It is called once a
    /// run: registered twice, the actions would end the process on the
    /// first signal.
    pub(crate) fn watch(&self) -> io::Result<()> {
        for signal in [SIGINT, SIGTERM, SIGHUP, SIGQUIT] {
            if ignored(signal)? {
                continue;
            }
            // NOTE: the actions run in the order they are registered. The
            // kill of the children and the conditional action go first: after
            // the flag, they would act on the first signal; the kill goes
            // before the action that ends the process. The number goes before
            // the flag, so a thread that sees the flag finds the number `main`
            // reports.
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

    /// Returns whether a command whose run returned ends once it has said
    /// the notices it prints, with no answer or count, where `signal` is
    /// the signal that arrived: any signal. v1 meets a signal between any
    /// two of its steps, so one that arrives before the answer prints keeps
    /// it from printing, where the engine's run may have passed its last
    /// check for one.
    pub(crate) fn ends(signal: Option<c_int>) -> bool {
        signal.is_some()
    }
}

/// Registers for `signal` an action that kills each live child of the run
/// ([`child::live`]) where `received` says a signal has arrived already, so a
/// second signal, which ends the process before the run stops its children,
/// leaves none running.
#[expect(
    unsafe_code,
    reason = "no safe interface registers an action that kills a process; see AGENTS.md, Rust Workspace"
)]
fn kill_children_again(signal: c_int, received: Arc<AtomicBool>) -> io::Result<()> {
    let action = move || {
        if received.load(Ordering::Acquire) {
            for pid in child::live() {
                // SAFETY: `kill` takes plain values, and is safe in a signal
                // handler.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    };
    // NOTE: a hand-written action, which the org's signal conventions leave to
    // `signal-hook`'s flags: no flag can kill a child before the action that
    // ends the process runs, and v1 leaves no child behind.
    // SAFETY: the action loads atomics and calls `kill`, each safe in a
    // signal handler, and allocates nothing.
    unsafe { low_level::register(signal, action) }?;
    Ok(())
}

/// Returns whether the action the process holds for `signal` is to ignore it.
#[expect(
    unsafe_code,
    reason = "no safe interface reads the action of a signal; see AGENTS.md, Rust Workspace"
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that the action of a signal reads as ignored only where it is,
    /// as std's runtime leaves SIGPIPE, and that a number that names no
    /// signal fails to read.
    #[test]
    fn an_action_reads_as_ignored_only_where_it_is() -> io::Result<()> {
        assert!(ignored(libc::SIGPIPE)?);
        assert!(!ignored(SIGTERM)?);
        assert!(ignored(0).is_err());
        Ok(())
    }
}
