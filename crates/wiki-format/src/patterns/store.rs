//! Shared caches for patterns built from frontmatter keys.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use wiki_pytext::re::Pattern;

/// A wiki typically uses a few dozen keys. Each compiled pattern uses
/// 30 to 50 KB after its first use.
const CAPACITY: usize = 64;

/// One pattern builder's cache. The first miss at capacity clears the cache.
#[derive(Debug)]
pub(super) struct Store {
    built: Mutex<BTreeMap<String, Arc<Pattern>>>,
}

impl Store {
    pub(super) const fn new() -> Self {
        Self {
            built: Mutex::new(BTreeMap::new()),
        }
    }

    pub(super) fn get(&self, key: &str, build: impl FnOnce() -> Pattern) -> Arc<Pattern> {
        if let Some(pattern) = self.lock().get(key) {
            return Arc::clone(pattern);
        }
        // Compile outside the lock so other keys remain available. A competing
        // build can win the same key, so check again before evicting anything.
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

    /// Only complete patterns reach the map, even if a builder panics.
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
