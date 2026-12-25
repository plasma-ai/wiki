//! Parallel work on the caller's thread pool.
//!
//! Workers return data and notices. Only the caller publishes results,
//! in input order, so scheduling cannot change what a command reports.

use rayon::iter::IndexedParallelIterator;
use rayon::iter::IntoParallelIterator;
use rayon::iter::ParallelIterator as _;

use crate::context::Context;
use crate::context::Interrupted;

/// Maps items in parallel and checks for cancellation before each item.
///
/// # Errors
///
/// Returns the first error in input order. An item skipped on cancellation
/// contributes `E::from(Interrupted)` at its original position.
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

/// Gives workers local scratch space. Keep every result in input order
/// so the caller can collect notices up to the first error.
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
