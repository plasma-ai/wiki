//! A performance baseline for walking a wiki and parsing its searchable files.

use std::path::Path;

use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::exclusion::Exclusions;
use crate::git::Git;
use crate::parallel;
use crate::read;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::timing::Stage;
use crate::walk::Listing;
use crate::walk::PatternSource;
use crate::walk::WalkError;

/// Counts from a baseline walk and read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Floor {
    /// Folders reached by the walk.
    pub folders: usize,
    /// Indexes and pages, including unreadable files.
    pub files: usize,
    /// Files that open with a frontmatter block.
    pub blocks: usize,
    /// Files that could not be read as text.
    pub unread: usize,
}

/// The failure of [`floor`].
#[derive(Debug, thiserror::Error)]
pub enum FloorError {
    /// The walk failed.
    #[error(transparent)]
    Walk(WalkError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(FloorError, WalkError, Walk);

/// Walks `scope` under `root` and parses searchable files in parallel.
///
/// [`Listing::walk`] applies exclusions and git checks under the resolved
/// root. [`Tree::search_files`](crate::walk::Tree::search_files) selects files.
/// Each worker discards the file text after [`wiki_format::parse_page`].
/// Missing or undecodable files count as unread. Timings record the walk and
/// the reads separately.
///
/// # Errors
///
/// Returns [`FloorError::Walk`] on a failed walk or [`FloorError::Interrupted`]
/// on cancellation. Walk notices stay in the [`Run`].
pub fn floor(
    root: &Path,
    scope: &RelativePath,
    exclusions: &Exclusions,
    git: &Git,
    context: Context<'_>,
) -> Run<Floor, FloorError> {
    Run::collect(|notices| {
        let mut listing =
            Listing::new(root.to_path_buf(), PatternSource::Patterns(exclusions), git);
        let tree = context
            .time(|| Stage::Walk, || listing.walk(scope, context))
            .into_result(notices)?;
        let folders = tree.folders.len();
        let files = tree.search_files(false);
        let reads = context.time(
            || Stage::Read,
            || {
                parallel::map(&files, context, |relative| {
                    Ok::<_, Interrupted>(read_page(root, relative))
                })
            },
        )?;
        let mut counts = Floor {
            folders,
            files: reads.len(),
            blocks: 0,
            unread: 0,
        };
        for page in reads {
            match page {
                Page::WithBlock => counts.blocks += 1,
                Page::Bare => {}
                Page::Unread => counts.unread += 1,
            }
        }
        Ok(counts)
    })
}

enum Page {
    WithBlock,
    Bare,
    Unread,
}

fn read_page(root: &Path, path: &RelativePath) -> Page {
    match read::read_text(root, path) {
        Ok(text) if wiki_format::parse_page(&text).0.is_some() => Page::WithBlock,
        Ok(_) => Page::Bare,
        Err(_) => Page::Unread,
    }
}
