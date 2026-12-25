//! Interruptible writes to a potentially stalled reader.
//!
//! A blocking pipe write may restart after the signal handler returns.
//! A separate writer thread lets the command stop waiting in that case.

use std::io;
use std::io::Write;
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

/// How often a blocked writer checks for a signal.
const POLL: Duration = Duration::from_millis(20);

/// Give pending diagnostics time to drain on interrupt, even if the reader stalls.
const GRACE: Duration = Duration::from_millis(250);

pub(super) struct Stream {
    requests: SyncSender<Vec<u8>>,
    outcomes: Receiver<io::Result<usize>>,
    stop: Arc<AtomicBool>,
    abandoned: bool,
}

impl Stream {
    pub(super) fn new(
        mut writer: impl Write + Send + 'static,
        stop: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        // One write in flight. The worker can finish even if its caller left.
        let (requests, received) = mpsc::sync_channel::<Vec<u8>>(0);
        let (done, outcomes) = mpsc::sync_channel(1);
        thread::Builder::new().spawn(move || {
            for bytes in received {
                if done.send(write_progress(&mut writer, &bytes)).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self {
            requests,
            outcomes,
            stop,
            abandoned: false,
        })
    }
}

/// Like `write_all`, but report partial progress so a retry by `BufWriter`
/// never sends the same prefix twice.
fn write_progress(writer: &mut impl Write, bytes: &[u8]) -> io::Result<usize> {
    let mut count = 0;
    while count < bytes.len() {
        match writer.write(&bytes[count..]) {
            Ok(0) if count == 0 => return Err(io::ErrorKind::WriteZero.into()),
            Ok(0) => break,
            Ok(written) => count += written,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if count == 0 => return Err(error),
            Err(_) => break,
        }
    }
    Ok(count)
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // An abandoned write can still complete. Reject later writes with
        // a non-retryable error because the byte count is unknown.
        let stopped = || io::Error::other("the run was asked to stop");
        let disconnected = || io::Error::other("the writer of the stream has ended");
        if self.abandoned {
            return Err(stopped());
        }
        self.requests
            .send(bytes.to_vec())
            .map_err(|_error| disconnected())?;
        let mut deadline = None;
        loop {
            match self.outcomes.recv_timeout(POLL) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Disconnected) => return Err(disconnected()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.stop.load(Ordering::Acquire)
                && Instant::now() >= *deadline.get_or_insert_with(|| Instant::now() + GRACE)
            {
                self.abandoned = true;
                return Err(stopped());
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        // Each successful write already reached the unbuffered sink.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufWriter;
    use std::io::Read as _;
    use std::os::unix::net::UnixStream;

    use super::*;

    /// Checks that an interrupted write cannot be replayed when the reader resumes.
    #[test]
    fn an_abandoned_write_is_the_last_write() -> io::Result<()> {
        let (mut reader, writer) = UnixStream::pair()?;
        reader.set_read_timeout(Some(Duration::from_secs(10)))?;
        writer.set_write_timeout(Some(Duration::from_secs(10)))?;
        let mut stream = Stream::new(writer, Arc::new(AtomicBool::new(true)))?;

        // Hold the reader until the interrupted write returns.
        let page = vec![b'x'; 1 << 21];
        assert!(stream.write_all(&page).is_err());
        assert!(stream.write_all(b"while blocked").is_err());
        let mut shown = vec![0; page.len()];
        reader.read_exact(&mut shown)?;
        assert!(shown == page, "the abandoned write lost or reordered bytes");

        assert!(stream.write_all(b"after draining").is_err());
        drop(stream);
        assert_eq!(reader.read(&mut [0])?, 0);
        Ok(())
    }

    /// A sink that takes three bytes at a time and blocks until the reader is ready again.
    struct Slow {
        interrupted: bool,
        ready: Arc<AtomicBool>,
        writer: UnixStream,
    }

    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(io::ErrorKind::Interrupted.into());
            }
            if !self.ready.swap(false, Ordering::Relaxed) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.writer.write(&bytes[..bytes.len().min(3)])
        }

        fn flush(&mut self) -> io::Result<()> {
            self.writer.flush()
        }
    }

    /// Checks that a retried flush resumes after the last byte accepted by the reader.
    #[test]
    fn a_retried_flush_delivers_each_byte_once() -> io::Result<()> {
        let (mut reader, writer) = UnixStream::pair()?;
        reader.set_read_timeout(Some(Duration::from_secs(10)))?;
        let ready = Arc::new(AtomicBool::new(true));
        let sink = Slow {
            interrupted: false,
            ready: Arc::clone(&ready),
            writer,
        };
        let mut output = BufWriter::new(Stream::new(sink, Arc::default())?);
        output.write_all(b"abcdef")?;
        let error = output.flush().expect_err("the reader is stalled");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        ready.store(true, Ordering::Relaxed);
        output.flush()?;
        drop(output);

        let mut shown = Vec::new();
        reader.read_to_end(&mut shown)?;
        assert_eq!(shown, b"abcdef");
        Ok(())
    }

    /// Checks that a fixed sink reports its last successful bytes before a zero-length write.
    #[test]
    fn a_full_sink_reports_write_zero() -> io::Result<()> {
        let sink = io::Cursor::new([0_u8; 2]);
        let mut stream = Stream::new(sink, Arc::default())?;
        assert_eq!(stream.write(b"abcd")?, 2);
        let error = stream.write_all(b"cd").expect_err("the sink is full");
        assert_eq!(error.kind(), io::ErrorKind::WriteZero);
        Ok(())
    }

    /// A sink that terminates the output thread on the first write.
    struct Panicking;

    impl Write for Panicking {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            panic!("writer stopped");
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Checks that a lost writer fails both the pending write and later writes.
    #[test]
    fn a_writer_panic_fails_the_stream() -> io::Result<()> {
        let mut stream = Stream::new(Panicking, Arc::default())?;
        assert!(stream.write_all(b"pending").is_err());
        assert!(stream.write_all(b"later").is_err());
        Ok(())
    }
}
