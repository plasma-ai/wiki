//! The store of the patterns built for a key.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use wiki_pytext::re::Pattern;

/// How many patterns a store keeps at most. A wiki's blocks hold a few dozen
/// keys, and a pattern built for a key holds 30 to 50 KB once it has run.
const CAPACITY: usize = 64;

/// The patterns one function has built, by the key each was built for.
///
/// Every thread shares it. A store that is full is emptied before it keeps
/// the next pattern, so a run over more keys than it holds builds some
/// again, and no run keeps more than [`CAPACITY`].
#[derive(Debug)]
pub(crate) struct Store {
    built: Mutex<BTreeMap<String, Arc<Pattern>>>,
}

impl Store {
    /// Returns an empty store.
    pub(crate) const fn new() -> Self {
        Self {
            built: Mutex::new(BTreeMap::new()),
        }
    }

    /// Returns the pattern kept for `key`, or the one `build` returns, which
    /// the store then keeps.
    pub(crate) fn get(&self, key: &str, build: impl FnOnce() -> Pattern) -> Arc<Pattern> {
        if let Some(pattern) = self.lock().get(key) {
            return Arc::clone(pattern);
        }
        // NOTE: The pattern is built with the lock released, so a thread that
        // asks for another key does not wait for it. Two threads that ask for
        // the same new key may both build it, and the first one kept is
        // returned to both.
        let pattern = Arc::new(build());
        let mut built = self.lock();
        if let Some(kept) = built.get(key) {
            return Arc::clone(kept);
        }
        if built.len() >= CAPACITY {
            built.clear();
        }
        built.insert(key.to_owned(), Arc::clone(&pattern));
        pattern
    }

    /// Locks the map. A thread that panics while it holds the lock leaves the
    /// map whole, since the lock is never held while a pattern is built.
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Arc<Pattern>>> {
        self.built.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use wiki_pytext::re::Flags;
    use wiki_pytext::re::Pattern;

    use super::CAPACITY;
    use super::Store;

    /// Checks that a key another thread keeps while this one builds its
    /// pattern is returned to both, and leaves a store one short of full as
    /// it is: the thread that builds second finds the key kept and empties
    /// nothing.
    #[test]
    fn a_key_kept_while_another_builds_it_is_returned_to_both() {
        let built = || Pattern::new("a", Flags::default()).expect("the pattern compiles");
        let store = Store::new();
        let kept: Vec<Arc<Pattern>> = (1..CAPACITY)
            .map(|number| store.get(&format!("k{number}"), built))
            .collect();
        let mut first = None;
        let second = store.get("k0", || {
            first = Some(store.get("k0", built));
            built()
        });
        assert!(first.is_some_and(|first| Arc::ptr_eq(&first, &second)));
        for (number, pattern) in (1..CAPACITY).zip(&kept) {
            assert!(Arc::ptr_eq(
                pattern,
                &store.get(&format!("k{number}"), built)
            ));
        }
    }
}
