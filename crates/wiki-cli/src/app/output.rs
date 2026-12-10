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

use wiki_pytext::codec;

use crate::app::outcome::CommandError;

/// How often a write that has not ended checks whether the run was asked to
/// stop.
const POLL: Duration = Duration::from_millis(20);

/// How long a write may still take once the run has been asked to stop: a
/// stream that takes the bytes takes them at once, and one whose reader has
/// stalled is left.
const GRACE: Duration = Duration::from_millis(250);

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
/// command before what it does next. Each stream is written by a thread of
/// its own, so a signal ends a run whose write waits on a reader that has
/// stalled, as it ends v1's.
pub(crate) struct Output {
    stdout: BufWriter<Stream>,
    stderr: Stream,
    /// Whether stdout is a terminal, where each write is flushed as written.
    interactive: bool,
    /// Whether stderr is a terminal, where a command adds guidance meant for
    /// a person alone.
    stderr_terminal: bool,
    /// Whether a write to stderr whose reader has gone is dropped, as it is
    /// in a public command's body ([`Self::carry_on`]).
    carry_on: bool,
    /// Whether a write to stderr met a pipe whose reader had gone.
    closed_stderr: bool,
    /// Whether such a write was dropped.
    dropped_stderr: bool,
}

impl Output {
    /// Opens both streams.
    ///
    /// stdout is written through a copy of its descriptor, since std's own
    /// handle reports a write to a descriptor opened for reading as done,
    /// where v1 reports it as a failure. Where no copy can be made, the run
    /// writes through std's handle. A write that has not ended once
    /// `stop` is set is left after [`GRACE`].
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the one place that opens stdout and stderr"
    )]
    pub(crate) fn new(stop: Arc<AtomicBool>) -> Self {
        let stdout = io::stdout();
        let interactive = stdout.is_terminal();
        let stdout: Box<dyn Write + Send> = match stdout.as_fd().try_clone_to_owned() {
            Ok(descriptor) => Box::new(File::from(descriptor)),
            Err(_) => Box::new(stdout),
        };
        Self {
            interactive,
            stderr_terminal: io::stderr().is_terminal(),
            stdout: BufWriter::new(Stream::new(stdout, Arc::clone(&stop))),
            stderr: Stream::new(Box::new(io::stderr()), stop),
            carry_on: false,
            closed_stderr: false,
            dropped_stderr: false,
        }
    }

    /// Sets whether a write to stderr whose reader has gone is dropped, so
    /// the command runs on to its end, as v1 runs a public command's body.
    /// Out of it, such a write fails, as does every later one.
    pub(crate) fn carry_on(&mut self, carry_on: bool) {
        self.carry_on = carry_on;
    }

    /// Returns whether a write to stderr was dropped since its reader had
    /// gone, which ends the run with 0, as a closed stdout does.
    pub(crate) fn dropped_stderr(&self) -> bool {
        self.dropped_stderr
    }

    /// Returns whether stderr is a terminal.
    pub(crate) fn stderr_terminal(&self) -> bool {
        self.stderr_terminal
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

    /// Writes what a child process wrote, as it wrote it: `stdout` to stdout
    /// and, once stdout is flushed, `stderr` to stderr.
    pub(crate) fn passthrough(&mut self, stdout: &[u8], stderr: &[u8]) -> Result<(), WriteError> {
        self.stdout.write_all(stdout).map_err(WriteError)?;
        self.flush()?;
        self.stderr.write_all(stderr).map_err(WriteError)
    }

    /// Writes what is buffered for stdout.
    pub(crate) fn flush(&mut self) -> Result<(), WriteError> {
        self.stdout.flush().map_err(WriteError)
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

    /// Writes `text` to stderr in one call.
    ///
    /// A pipe stays closed once its reader has gone, so each write after the
    /// first that meets it fails as the first did, or, while the command
    /// carries on, is dropped. std's handle already drops a write to a
    /// descriptor that is closed or not open for writing.
    fn write_stderr(&mut self, text: &str) -> Result<(), WriteError> {
        if !self.closed_stderr {
            match self.stderr.write_all(text.as_bytes()) {
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    self.closed_stderr = true;
                }
                written => return written.map_err(WriteError),
            }
        }
        if self.carry_on {
            self.dropped_stderr = true;
            return Ok(());
        }
        Err(WriteError(io::ErrorKind::BrokenPipe.into()))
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
    fn new(mut writer: Box<dyn Write + Send>, stop: Arc<AtomicBool>) -> Self {
        let (requests, received) = mpsc::sync_channel::<Vec<u8>>(0);
        let (done, outcomes) = mpsc::sync_channel(1);
        thread::spawn(move || {
            for bytes in received {
                if done.send(Self::take(&mut writer, &bytes)).is_err() {
                    break;
                }
            }
        });
        Self {
            requests,
            outcomes,
            left: false,
            stop,
        }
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

/// A failed write to stdout or stderr.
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
        let mut stream = Stream::new(Box::new(writer), Arc::new(AtomicBool::new(true)));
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
        ));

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
    fn a_write_that_takes_nothing_fails_once_nothing_more_is_taken() {
        let mut stream = Stream::new(
            Box::new(Stalling { calls: 0 }),
            Arc::new(AtomicBool::new(false)),
        );

        assert_eq!(stream.write(b"abcd").ok(), Some(2));
        let error = stream.write(b"cd").expect_err("the write should fail");
        assert_eq!(error.kind(), io::ErrorKind::WriteZero);
    }

    /// Checks that a stream whose writer has panicked fails the write that
    /// panicked and each write after it.
    #[test]
    fn a_stream_whose_writer_panicked_fails_each_write() {
        let mut stream = Stream::new(Box::new(Panicking), Arc::new(AtomicBool::new(false)));

        for _ in 0..2 {
            let error = stream
                .write_all(b"text")
                .expect_err("the write should fail");
            assert_eq!(error.to_string(), "the writer of the stream has ended");
        }
    }
}
