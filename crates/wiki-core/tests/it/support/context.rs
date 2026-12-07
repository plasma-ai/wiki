//! The context of a run that no test stops.

use std::sync::atomic::AtomicBool;

use wiki_core::Context;

/// The flag of a run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Returns the context of a run that is never asked to stop.
pub(crate) fn running() -> Context<'static> {
    Context::new(&RUNNING)
}
