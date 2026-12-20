//! The one path from a command to stdout and stderr.

use std::error::Error as _;
use std::fmt;
use std::fs::File;
use std::io;
use std::io::BufWriter;
use std::io::IsTerminal as _;
use std::io::Write;
use std::os::fd::AsFd as _;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::SyncSender;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use anstream::AutoStream;
use anstyle::AnsiColor;
use anstyle::Effects;
use anstyle::Style;
use clap::ColorChoice;
use wiki_core::notice::Level;
use wiki_core::notice::Notice;
use wiki_pytext::codec;

use crate::app::outcome::CommandError;

/// How often a write that has not ended checks whether the run was asked to
/// stop.
const POLL: Duration = Duration::from_millis(20);

/// How long a write may still take once the run has been asked to stop: a
/// stream that takes the bytes takes them at once, and one whose reader has
/// stalled is left.
const GRACE: Duration = Duration::from_millis(250);

/// The style of the `error:` and `caused by:` labels.
const ERROR: Style = AnsiColor::Red.on_default().effects(Effects::BOLD);

/// The style of the `warning:` label.
const WARNING: Style = AnsiColor::Yellow.on_default().effects(Effects::BOLD);

/// The style of the `hint:` label.
const HINT: Style = AnsiColor::Cyan.on_default().effects(Effects::BOLD);

/// The label a line on stderr prints after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Label {
    /// No label: narration, or other text v1 prints there.
    Plain,
    /// `warning:`, for what a run skipped or tolerated.
    Warning,
    /// `hint:`, for what the reader may do next.
    Hint,
}

/// One line on stderr: its text, and the label it prints after.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Line {
    /// The label the text prints after.
    pub(crate) label: Label,
    /// The text, with no newline.
    pub(crate) text: String,
}

impl Line {
    /// Returns the line `text` says of `notice`: a warning where v1 logs the
    /// notice's kind as one, and narration otherwise.
    pub(crate) fn of(notice: &Notice, text: String) -> Self {
        let label = match notice.level() {
            Level::Warning => Label::Warning,
            Level::Info => Label::Plain,
        };
        Self { label, text }
    }

    /// Returns the diagnostic line for `notice` on stderr.
    pub(crate) fn notice(notice: &Notice) -> Self {
        Self::of(notice, notice.diagnostic())
    }

    /// Returns a line of `text` with `label`.
    pub(crate) fn new(label: Label, text: impl Into<String>) -> Self {
        Self {
            label,
            text: text.into(),
        }
    }
}

/// The output of a run: the command's product on stdout, and on stderr its
/// narration, its notices, warnings and hints, the other text v1 prints
/// there, and a failure.
///
/// Every byte of a line reaches its stream as the command wrote it: v1
/// writes with color on, so no escape sequence and no control character is
/// stripped from a pipe or a file, whatever the environment asks; only the
/// labels on stderr take a color, where `--color` and the environment give
/// one. stdout is buffered, flushed before each line on stderr and once
/// when the command ends, before the line that reports how the run ended,
/// so the two streams keep the order of the writes. A write to stderr that
/// fails is dropped, and the run goes on to end with its own exit code.
/// Each stream is written by a thread of its own, so a signal ends a run
/// whose write waits on a reader that has stalled, as it ends v1's.
pub(crate) struct Output {
    stdout: BufWriter<Stream>,
    stderr: Stream,
    /// Whether stdout is a terminal, where each write is flushed as written.
    interactive: bool,
    /// Whether stderr is a terminal, where a command adds guidance meant for
    /// a person alone ([`Self::terminal_hint`]).
    stderr_terminal: bool,
    /// Whether the environment and stderr's terminal give labels a color,
    /// the decision `--color auto` takes.
    auto_color: bool,
    /// Whether the labels on stderr take a color.
    color: bool,
    /// Whether `--quiet` silences narration and the hints a command prints
    /// on its own.
    quiet: bool,
}

