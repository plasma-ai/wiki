//! One Git ignore probe for the entire wiki, shared across scoped walks.

use std::collections::HashSet;
use std::os::unix::ffi::OsStrExt as _;
use std::str;
use std::sync::Arc;

use crate::context::Context;
use crate::context::Interrupted;
use crate::git;
use crate::git::IgnoreProbe;
use crate::notice::Notice;
use crate::run::Run;
use crate::walk;
use crate::walk::INDEX;
use crate::walk::Listed;
use crate::walk::Listing;
use crate::walk::PatternSource;
use crate::walk::WalkError;

/// Initial space for the NUL-delimited paths sent to Git. The buffer grows
/// to fit the whole tree so the probe needs only one child process.
const INITIAL_PAYLOAD_BYTES: usize = 64 * 1024;

impl Listing<'_> {
    /// Shares an earlier probe's paths without asking Git again.
    pub(crate) fn with_fence(mut self, fence: Arc<HashSet<Vec<u8>>>) -> Self {
        self.fence = Some(fence);
        self
    }

    pub(crate) fn drawn_fence(&self) -> Option<Arc<HashSet<Vec<u8>>>> {
        self.fence.clone()
    }

    /// Tracks use separately from creation so callers sharing the probe
    /// can report a warning at the first affected path.
    pub(crate) fn fence_asked(&self) -> bool {
        self.fence_asked
    }

    /// Returns Git's ignored paths as raw bytes relative to the wiki root.
    ///
    /// The fence is empty outside a repository, when Git cannot tell what
    /// it ignores, or when the rules ignore the entire wiki. A direct
    /// request for the fence does not load the exclude settings.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::Input`] for an unsafe ignore file,
    /// [`WalkError::Git`] if Git cannot run, or [`WalkError::Interrupted`]
    /// on cancellation.
    pub fn fence(&mut self, context: Context<'_>) -> Run<&HashSet<Vec<u8>>, WalkError> {
        Run::collect(|notices| self.probe(context, notices))
    }

    /// Returns whether Git ignores both the wiki root and its index.
    ///
    /// This uses the same probe as [`Self::fence`] and appends any warning
    /// to `notices`. A listing seeded with only another listing's ignored
    /// paths returns `false` because those paths omit the root.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::Settings`] for invalid exclude settings and
    /// the errors of [`Self::fence`].
    pub fn ignores_wiki(
        &mut self,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<bool, WalkError> {
        // Lint can ask before the first entry loads the patterns that
        // keep excluded trees out of the probe.
        self.exclusions()?;
        self.probe(context, notices)?;
        Ok(self.ignored)
    }

    pub(crate) fn is_gitignored(
        &mut self,
        relative: &[u8],
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<bool, WalkError> {
        let fence = self.probe(context, notices)?;
        let mut candidate = relative;
        while !candidate.is_empty() {
            if fence.contains(candidate) {
                return Ok(true);
            }
            candidate = walk::parent(candidate);
        }
        Ok(false)
    }

    fn probe(
        &mut self,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<&HashSet<Vec<u8>>, WalkError> {
        self.fence_asked = true;
        if self.fence.is_none() {
            let payload = self.candidates(context)?;
            let probe = git::gitignore_matches(self.git, &self.root, payload, context)?;
            if probe == IgnoreProbe::Unavailable && !self.warned {
                notices.push(Notice::GitFenceUnavailable);
                self.warned = true;
            }
            self.ignored = probe.ignores_wiki();
            self.fence = Some(Arc::new(probe.into_fence()));
        }
        Ok(self.fence.as_deref().expect("the probe filled the fence"))
    }

    /// Skips unreadable folders and trees excluded by patterns already
    /// loaded. Include symlinks but never their children, since Git rejects
    /// the whole batch if any path crosses a symlink.
    fn candidates(&mut self, context: Context<'_>) -> Result<Vec<u8>, Interrupted> {
        let patterns = self.patterns;
        let mut payload = Vec::with_capacity(INITIAL_PAYLOAD_BYTES);
        // The root and its index distinguish an ignored wiki from ignored
        // files within the wiki.
        git::push_candidate(&mut payload, b"", b".");
        git::push_candidate(&mut payload, b"", INDEX.as_bytes());
        let mut stack = vec![Vec::new()];
        while let Some(folder) = stack.pop() {
            context.check_interrupt()?;
            let Listed::Entries(entries) = self.list(&folder) else {
                continue;
            };
            for entry in entries.iter() {
                let name = entry.name.as_bytes();
                if name.starts_with(b".") {
                    continue;
                }
                if entry.kind.is_some_and(|kind| kind.is_dir()) {
                    let child = walk::joined(&folder, name);
                    if let PatternSource::Patterns(exclusions) = patterns
                        && let Ok(path) = str::from_utf8(&child)
                        && exclusions.excluded_by(path).is_some()
                    {
                        continue;
                    }
                    stack.push(child);
                }
                git::push_candidate(&mut payload, &folder, name);
            }
        }
        Ok(payload)
    }
}
