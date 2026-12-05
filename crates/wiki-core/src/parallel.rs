//! The one parallel shape of the engine: an order-preserving map over an
//! indexed list, on the ambient thread pool.
//!
//! A worker returns what it found, the notices among it, and never prints
//! or writes state another worker reads; the caller then takes the answers
//! in the list's order, so what a run emits never turns on how the work was
//! scheduled. The binary sizes the pool, and this crate builds none.

use rayon::iter::IntoParallelRefIterator as _;
use rayon::iter::ParallelIterator as _;

use crate::context::Context;
use crate::context::Interrupted;

/// Applies `work` to each item of `items` on the ambient pool, and returns
/// the answers in the order of `items`.
///
/// Each call first checks `context`, so once the run is asked to stop, the
/// items not yet begun are passed by.
///
/// # Errors
///
/// Returns the error of the first item in the order of `items` whose work
/// failed, an item passed by on an interrupt among them as
/// `E::from(Interrupted)`, so which error a run reports never turns on which
/// thread reached its item first.
pub fn map<T, U, E>(
    items: &[T],
    context: Context<'_>,
    work: impl Fn(&T) -> Result<U, E> + Sync,
) -> Result<Vec<U>, E>
where
    T: Sync,
    U: Send,
    E: From<Interrupted> + Send,
{
    // NOTE: A parallel iterator collected into a `Result` stops at whichever
    // error a thread meets first, so each answer is kept, and the first error
    // in the list's order is taken from them after.
    let answers: Vec<Result<U, E>> = items
        .par_iter()
        .map(|item| {
            context.check_interrupt()?;
            work(item)
        })
        .collect();
    answers.into_iter().collect()
}
