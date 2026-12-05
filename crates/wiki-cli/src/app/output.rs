//! The one path from a command to stdout and stderr.

use std::error::Error as _;
use std::fs::File;
use std::io;
use std::io::BufWriter;
use std::io::IsTerminal as _;
use std::io::Stderr;
use std::io::Write;
use std::os::fd::AsFd as _;

use wiki_pytext::codec;

use crate::app::outcome::CommandError;

/// The output of a run, written as v1 writes it: the command's product and
/// its narration on stdout, and on stderr the notices, the other text v1
/// prints there, and a failure.
///
/// Every byte reaches its stream as the command wrote it: v1 writes with
/// color on, so it strips no escape sequence and no control character from a
/// pipe or a file, whatever the environment asks. stdout is buffered,
/// flushed before each notice and once when the command ends, before the
/// line that reports how the run ended, so the two streams keep the order of
/// v1's writes, each of which it flushes. A line of narration is flushed as
/// it is written, as v1 flushes each, so a stdout that fails stops the
/// command before what it does next.
pub(crate) struct Output {
    stdout: BufWriter<Box<dyn Write>>,
    stderr: Stderr,
    /// Whether stdout is a terminal, where each write is flushed as written.
    interactive: bool,
}

impl Output {
    /// Opens both streams.
    ///
    /// stdout is written through a copy of its descriptor, since std's own
    /// handle reports a write to a descriptor opened for reading as done,
    /// where v1 reports it as a failure. Where no copy can be made, the run
    /// writes through std's handle.
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the one place that opens stdout and stderr"
    )]
    pub(crate) fn new() -> Self {
        let stdout = io::stdout();
        let interactive = stdout.is_terminal();
        let stdout: Box<dyn Write> = match stdout.as_fd().try_clone_to_owned() {
            Ok(descriptor) => Box::new(File::from(descriptor)),
            Err(_) => Box::new(stdout),
        };
        Self {
            interactive,
            stdout: BufWriter::new(stdout),
            stderr: io::stderr(),
        }
    }

    /// Writes one line of the command's product to stdout.
    pub(crate) fn data(&mut self, line: &str) -> Result<(), WriteError> {
        self.write_stdout(line, "\n")
    }

    /// Writes text of the command's product to stdout as it is, with no
    /// newline added.
    pub(crate) fn data_text(&mut self, text: &str) -> Result<(), WriteError> {
        self.write_stdout(text, "")
    }

    /// Writes one line of narration, what a command says it did, to stdout,
    /// where v1 prints it, and flushes it.
    pub(crate) fn status(&mut self, line: &str) -> Result<(), WriteError> {
        self.write_stdout(line, "\n")?;
        self.flush()
    }

    /// Writes one line to stderr, once stdout is flushed: a notice, or other
    /// text v1 prints there.
    pub(crate) fn notice(&mut self, line: &str) -> Result<(), WriteError> {
        self.flush()?;
        self.write_stderr(&format!("{line}\n"))
    }

    /// Writes the line that ends a run to stderr, such as `Interrupted.`.
    ///
    /// Like [`Self::error`], it leaves stdout to the run's last flush.
    pub(crate) fn final_notice(&mut self, line: &str) -> Result<(), WriteError> {
        self.write_stderr(&format!("{line}\n"))
    }

    /// Writes a failure to stderr: a usage error as the parser words it, and
    /// any other failure as v1's `Error: <message>`, with the message of each
    /// cause after it.
    ///
    /// It does not flush stdout, which the run flushes once before it reports
    /// how it ended: a failed write leaves its bytes in the buffer, so a
    /// second flush would fail again and the line would be lost.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError`] where stderr fails.
    pub(crate) fn error(&mut self, error: &CommandError) -> Result<(), WriteError> {
        let text = match error {
            CommandError::Usage(error) => error.render().to_string(),
            error => {
                let mut text = format!("Error: {error}");
                let mut cause = error.source();
                while let Some(error) = cause {
                    text.push_str(&format!(": {error}"));
                    cause = error.source();
                }
                text + "\n"
            }
        };
        self.write_stderr(&text)
    }

    /// Writes what is buffered for stdout.
    pub(crate) fn flush(&mut self) -> Result<(), WriteError> {
        self.stdout.flush().map_err(WriteError)
    }

    /// Writes `text` and then `end` to stdout, and flushes it on a terminal.
    fn write_stdout(&mut self, text: &str, end: &str) -> Result<(), WriteError> {
        self.stdout.write_all(text.as_bytes()).map_err(WriteError)?;
        self.stdout.write_all(end.as_bytes()).map_err(WriteError)?;
        if self.interactive {
            self.flush()?;
        }
        Ok(())
    }

    /// Writes `text` to stderr in one call.
    fn write_stderr(&mut self, text: &str) -> Result<(), WriteError> {
        self.stderr.write_all(text.as_bytes()).map_err(WriteError)
    }
}

/// A failed write to stdout or stderr.
///
/// Its text is that of the `OSError` v1 reports in its place, such as
/// `[Errno 28] No space left on device`.
#[derive(Debug, thiserror::Error)]
#[error("{}", oserror_text(.0))]
pub(crate) struct WriteError(io::Error);

impl WriteError {
    /// Returns whether the reader closed the pipe, which is not a failure.
    pub(crate) fn is_closed_pipe(&self) -> bool {
        self.0.kind() == io::ErrorKind::BrokenPipe
    }
}

/// Returns the text Python gives an `OSError` of `error`'s number, or the
/// error's own text where it has none.
fn oserror_text(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(errno) => format!("[Errno {errno}] {}", codec::strerror(errno)),
        None => error.to_string(),
    }
}
