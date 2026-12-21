//! The size of the engine's thread pool: `WIKI_THREADS`, or the default,
//! within the limit of open files.

use std::ffi::OsStr;
use std::fmt;
use std::num::NonZeroUsize;

use rustix::process;
use rustix::process::Resource;

use crate::config::Config;

/// The threads of the pool where `WIKI_THREADS` names no other count.
///
/// Reading a wiki is bound by the kernel. On the largest wiki at hand, a lone
/// run is fastest from six threads up, and four or eight runs at once finish
/// as many runs a second at any count from four up; four threads cost a lone
/// run some 10% more.
const DEFAULT_THREADS: NonZeroUsize =
    NonZeroUsize::new(8).expect("the default count should be positive");

/// The most threads `WIKI_THREADS` may name.
///
/// rayon starts every thread of its pool at once and cuts a count past its
/// own limit without a word, so a count past this one is refused, never
/// started or cut.
const MAX_THREADS: usize = 256;

/// The files a run holds open besides those of the pool's threads, with
/// room to spare: the standard streams, the search index's database with
/// its journal, and the pipes of a git child.
const RESERVED_FILES: u64 = 32;

/// The open files the pool leaves room for a thread: each reads one file
/// at a time, and the second is room to spare.
const FILES_PER_THREAD: u64 = 2;

/// A count of threads `WIKI_THREADS` names that the limit of open files
/// cuts, which displays as the warning that says so.
#[derive(Debug)]
pub(crate) struct Cut {
    /// The count `WIKI_THREADS` names.
    asked: NonZeroUsize,
    /// The count the pool runs.
    threads: NonZeroUsize,
    /// The soft limit of open files.
    limit: u64,
}

impl fmt::Display for Cut {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            asked,
            threads,
            limit,
        } = self;
        write!(
            formatter,
            "WIKI_THREADS names {asked} threads, but the limit of {limit} open files \
            leaves room for {threads}; running {threads}"
        )
    }
}

/// Builds the pool every parallel stage of the engine runs on, of the size
/// `config`'s `WIKI_THREADS` names, or of [`DEFAULT_THREADS`], and returns
/// the [`Cut`] of a count `WIKI_THREADS` names past [`allowed`].
///
/// It is called once, as a command starts: the pool is the process's, and
/// the engine runs on it without naming it. Each thread holds files open
/// as it reads, so a pool past the limit of open files would fail reads a
/// run with fewer threads makes; the default is cut without a word.
///
/// # Errors
///
/// Returns [`ThreadsError::Invalid`] for a value that is no positive
/// integer up to [`MAX_THREADS`], and [`ThreadsError::Pool`] where the
/// threads cannot be started.
pub(crate) fn build_pool(config: &Config) -> Result<Option<Cut>, ThreadsError> {
    let asked = threads(config.threads.as_deref())?;
    let limit = process::getrlimit(Resource::Nofile).current;
    let threads = limit.map_or(asked, |limit| asked.min(allowed(limit)));
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads.get())
        .build_global()
        .map_err(|error| ThreadsError::Pool {
            threads,
            source: PoolError(error),
        })?;
    Ok(limit
        .filter(|_| config.threads.is_some() && threads < asked)
        .map(|limit| Cut {
            asked,
            threads,
            limit,
        }))
}

/// Returns the most threads whose open files fit the soft limit `limit`
/// beside the [`RESERVED_FILES`] of the rest of the run: one where none
/// does, since a run needs a thread.
fn allowed(limit: u64) -> NonZeroUsize {
    let threads = usize::try_from(limit.saturating_sub(RESERVED_FILES) / FILES_PER_THREAD)
        .unwrap_or(usize::MAX);
    NonZeroUsize::new(threads).unwrap_or(NonZeroUsize::MIN)
}

/// Returns the count of threads `value`, the value of `WIKI_THREADS`, names:
/// the default where it is unset.
///
/// # Errors
///
/// Returns [`ThreadsError::Invalid`] for a value that is not a positive
/// integer up to [`MAX_THREADS`] written in ASCII digits alone.
fn threads(value: Option<&OsStr>) -> Result<NonZeroUsize, ThreadsError> {
    let Some(value) = value else {
        return Ok(DEFAULT_THREADS);
    };
    // NOTE: `usize`'s parser takes a leading `+`, which no count is written
    // with.
    value
        .to_str()
        .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .filter(|threads: &NonZeroUsize| threads.get() <= MAX_THREADS)
        .ok_or_else(|| ThreadsError::Invalid {
            value: value.to_string_lossy().into_owned(),
        })
}

/// The failure to build the engine's thread pool.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ThreadsError {
    /// `WIKI_THREADS` holds no positive integer up to [`MAX_THREADS`].
    #[error("WIKI_THREADS must be a positive integer up to {MAX_THREADS}, not {value:?}")]
    Invalid {
        /// The value, each byte that is no UTF-8 written as U+FFFD.
        value: String,
    },
    /// The threads could not be started.
    #[error("cannot start {threads} threads")]
    Pool {
        /// How many were asked for.
        threads: NonZeroUsize,
        /// Why they could not be.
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