impl Output {
    /// Opens both streams, with labels colored as the environment and
    /// stderr's terminal decide until [`Self::configure`] is called.
    ///
    /// stdout is written through a copy of its descriptor, since std's own
    /// handle reports a write to a descriptor opened for reading as done,
    /// where v1 reports it as a failure. Where no copy can be made, the run
    /// writes through std's handle. A write that has not ended once
    /// `stop` is set is left after [`GRACE`].
    ///
    /// # Errors
    ///
    /// Returns the operating system's error if either writer cannot start.
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the one place that opens stdout and stderr"
    )]
    pub(crate) fn new(stop: Arc<AtomicBool>) -> io::Result<Self> {
        let stdout = io::stdout();
        let interactive = stdout.is_terminal();
        let stdout: Box<dyn Write + Send> = match stdout.as_fd().try_clone_to_owned() {
            Ok(descriptor) => Box::new(File::from(descriptor)),
            Err(_) => Box::new(stdout),
        };
        let stderr = io::stderr();
        let auto_color = AutoStream::choice(&stderr) != anstream::ColorChoice::Never;
        Ok(Self {
            interactive,
            stderr_terminal: stderr.is_terminal(),
            auto_color,
            color: auto_color,
            quiet: false,
            stdout: BufWriter::new(Stream::new(stdout, Arc::clone(&stop))?),
            stderr: Stream::new(Box::new(stderr), stop)?,
        })
    }

    /// Applies the global options: when labels take a color, and whether
    /// narration and a command's own hints are silenced.
    pub(crate) fn configure(&mut self, color: ColorChoice, quiet: bool) {
        self.color = match color {
            ColorChoice::Auto => self.auto_color,
            ColorChoice::Always => true,
            ColorChoice::Never => false,
        };
        self.quiet = quiet;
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

    /// Writes one line of narration, what a command says it did, to stderr,
    /// unless `--quiet` is set.
    pub(crate) fn status(&mut self, line: &str) -> Result<(), WriteError> {
        if self.quiet {
            return Ok(());
        }
        self.line(&Line::new(Label::Plain, line))
    }

    /// Writes one hint that the command prints on its own, as `hint:` and
    /// `text`, to stderr, unless `--quiet` is set ([`Self::line`]).
    pub(crate) fn hint(&mut self, text: &str) -> Result<(), WriteError> {
        self.line(&Line::new(Label::Hint, text))
    }

    /// Writes one hint meant for a person alone, as [`Self::hint`] does, where
    /// stderr is a terminal: a script has no use for it.
    pub(crate) fn terminal_hint(&mut self, text: &str) -> Result<(), WriteError> {
        if !self.stderr_terminal {
            return Ok(());
        }
        self.hint(text)
    }

    /// Writes one warning, as `warning:` and `text`, to stderr.
    pub(crate) fn warning(&mut self, text: &str) -> Result<(), WriteError> {
        self.line(&Line::new(Label::Warning, text))
    }

    /// Writes one line to stderr with no label, whatever `--quiet` says:
    /// text v1 prints there that is no narration, such as the notice that a
    /// search found nothing.
    pub(crate) fn notice(&mut self, line: &str) -> Result<(), WriteError> {
        self.line(&Line::new(Label::Plain, line))
    }

    /// Writes `notice`'s description to stderr, whatever `--quiet` says,
    /// after `warning:` where its kind is a warning.
    pub(crate) fn event(&mut self, notice: &Notice) -> Result<(), WriteError> {
        self.line(&Line::notice(notice))
    }

    /// Writes `line` to stderr after its label, once stdout is flushed,
    /// unless it is a hint and `--quiet` is set: every hint a command prints
    /// on its own comes here, a condensed run's closing line among them.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError`] where the flush of stdout fails; a failed
    /// write to stderr is dropped.
    pub(crate) fn line(&mut self, line: &Line) -> Result<(), WriteError> {
        if self.quiet && line.label == Label::Hint {
            return Ok(());
        }
        self.flush()?;
        let label = match line.label {
            Label::Plain => String::new(),
            Label::Warning => self.label(WARNING, "warning:") + " ",
            Label::Hint => self.label(HINT, "hint:") + " ",
        };
        self.write_stderr(&format!("{label}{}\n", line.text));
        Ok(())
    }

    /// Writes a failure to stderr: a usage error as the parser words it, and
    /// any other failure as `error: <message>`, then its causes and one
    /// `hint:` line for each of its remedies.
    ///
    /// A failure v1 reports too keeps v1's message whole on its line, the
    /// message of each cause after it; a failure of the binary's own gives
    /// each cause a `caused by:` line of its own. A failed write to stderr
    /// is dropped. It does not flush stdout, which the run flushes once
    /// before it reports how it ended: a failed write leaves its bytes in
    /// the buffer, so a second flush would fail again.
    pub(crate) fn error(&mut self, error: &CommandError) {
        let text = match error {
            CommandError::Usage(error) => error.render().to_string(),
            error => {
                let mut text = format!("{} {error}", self.label(ERROR, "error:"));
                let mut cause = error.source();
                while let Some(source) = cause {
                    if error.reported_by_v1() {
                        text.push_str(&format!(": {source}"));
                    } else {
                        let label = self.label(ERROR, "caused by:");
                        text.push_str(&format!("\n{label} {source}"));
                    }
                    cause = source.source();
                }
                text.push('\n');
                for remedy in error.hints() {
                    text.push_str(&format!("{} {remedy}\n", self.label(HINT, "hint:")));
                }
                text
            }
        };
        self.write_stderr(&text);
    }

    /// Writes what a child process wrote, as it wrote it: `stdout` to stdout
    /// and, once stdout is flushed, `stderr` to stderr, where a failed write
    /// is dropped.
    pub(crate) fn passthrough(&mut self, stdout: &[u8], stderr: &[u8]) -> Result<(), WriteError> {
        self.stdout.write_all(stdout).map_err(WriteError)?;
        self.flush()?;
        // A failed write to stderr has nowhere to be reported.
        let _ = self.stderr.write_all(stderr);
        Ok(())
    }

    /// Writes what is buffered for stdout.
    pub(crate) fn flush(&mut self) -> Result<(), WriteError> {
        self.stdout.flush().map_err(WriteError)
    }

    /// Returns `text`, a label, in `style` where labels take a color.
    fn label(&self, style: Style, text: &str) -> String {
        if self.color {
            format!("{style}{text}{style:#}")
        } else {
            text.to_owned()
        }
    }

    /// Writes `text` and then `end` to stdout, and flushes it on a terminal.
    ///
    /// The two go in one write, as v1 writes them: a text too long for the
    /// buffer is written at once, and its end with it, so a reader that
    /// closes after it does not fail a later flush of the end alone.
    fn write_stdout(&mut self, text: &str, end: &str) -> Result<(), WriteError> {
        let written = if end.is_empty() {
            self.stdout.write_all(text.as_bytes())
        } else {
            self.stdout.write_all([text, end].concat().as_bytes())
        };
        written.map_err(WriteError)?;
        if self.interactive {
            self.flush()?;
        }
        Ok(())
    }

    /// Writes `text` to stderr in one call, and drops it where the write
    /// fails: a reader that closed stderr, or a stderr that takes no write,
    /// leaves the run to go on and end with its own exit code.
    fn write_stderr(&mut self, text: &str) {
        // A failed write to stderr has nowhere to be reported.
        let _ = self.stderr.write_all(text.as_bytes());
    }
}

