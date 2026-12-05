//! Tests for the engine's one parallel shape, the order-preserving map.
//!
//! Each map runs inside a pool of the test's own, of one thread or of four,
//! since the map runs on whichever pool it is called from.

use std::panic;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use wiki_core::Context;
use wiki_core::Interrupted;
use wiki_core::parallel;

use crate::support::TestResult;

/// The flag of a run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The failure of a test's work on one item.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    /// The work failed on the item.
    Item(usize),
    /// The run was asked to stop.
    Interrupted,
}

impl From<Interrupted> for Failure {
    fn from(_: Interrupted) -> Self {
        Self::Interrupted
    }
}

/// Runs `work` inside a pool of `threads` threads of its own.
fn on_threads<T: Send>(threads: usize, work: impl FnOnce() -> T + Send) -> TestResult<T> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    Ok(pool.install(work))
}

/// Checks that the answers come in the order of the items, whatever the
/// size of the pool and however long each item takes.
#[test]
fn the_answers_keep_the_order_of_the_items() -> TestResult {
    let items: Vec<usize> = (0..1_000).collect();
    for threads in [1, 4] {
        let answers = on_threads(threads, || {
            parallel::map(&items, Context::new(&RUNNING), |&item| {
                // Items take unlike times, so they end out of their order.
                thread::sleep(Duration::from_micros(u64::try_from(item % 7)? * 50));
                Ok::<_, anyhow::Error>(item)
            })
        })?;
        assert_eq!(answers?, items, "on {threads} threads");
    }
    Ok(())
}

/// Checks that of several items whose work fails, the map reports the first
/// in the order of the items, whichever a thread reached first.
#[test]
fn the_error_is_the_first_in_the_order_of_the_items() -> TestResult {
    let items: Vec<usize> = (0..1_000).collect();
    for threads in [1, 4] {
        let answers = on_threads(threads, || {
            parallel::map(&items, Context::new(&RUNNING), |&item| {
                if item % 250 == 249 {
                    Err(Failure::Item(item))
                } else {
                    Ok(item)
                }
            })
        })?;
        assert_eq!(answers, Err(Failure::Item(249)), "on {threads} threads");
    }
    Ok(())
}

/// Checks that once the run is asked to stop, the map passes the items not
/// yet begun by and returns the interrupt.
#[test]
fn a_run_asked_to_stop_ends_the_map() -> TestResult {
    let stopped = AtomicBool::new(false);
    let worked = AtomicUsize::new(0);
    let items: Vec<usize> = (0..100).collect();
    let answers = on_threads(1, || {
        parallel::map(&items, Context::new(&stopped), |&item| {
            worked.fetch_add(1, Ordering::Relaxed);
            if item == 9 {
                stopped.store(true, Ordering::Release);
            }
            Ok::<_, Failure>(item)
        })
    })?;
    assert_eq!(answers, Err(Failure::Interrupted));
    assert_eq!(worked.load(Ordering::Relaxed), 10);
    Ok(())
}

/// Checks that a panic in the work on one item unwinds out of the map to its
/// caller, as it would from a loop.
#[test]
fn a_panic_in_the_work_unwinds_to_the_caller() -> TestResult {
    let items: Vec<usize> = (0..100).collect();
    for threads in [1, 4] {
        let caught = on_threads(threads, || {
            panic::catch_unwind(AssertUnwindSafe(|| {
                parallel::map(&items, Context::new(&RUNNING), |&item| {
                    assert_ne!(item, 42, "a panic the test raises");
                    Ok::<_, Failure>(item)
                })
            }))
        })?;
        assert!(caught.is_err(), "on {threads} threads");
    }
    Ok(())
}
