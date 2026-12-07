//! The size of the engine's thread pool: `WIKI_THREADS`, or the default.

use std::ffi::OsStr;
use std::num::NonZeroUsize;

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

/// Builds the pool every parallel stage of the engine runs on, of the size
/// `config`'s `WIKI_THREADS` names, or of [`DEFAULT_THREADS`].
///
/// It is called once, as a command starts: the pool is the process's, and
/// the engine runs on it without naming it.
///
/// # Errors
///
/// Returns [`ThreadsError::Invalid`] for a value that is no positive
/// integer up to [`MAX_THREADS`], and [`ThreadsError::Pool`] where the
/// threads cannot be started.
pub(crate) fn build_pool(config: &Config) -> Result<(), ThreadsError> {
    let threads = threads(config.threads.as_deref())?;
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads.get())
        .build_global()
        .map_err(|source| ThreadsError::Pool { threads, source })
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
        source: rayon::ThreadPoolBuildError,
    },
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt as _;

    use super::*;

    /// One value of `WIKI_THREADS`, and the count it names.
    struct Case {
        /// The value, or `None` where the variable is unset.
        value: Option<&'static str>,
        /// The count, or `None` where the value is refused.
        expected: Option<usize>,
    }

    /// Checks the counts `WIKI_THREADS` names: a positive integer up to
    /// [`MAX_THREADS`] in ASCII digits, or the default where it is unset.
    #[test]
    fn a_count_is_a_positive_integer() {
        let cases = [
            Case {
                value: None,
                expected: Some(8),
            },
            Case {
                value: Some("1"),
                expected: Some(1),
            },
            Case {
                value: Some("16"),
                expected: Some(16),
            },
            Case {
                value: Some("007"),
                expected: Some(7),
            },
            Case {
                value: Some("256"),
                expected: Some(256),
            },
            Case {
                value: Some("0"),
                expected: None,
            },
            Case {
                value: Some("257"),
                expected: None,
            },
            Case {
                value: Some("-1"),
                expected: None,
            },
            Case {
                value: Some("+4"),
                expected: None,
            },
            Case {
                value: Some(" 4"),
                expected: None,
            },
            Case {
                value: Some("four"),
                expected: None,
            },
            Case {
                value: Some("4.0"),
                expected: None,
            },
            Case {
                value: Some("99999999999999999999999"),
                expected: None,
            },
        ];
        let wrong: Vec<_> = cases
            .iter()
            .filter_map(|case| {
                let counted = threads(case.value.map(OsStr::new))
                    .ok()
                    .map(NonZeroUsize::get);
                (counted != case.expected).then_some((case.value, counted))
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// Checks that a refusal names the value, a byte that is no UTF-8 among
    /// it.
    #[test]
    fn a_refusal_names_the_value() {
        let value = OsString::from_vec(b"4\xff".to_vec());
        let refused = threads(Some(&value)).map_err(|error| error.to_string());
        assert_eq!(
            refused,
            Err("WIKI_THREADS must be a positive integer up to 256, not \"4\u{fffd}\"".to_owned())
        );
    }
}