/// A stream written by a thread of its own, one write at a time, which the
/// run stops waiting for once it has been asked to stop.
///
/// A write to a full pipe restarts after a signal's handler, so a run that
/// wrote itself would wait for the reader. Each write returns the count of
/// bytes the thread's writer took, so a buffered writer above it sends none
/// of them again; an error is returned only where the writer took none. A
/// write the run has left is still the thread's, and how much of it goes
/// out is not known, so the stream refuses every later write and the process
/// ends without it. The error of a write the run has left is not of the
/// kind [`io::ErrorKind::Interrupted`], which a buffered writer would retry.
struct Stream {
    /// Hands the thread the bytes of one write.
    requests: SyncSender<Vec<u8>>,
    /// What the writer took of each write, in order.
    outcomes: Receiver<Taken>,
    /// Whether the run has left a write, which refuses every later one.
    left: bool,
    /// Set once the run has been asked to stop.
    stop: Arc<AtomicBool>,
}

/// What the thread's writer took of one write.
struct Taken {
    /// The count of the write's first bytes that went out.
    count: usize,
    /// The error that stopped the write before its last byte.
    error: Option<io::Error>,
}

impl Stream {
    /// Starts the thread that writes to `writer`.
    fn new(mut writer: Box<dyn Write + Send>, stop: Arc<AtomicBool>) -> io::Result<Self> {
        let (requests, received) = mpsc::sync_channel::<Vec<u8>>(0);
        let (done, outcomes) = mpsc::sync_channel(1);
        thread::Builder::new().spawn(move || {
            for bytes in received {
                if done.send(Self::take(&mut writer, &bytes)).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self {
            requests,
            outcomes,
            left: false,
            stop,
        })
    }

    /// Writes `bytes` to `writer` until all are taken or a write fails, as
    /// `write_all` does, and returns how many it took.
    fn take(writer: &mut Box<dyn Write + Send>, bytes: &[u8]) -> Taken {
        let mut count = 0;
        while count < bytes.len() {
            match writer.write(&bytes[count..]) {
                Ok(0) => {
                    return Taken {
                        count,
                        error: Some(io::ErrorKind::WriteZero.into()),
                    };
                }
                Ok(written) => count += written,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    return Taken {
                        count,
                        error: Some(error),
                    };
                }
            }
        }
        Taken { count, error: None }
    }

    /// Returns the error of a write the run has left, and of each write
    /// after it.
    fn left_error() -> io::Error {
        io::Error::other("the run was asked to stop")
    }

    /// Returns the error of a write after the thread has ended, which only a
    /// panic of the writer ends.
    fn ended_error() -> io::Error {
        io::Error::other("the writer of the stream has ended")
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.left {
            return Err(Self::left_error());
        }
        if self.requests.send(bytes.to_vec()).is_err() {
            return Err(Self::ended_error());
        }
        let mut deadline = None;
        loop {
            match self.outcomes.recv_timeout(POLL) {
                Ok(Taken {
                    count: 0,
                    error: Some(error),
                }) => return Err(error),
                // An error after some bytes went out comes back on the next
                // write, as `write` reports it.
                Ok(Taken { count, .. }) => return Ok(count),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Self::ended_error()),
            }
            if self.stop.load(Ordering::Acquire)
                && Instant::now() >= *deadline.get_or_insert_with(|| Instant::now() + GRACE)
            {
                self.left = true;
                return Err(Self::left_error());
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        // Each write has ended, through the thread's unbuffered writer.
        Ok(())
    }
}

/// A failed write to stdout.
///
/// Its text is that of the `OSError` v1 reports in its place, such as
/// `[Errno 28] No space left on device`, or, for a write that would block,
/// the text Python's buffered writer gives its `BlockingIOError`.
#[derive(Debug, thiserror::Error)]
pub(crate) struct WriteError(io::Error);

impl WriteError {
    /// Returns whether the reader closed the pipe, which is not a failure.
    pub(crate) fn is_closed_pipe(&self) -> bool {
        self.0.kind() == io::ErrorKind::BrokenPipe
    }
}

impl fmt::Display for WriteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.raw_os_error() {
            Some(errno) if self.0.kind() == io::ErrorKind::WouldBlock => write!(
                formatter,
                "[Errno {errno}] write could not complete without blocking"
            ),
            _ => formatter.write_str(&codec::os_error_text(&self.0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::sync::Mutex;

    use super::*;

    impl Output {
        /// Returns the bytes of a short diagnostic sent to a pipe.
        pub(in crate::app) fn capture_error(error: &CommandError) -> io::Result<Vec<u8>> {
            let (mut reader, writer) = io::pipe()?;
            let stop = Arc::new(AtomicBool::new(false));
            let mut output = Self::new(Arc::clone(&stop))?;
            output.configure(ColorChoice::Never, false);
            output.stderr = Stream::new(Box::new(writer), stop)?;
            output.error(error);
            drop(output);
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            Ok(bytes)
        }
    }

    /// A writer whose every write panics, as it flushes first.
    struct Panicking;

    impl Write for Panicking {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.flush()?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("the writer panics");
        }
    }

    /// A writer that takes up to three bytes of each write but its second
    /// and third, which fail as a write that would block, as a pipe a reader
    /// drains slowly. Each write flushes first, as [`Panicking`]'s does, so
    /// the flush the stream never asks for runs too.
    struct Halting {
        /// The bytes it has taken.
        taken: Arc<Mutex<Vec<u8>>>,
        /// The count of writes so far.
        calls: usize,
    }

    impl Write for Halting {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.flush()?;
            self.calls += 1;
            if matches!(self.calls, 2 | 3) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let count = bytes.len().min(3);
            self.taken
                .lock()
                .expect("the test should not panic")
                .extend_from_slice(&bytes[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Checks that a write to a pipe whose reader has stalled is left once
    /// the run has been asked to stop, and that the stream refuses each
    /// write after it, even once the left one has ended, so its bytes reach
    /// the reader once.
    #[test]
    fn a_write_the_run_has_left_refuses_every_later_write() -> io::Result<()> {
        let (mut reader, writer) = io::pipe()?;
        let mut stream = Stream::new(Box::new(writer), Arc::new(AtomicBool::new(true)))?;
        // More than any pipe holds, so the write waits for the reader.
        let left = vec![b'x'; 1 << 20];

        for bytes in [left.as_slice(), b"refused"] {
            let error = stream.write(bytes).expect_err("the write should be left");
            assert_eq!(error.to_string(), "the run was asked to stop");
        }
        let drained = thread::spawn(move || {
            let mut read = Vec::new();
            reader.read_to_end(&mut read).map(|_| read)
        });
        // The left write ends once the reader drains the pipe, and the
        // stream still refuses what comes after it.
        thread::sleep(GRACE);
        let error = stream
            .write(b"refused")
            .expect_err("the write should be refused");
        assert_eq!(error.to_string(), "the run was asked to stop");
        // The pipe ends once the thread has dropped its end.
        drop(stream);
        let read = drained.join().expect("the reader should not panic")?;
        assert_eq!(read, left);
        Ok(())
    }

    /// Checks that a buffered stream whose writer takes part of a write and
    /// then fails sends each byte once: the write reports what was taken,
    /// and a later flush sends only the rest.
    #[test]
    fn a_write_cut_short_sends_each_byte_once() -> io::Result<()> {
        let taken = Arc::new(Mutex::new(Vec::new()));
        let writer = Halting {
            taken: Arc::clone(&taken),
            calls: 0,
        };
        let mut stdout = BufWriter::new(Stream::new(
            Box::new(writer),
            Arc::new(AtomicBool::new(false)),
        )?);

        stdout.write_all(b"abcdef")?;
        let error = stdout.flush().expect_err("the flush should fail");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        stdout.flush()?;
        let taken = taken.lock().expect("the writer should not panic");
        assert_eq!(taken.as_slice(), b"abcdef");
        Ok(())
    }

    /// A writer whose first write is interrupted, whose second takes two
    /// bytes, and whose every write after them takes none. Each write
    /// flushes first, as [`Panicking`]'s does, so the flush the stream never
    /// asks for runs too.
    struct Stalling {
        /// The count of writes so far.
        calls: usize,
    }

    impl Write for Stalling {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.flush()?;
            self.calls += 1;
            match self.calls {
                1 => Err(io::ErrorKind::Interrupted.into()),
                2 => Ok(bytes.len().min(2)),
                _ => Ok(0),
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Checks that a stream retries a write that was interrupted, reports
    /// the bytes taken before a write that takes none, and fails the next
    /// write as one that wrote nothing.
    #[test]
    fn a_write_that_takes_nothing_fails_once_nothing_more_is_taken() -> io::Result<()> {
        let mut stream = Stream::new(
            Box::new(Stalling { calls: 0 }),
            Arc::new(AtomicBool::new(false)),
        )?;

        assert_eq!(stream.write(b"abcd").ok(), Some(2));
        let error = stream.write(b"cd").expect_err("the write should fail");
        assert_eq!(error.kind(), io::ErrorKind::WriteZero);
        Ok(())
    }

    /// Checks that a stream whose writer has panicked fails the write that
    /// panicked and each write after it.
    #[test]
    fn a_stream_whose_writer_panicked_fails_each_write() -> io::Result<()> {
        let mut stream = Stream::new(Box::new(Panicking), Arc::new(AtomicBool::new(false)))?;

        for _ in 0..2 {
            let error = stream
                .write_all(b"text")
                .expect_err("the write should fail");
            assert_eq!(error.to_string(), "the writer of the stream has ended");
        }
        Ok(())
    }
}
