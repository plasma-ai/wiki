//! The floor of a run: the walk of a wiki's tree, and a read and a split of
//! every file a search reads, which every command but `read` pays before any
//! work of its own.
//!
//! It is what the engine's own work is measured against, on trees of any
//! size, so it runs the paths a command runs: the walk with its fence, and
//! the reads in parallel through [`parallel::map`].

use std::path::Path;

use crate::context::Context;
use crate::context::Interrupted;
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

/// What the floor found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Floor {
    /// The folders the walk reaches.
    pub folders: usize,
    /// The files a search reads: each folder's index and its pages.
    pub files: usize,
    /// Those of the files read that open with a frontmatter block.
    pub blocks: usize,
    /// Those of the files that cannot be read as text.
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

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for FloorError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

/// What the read of one file found.
enum Read {
    /// Its text opens with a frontmatter block.
    Block,
    /// Its text has no block.
    Bare,
    /// It cannot be read as text.
    Unread,
}

/// Walks the wiki at `root`, a resolved path, under `exclusions` from the
/// folder `scope`, as [`Listing::walk`] does, and reads and splits each file
/// a search reads there ([`Tree::search_files`](crate::walk::Tree::search_files)) with
/// [`wiki_format::parse_page`], on the ambient pool.
///
/// A file that is gone or does not decode counts as unread, and its text is
/// dropped once it is split, so the floor holds no file's text past its
/// read. Where `context` records timings, the walk and the reads are each a
/// stage.
///
/// # Errors
///
/// Returns the errors of the walk, and [`FloorError::Interrupted`] where
/// `context` asks the run to stop. The notices of the walk stay in the
/// [`Run`].
pub fn floor(
    root: &Path,
    scope: &RelativePath,
    exclusions: &Exclusions,
    git: &Git,
    context: Context<'_>,
) -> Run<Floor, FloorError> {
    let mut listing = Listing::new(root.to_path_buf(), PatternSource::Patterns(exclusions), git);
    let Run { result, notices } = context.time(|| Stage::Walk, || listing.walk(scope, context));
    let result = result.map_err(FloorError::from).and_then(|tree| {
        let folders = tree.folders.len();
        let files = tree.search_files(false);
        let reads = context.time(
            || Stage::Read,
            || {
                parallel::map(&files, context, |relative| {
                    Ok::<_, FloorError>(match read::read_text(root, relative) {
                        Ok(text) if wiki_format::parse_page(&text).0.is_some() => Read::Block,
                        Ok(_) => Read::Bare,
                        Err(_) => Read::Unread,
                    })
                })
            },
        )?;
        Ok(Floor {
            folders,
            files: files.len(),
            blocks: reads
                .iter()
                .filter(|read| matches!(read, Read::Block))
                .count(),
            unread: reads
                .iter()
                .filter(|read| matches!(read, Read::Unread))
                .count(),
        })
    });
    Run { result, notices }
}
