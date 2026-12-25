//! Entry point and exit status handling for the `wiki` binary.

// Only the signal handlers in interrupt.rs need unsafe code.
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
    // Help, version and usage errors also need a trace record.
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
    // A failed flush leaves bytes buffered. Do not retry when reporting it.
    let flushed = output.flush();
    if let (Some(path), Some(timings)) = (&config.timings, timings) {
        timings::append(path, &timings.into_timings());
    }
    // Ctrl-C can also kill a child. The signal takes precedence over
    // a child failure or a failed flush.
    if let Some(signal) = interrupt.signal() {
        return interrupt::terminate(signal);
    }
    let result = match result {
        // Git must see the driver's exit code even if the reader went away.
        Ok(CommandOutcome::Exit(code))
            if flushed.as_ref().is_err_and(WriteError::is_closed_pipe) =>
        {
            return ExitCode::from(code);
        }
        // A buffered write failure precedes any later command error.
        result => flushed.map_err(CommandError::Write).and(result),
    };
    match result {
        Ok(CommandOutcome::Success) => ExitCode::SUCCESS,
        Ok(CommandOutcome::Negative) => ExitCode::from(1),
        Ok(CommandOutcome::Exit(code)) => ExitCode::from(code),
        Err(CommandError::Write(error)) if error.is_closed_pipe() => ExitCode::SUCCESS,
        Err(error) => {
            output.error(&error);
            // A signal can end a diagnostic blocked on a stalled reader.
            if let Some(signal) = interrupt.signal() {
                return interrupt::terminate(signal);
            }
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

/// Let an oversized write fail with `EFBIG` so temporary files are cleaned
/// up. A handler, unlike an ignored signal, resets on exec in children.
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
    use super::*;

    /// Checks that reporting a panic still lets a temporary file clean itself up.
    #[test]
    fn a_panic_unwinds_through_the_reporter() -> anyhow::Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let path = file.path().to_path_buf();
        let previous = panic::take_hook();
        install_panic_hook();
        let result = panic::catch_unwind(move || {
            let _draft = file;
            panic!("interrupted write");
        });
        panic::set_hook(previous);
        assert!(result.is_err());
        assert!(!path.try_exists()?);
        Ok(())
    }
}
