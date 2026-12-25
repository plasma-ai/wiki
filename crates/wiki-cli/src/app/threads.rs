//! Worker pool sizing under the process's open-file limit.

use std::ffi::OsStr;
use std::num::NonZeroUsize;

use rustix::process;
use rustix::process::Resource;

use crate::config::Config;

/// The worker count when `WIKI_THREADS` is unset or empty.
///
/// On the largest wiki measured, a single run reached peak speed at six
/// workers. Four or eight concurrent runs reached peak throughput at four
/// workers each, but four workers slowed a single run by about 10%.
const DEFAULT_THREADS: NonZeroUsize =
    NonZeroUsize::new(8).expect("the default count should be positive");

/// Reject excessive requests before Rayon starts all workers at once or
/// silently caps the count at its own limit.
const MAX_THREADS: usize = 256;

/// Headroom for standard streams, the search database and journal, and Git pipes.
const RESERVED_FILES: u64 = 32;

/// One file per worker plus one spare descriptor.
const FILES_PER_THREAD: u64 = 2;

/// Builds the engine's global worker pool.
///
/// Returns a warning only when the file limit reduces an explicit request.
/// The caller prints it after any fixed-clock warning.
///
/// # Errors
///
/// Returns [`ThreadsError::Invalid`] for an invalid `WIKI_THREADS` and
/// [`ThreadsError::Pool`] if the workers cannot start.
pub(crate) fn build_pool(config: &Config) -> Result<Option<String>, ThreadsError> {
    let requested = config.threads.as_deref().map(parse_count).transpose()?;
    let count = requested.unwrap_or(DEFAULT_THREADS);
    let limit = process::getrlimit(Resource::Nofile).current;
    let threads = limit.map_or(count, |limit| count.min(threads_for_limit(limit)));
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads.get())
        .build_global()
        .map_err(|error| ThreadsError::Pool {
            threads,
            source: PoolError(error),
        })?;
    if let (Some(requested), Some(limit)) = (requested, limit)
        && threads < requested
    {
        return Ok(Some(format!(
            "WIKI_THREADS names {requested} threads, but the limit of {limit} open files \
            leaves room for {threads}; running {threads}"
        )));
    }
    Ok(None)
}

/// Keeps at least one worker even when the file budget is exhausted.
fn threads_for_limit(limit: u64) -> NonZeroUsize {
    let threads = usize::try_from(limit.saturating_sub(RESERVED_FILES) / FILES_PER_THREAD)
        .unwrap_or(usize::MAX);
    NonZeroUsize::new(threads).unwrap_or(NonZeroUsize::MIN)
}

/// Parses an explicit `WIKI_THREADS` count.
///
/// # Errors
///
/// Returns [`ThreadsError::Invalid`] for a value that is not a positive
/// integer up to [`MAX_THREADS`] written in ASCII digits alone.
fn parse_count(value: &OsStr) -> Result<NonZeroUsize, ThreadsError> {
    // The integer parser alone would accept a leading plus sign.
    value
        .to_str()
        .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|digits| digits.parse::<NonZeroUsize>().ok())
        .filter(|threads| threads.get() <= MAX_THREADS)
        .ok_or_else(|| ThreadsError::Invalid {
            value: value.to_string_lossy().into_owned(),
        })
}

/// The failure to build the engine's thread pool.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ThreadsError {
    /// The requested count is malformed or out of range.
    #[error("WIKI_THREADS must be a positive integer up to {MAX_THREADS}, not {value:?}")]
    Invalid {
        /// The original value with invalid UTF-8 replaced by U+FFFD.
        value: String,
    },
    /// The threads could not be started.
    #[error("cannot start {threads} threads")]
    Pool {
        /// The worker count after applying the file limit.
        threads: NonZeroUsize,
        source: PoolError,
    },
}

/// A pool failure as one cause. Rayon displays the I/O error itself and
/// also returns it as its source, which would print the same cause twice.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct PoolError(rayon::ThreadPoolBuildError);

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;
    use crate::app::output::Output;

    /// Checks that a failed pool reports the requested count and the OS error exactly once.
    #[test]
    fn a_failed_pool_names_the_count_and_cause() -> anyhow::Result<()> {
        let threads = NonZeroUsize::new(4).expect("a positive count");
        let failure = rayon::ThreadPoolBuilder::new()
            .num_threads(threads.get())
            .spawn_handler(|_| Err(io::Error::other("no more threads")))
            .build()
            .expect_err("the OS refused to start a worker");
        let error = ThreadsError::Pool {
            threads,
            source: PoolError(failure),
        };
        assert_eq!(
            Output::capture_error(&error.into())?,
            b"error: cannot start 4 threads\ncaused by: no more threads\n"
        );
        Ok(())
    }
}
