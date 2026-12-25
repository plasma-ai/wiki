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
    use wiki_pytext::re::Flags;

    use super::*;

    /// Checks that competing builds share the last slot and the store stays bounded.
    #[test]
    fn competing_builds_use_one_slot() {
        let store = Store::new();
        let compile = |text| Pattern::new(text, Flags::default()).expect("literal pattern");
        let keys: Vec<_> = (1..=CAPACITY)
            .map(|number| format!("key{number}"))
            .collect();
        let (last, others) = keys.split_last().expect("nonempty store");
        for key in others {
            store.get(key, || compile("existing"));
        }
        // Complete a competing build while the first caller is still compiling.
        let result = store.get(last, || {
            store.get(last, || compile("winner"));
            compile("late")
        });
        assert!(result.fullmatch("winner").is_some());
        let rebuilt = || {
            keys.iter().any(|key| {
                store
                    .get(key, || compile("rebuilt"))
                    .fullmatch("rebuilt")
                    .is_some()
            })
        };
        assert!(!rebuilt());
        store.get("extra", || compile("overflow"));
        assert!(rebuilt());
    }
}
