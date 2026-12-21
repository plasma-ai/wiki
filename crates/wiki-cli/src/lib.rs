//! Command-line interface for `wiki`.
//!
//! The crate exports one function, [`main`], which the `wiki` binary
//! calls.

// The two unsafe items, each under its own `#[expect]`, read a signal's
// action (`interrupt::ignored`) and register the action that kills the
// run's children on a second signal (`interrupt::kill_children_again`).
#![deny(unsafe_code)]

use std::io;
use std::io::Write as _;
use std::panic;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use signal_hook::consts::SIGXFSZ;
use signal_hook::flag;
use wiki_core::timing::Timings;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::output::WriteError;
use crate::config::Config;
use crate::interrupt::Interrupt;

mod app;
mod config;
mod interrupt;
mod timings;
mod trace;

/// Where a bug in the program is reported.
const ISSUES_URL: &str = "https://github.com/plasma-ai/wiki/issues";

/// Runs the command line and returns the status the process exits with.
///
/// A positive outcome exits 0 and a negative one 1. A failure prints
/// `error: <message>` and exits 2, as a usage error does, or 255 when the
/// merge program cannot run. If a reader closes stdout early, the command
/// exits 0 or, for the merge driver, with the merge's code. A failed write
/// to stderr changes no exit code. A run that received SIGINT, SIGTERM,
/// SIGHUP or SIGQUIT ends by that signal. A panic exits 101.
pub fn main() -> ExitCode {
    install_panic_hook();
    catch_file_size_signal();
    let config = Config::from_env();
    // The record is owed on every run, and clap ends a run itself on a usage
    // error or a request for help, so the record comes before the parse.
    if let Some(path) = &config.trace {
        trace::append(path);
    }
    let interrupt = Interrupt::new();
    let mut output = match Output::new(interrupt.flag()) {
        Ok(output) => output,
        Err(error) => {
            #[expect(
                clippy::disallowed_methods,
                reason = "the output writer itself could not start"
            )]
            let _ = writeln!(io::stderr(), "error: cannot start output writer: {error}");
            return ExitCode::from(2);
        }
    };
    let timings = config.timings.as_ref().map(|_| Timings::default());
    let result = app::run(&mut output, &config, &interrupt, timings.as_ref());
    // The one flush after the command: a failed write keeps its bytes in the
    // buffer, so the line that reports how the run ended is written without
    // another.
    let flushed = output.flush();
    if let (Some(path), Some(timings)) = (&config.timings, timings) {
        timings::append(path, &timings.into_timings());
    }
    // Ctrl-C reaches the whole process group, so a child killed by it
    // surfaces as an ordinary failure: once a signal has arrived, the run
    // ends by it, whatever the command and the last flush returned.
    if let Some(signal) = interrupt.signal() {
        return interrupt::terminate(signal);
    }
    let result = match result {
        // The merge driver's code is git's protocol: a reader that closed
        // stdout leaves its bytes in the buffer, and the flush above fails
        // on them, but the run still exits with the merge's code.
        Ok(CommandOutcome::Exit(code))
            if flushed.as_ref().is_err_and(WriteError::is_closed_pipe) =>
        {
            return ExitCode::from(code);
        }
        // v1 flushes each write, so it meets a failed write of stdout before
        // whatever the command did after it.
        result => flushed.map_err(CommandError::Write).and(result),
    };
    match result {
        Ok(CommandOutcome::Success) => ExitCode::SUCCESS,
        Ok(CommandOutcome::Negative) => ExitCode::from(1),
        Ok(CommandOutcome::Exit(code)) => ExitCode::from(code),
        Err(CommandError::Write(error)) if error.is_closed_pipe() => ExitCode::SUCCESS,
        Err(error) => {
            output.error(&error);
            // Git reads a driver exit of 2 as a conflict, even when the
            // merge program could not start.
            if matches!(error, CommandError::Merge(_)) {
                ExitCode::from(255)
            } else {
                ExitCode::from(2)
            }
        }
    }
}

/// Keeps SIGXFSZ from ending the process, as Python ignores it, so a write
/// past the file-size limit fails with `EFBIG` and the run unwinds as v1's
/// does: it removes its temporary file and reports the failure. A handler
/// does what Python's ignored action does for the run, and a child starts
/// with the default action, as Python's `subprocess` restores it.
fn catch_file_size_signal() {
    // Where the action cannot be set, the run keeps the default one.
    let _ = flag::register(SIGXFSZ, Arc::new(AtomicBool::new(false)));
}

/// Adds a line to the default panic message that says where to report it.
#[expect(
    clippy::disallowed_methods,
    reason = "a panic can unwind through the output type, so the hook writes to stderr itself"
)]
fn install_panic_hook() {
    let default_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        default_hook(info);
        // A failed write to stderr has nowhere to be reported.
        let _ = writeln!(
            io::stderr(),
            "This is a bug in wiki {}. Please report it at {ISSUES_URL}.",
            env!("CARGO_PKG_VERSION"),
        );
    }));
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering;

    use super::*;

    /// Checks that the panic hook lets a panic unwind past it: the panic
    /// reaches the code that catches it, and the destructors on its way run.
    #[test]
    fn the_panic_hook_lets_the_unwind_continue() {
        static DROPPED: AtomicBool = AtomicBool::new(false);
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                DROPPED.store(true, Ordering::Relaxed);
            }
        }
        install_panic_hook();
        let caught = panic::catch_unwind(|| {
            let _guard = Guard;
            panic!("a panic the test raises");
        });
        // The default hook comes back, for whatever runs next in the process.
        let _ = panic::take_hook();
        assert!(caught.is_err());
        assert!(DROPPED.load(Ordering::Relaxed));
    }
}
