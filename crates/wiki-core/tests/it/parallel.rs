//! Stopping work on a busy thread pool.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use wiki_core::Context;
use wiki_core::Interrupted;
use wiki_core::parallel;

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
