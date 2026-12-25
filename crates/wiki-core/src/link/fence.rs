//! Shared Git ignore checks and ordered notices from parallel link checks.

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use crate::git::Git;
use crate::notice::Notice;
use crate::walk::Listing;
use crate::walk::PatternSource;
use crate::walk::WalkError;

/// A wiki's Git ignore rules, shared by all link checks in a run.
#[derive(Debug, Default)]
pub struct SharedFence {
    owner: FenceOwner,
    cached: Mutex<Option<CachedFence>>,
}

impl SharedFence {
    /// Reuses the host listing's fence if the walk already queried Git.
    pub fn of(listing: &Listing<'_>) -> Self {
        // The walk already reported any failure to read the ignore rules.
        let cached = listing.drawn_fence().map(|paths| CachedFence {
            paths,
            report_unavailable: false,
        });
        Self {
            owner: FenceOwner::Host,
            cached: Mutex::new(cached),
        }
    }

    pub(super) fn guest(folder: &Path) -> Self {
        Self {
            owner: FenceOwner::Guest(folder.to_path_buf()),
            cached: Mutex::default(),
        }
    }

    /// Runs a check with a fresh listing and this wiki's shared fence.
    ///
    /// # Errors
    ///
    /// Propagates errors from `check` and keeps any earlier Git warning.
    pub(crate) fn ask<T>(
        &self,
        root: &Path,
        patterns: PatternSource<'_>,
        git: &Git,
        noticed: &mut Noticed,
        check: impl FnOnce(&mut Listing<'_>, &mut Vec<Notice>) -> Result<T, WalkError>,
    ) -> Result<T, WalkError> {
        let mut listing = Listing::new(root.to_path_buf(), patterns, git);
        let mut notices = Vec::new();
        let mut cached = self
            .cached
            .lock()
            .expect("fence lock should not be poisoned");
        let (result, report_unavailable) = if let Some(fence) = cached.as_ref() {
            listing = listing.with_fence(fence.paths.clone());
            let report_unavailable = fence.report_unavailable;
            drop(cached);
            (check(&mut listing, &mut notices), report_unavailable)
        } else {
            // NOTE: Only one check may query Git. While holding this lock,
            // never wait on the worker pool. The thread could run another
            // check that tries to acquire the same lock.
            let result = check(&mut listing, &mut notices);
            // Link checks can only emit GitFenceUnavailable. A check may
            // finish without needing Git, leaving the fence uninitialized.
            let report_unavailable = !notices.is_empty();
            *cached = listing.drawn_fence().map(|paths| CachedFence {
                paths,
                report_unavailable,
            });
            (result, report_unavailable)
        };
        if report_unavailable && listing.fence_asked() {
            noticed.entries.push(Entry::Unavailable(self.owner.clone()));
        }
        result
    }
}

#[derive(Debug)]
struct CachedFence {
    paths: Arc<HashSet<Vec<u8>>>,
    report_unavailable: bool,
}

/// The wiki whose ignore rules a link check consulted.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum FenceOwner {
    /// The wiki being checked.
    #[default]
    Host,
    /// The guest's folder as reached by the link. Two paths to the same
    /// root count as separate guests.
    Guest(PathBuf),
}

/// Notices from a link check, in reading order.
///
/// Workers can finish out of order. Each records every use of an unavailable
/// fence so [`Self::place`] can report the first use in the wiki's order.
#[derive(Debug, Default)]
pub struct Noticed {
    entries: Vec<Entry>,
}

impl Noticed {
    /// Adds a notice at the current position.
    pub fn push(&mut self, notice: Notice) {
        self.entries.push(Entry::Notice(notice));
    }

    /// Appends the notices from another check.
    pub fn append(&mut self, other: Self) {
        self.entries.extend(other.entries);
    }

    /// Returns the notices, reporting each unavailable fence only once.
    ///
    /// Call this in file order with the same `placed` set for the whole run.
    pub fn place(self, placed: &mut HashSet<FenceOwner>) -> Vec<Notice> {
        self.entries
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Notice(notice) => Some(notice),
                Entry::Unavailable(owner) => {
                    placed.insert(owner).then_some(Notice::GitFenceUnavailable)
                }
            })
            .collect()
    }
}

#[derive(Debug)]
enum Entry {
    Notice(Notice),
    Unavailable(FenceOwner),
}
