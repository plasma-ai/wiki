//! Tests for cancellation and worker failures in parallel operations.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use wiki_core::Context;
use wiki_core::Interrupted;
use wiki_core::parallel;

use crate::support;
use crate::support::TestResult;

/// Checks that cancellation during one item prevents the next item from starting.
#[test]
fn cancellation_skips_pending_work() -> TestResult {
    // A single worker leaves the second item pending when the first asks to stop.
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
    let stopped = AtomicBool::new(false);
    let result = pool.install(|| {
        parallel::map([(), ()], Context::new(&stopped), |()| {
            assert!(
                !stopped.swap(true, Ordering::AcqRel),
                "started another item"
            );
            Ok::<_, Interrupted>(())
        })
    });
    assert!(stopped.load(Ordering::Acquire));
    assert_eq!(result, Err(Interrupted));
    Ok(())
}

/// Checks that a worker panic reaches the caller.
#[test]
#[should_panic(expected = "worker failed")]
fn a_worker_panic_unwinds_the_call() {
    let _ = parallel::map([0, 1], support::running(), |item| {
        assert_ne!(item, 1, "worker failed");
        Ok::<_, Interrupted>(item)
    });
}
