//! The one parallel shape of the engine: an order-preserving map over an
//! indexed list, on the ambient thread pool.
//!
//! A worker returns what it found, the notices among it, and never prints
//! or writes state another worker reads; the caller then takes the answers
//! in the list's order, so what a run emits never turns on how the work was
//! scheduled. The binary sizes the pool, and this crate builds none.

use rayon::iter::IndexedParallelIterator;
use rayon::iter::IntoParallelIterator;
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
pub fn map<I, U, E>(
    items: I,
    context: Context<'_>,
    work: impl Fn(I::Item) -> Result<U, E> + Sync,
) -> Result<Vec<U>, E>
where
    I: IntoParallelIterator,
    I::Iter: IndexedParallelIterator,
    U: Send,
    E: From<Interrupted> + Send,
{
    // NOTE: Collecting directly into a Result would report whichever
    // error a thread reached first. Keep input order until the final pass.
    map_with_scratch(items, context, || (), |(), item| work(item))
        .into_iter()
        .collect()
}

/// Applies `work` as [`map`] does, with scratch space local to each worker.
/// Keeps each result in input order, including an interruption for each
/// item passed by, so the caller can collect notices before the first error.
pub(crate) fn map_with_scratch<I, S, U, E>(
    items: I,
    context: Context<'_>,
    init: impl Fn() -> S + Sync + Send,
    work: impl Fn(&mut S, I::Item) -> Result<U, E> + Sync,
) -> Vec<Result<U, E>>
where
    I: IntoParallelIterator,
    I::Iter: IndexedParallelIterator,
    U: Send,
    E: From<Interrupted> + Send,
{
    items
        .into_par_iter()
        .map_init(init, |scratch, item| {
            context.check_interrupt()?;
            work(scratch, item)
        })
        .collect()
}
