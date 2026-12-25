//! Word counts for Markdown files, cached by path as spelled on disk.
//!
//! A survey records each file's signature before workers read stale files.
//! Keeping that signature lets the next run detect edits during the read. The
//! cache lives beside the 1.x `word_counts.json`, which stays untouched.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::fs::Metadata;
use std::io;
use std::path::Path;

use serde::Deserialize;
use serde::Serialize;

use crate::cache::Signature;
use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::parallel;
use crate::read;
use crate::read::ReadBuffer;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::timing::Stage;
use crate::walk;
use crate::walk::INDEX;
use crate::walk::IndexChecks;
use crate::walk::Listing;
use crate::walk::Tree;
use crate::walk::WalkError;

/// The cache directory relative to the wiki root.
pub const CACHE: &str = ".wiki/cache";

/// The word count file in the cache directory.
pub const COUNTS: &str = "word_counts.v2.json";

/// The cache directory's `.gitignore` excludes all its contents.
pub(crate) const GITIGNORE: &str = "*\n";

/// The word count of each Markdown file by its path as the walk spells it.
pub type Counts = HashMap<String, u64>;

/// A failure while refreshing word counts.
#[derive(Debug, thiserror::Error)]
pub enum CountsError {
    /// The walk failed while listing a folder or checking an index.
    #[error(transparent)]
    Walk(WalkError),
    /// A file needing a recount is present but unreadable.
    #[error(transparent)]
    Read(ReadError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// Returns word counts for the entire wiki and refreshes the cache.
///
/// Rechecks the paths in a completed whole-wiki walk with [`survey_walk`],
/// or starts a fresh [`survey`] if `walked` is absent. A symlink at the root
/// gives an empty result and leaves the cache untouched.
///
/// # Errors
///
/// Returns the errors of [`survey`] and [`count`], or
/// [`CountsError::Interrupted`] when the run is asked to stop. A failed cache
/// write leaves the counts usable. The [`Run`] retains notices from the walk.
pub fn load_counts(
    listing: &mut Listing<'_>,
    walked: Option<&Tree>,
    context: Context<'_>,
) -> Run<Counts, CountsError> {
    Run::collect(|notices| {
        let root = listing.root().to_path_buf();
        if root.is_symlink() {
            return Ok(Counts::new());
        }
        let cache = read_cache(&root);
        let surveyed = context.time(
            || Stage::Walk,
            || match walked {
                Some(tree) => survey_walk(&root, tree, context),
                None => survey(listing, context).into_result(notices),
            },
        )?;
        let counted = context.time(|| Stage::Read, || count(&root, surveyed, cache, context))?;
        context.time(|| Stage::Output, || store(&root, &counted, context))?;
        Ok(counted.counts)
    })
}

/// Cached signatures and word counts, ordered by path for writing.
#[derive(Debug, Default)]
pub struct Cache {
    entries: BTreeMap<String, CachedEntry>,
}

impl Cache {
    fn write(&self, root: &Path, context: Context<'_>) -> Result<(), WriteAtomicError> {
        let folder = root.join(CACHE);
        fs::create_dir_all(&folder).map_err(|error| WriteAtomicError::Os {
            path: folder.clone(),
            error,
        })?;
        let gitignore = folder.join(".gitignore");
        if !gitignore.exists() {
            filesystem::write_atomic(&gitignore, GITIGNORE.as_bytes(), context)?;
        }
        let mut bytes = serde_json::to_vec(&self.entries)
            .expect("string keys and integer fields should serialize to JSON");
        bytes.push(b'\n');
        filesystem::write_atomic(&folder.join(COUNTS), &bytes, context)
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CachedEntry {
    signature: Signature,
    words: u64,
}

/// Reads the word count cache, treating unreadable or damaged data as empty.
///
/// The reader checks the open handle without waiting, so even a FIFO
/// swapped in at the cache path cannot block the run.
pub fn read_cache(root: &Path) -> Cache {
    let Ok(bytes) = read::read_regular(root, &Path::new(CACHE).join(COUNTS)) else {
        return Cache::default();
    };
    Cache {
        entries: serde_json::from_slice(&bytes).unwrap_or_default(),
    }
}

/// The Markdown files reached before the walk finished or failed.
#[derive(Debug)]
pub struct Survey {
    /// Files in walk order, each folder's index before its pages.
    pub files: Vec<Surveyed>,
    /// A walk failure to report after counting the files that preceded it.
    pub stopped: Option<WalkError>,
}

/// Walks the wiki from its root and collects each Markdown file's signature.
///
/// A failed listing stops the walk. [`Survey::stopped`] keeps the error so
/// a read failure in an earlier folder still takes precedence.
///
/// # Errors
///
/// Returns [`CountsError::Interrupted`] when the run is asked to stop.
/// The [`Run`] retains notices from the walk.
pub fn survey(listing: &mut Listing<'_>, context: Context<'_>) -> Run<Survey, CountsError> {
    Run::collect(|notices| {
        let root = listing.root().to_path_buf();
        let mut candidates = Candidates::default();
        let mut checks = IndexChecks::default();
        let mut stack = vec![RelativePath::root()];
        let stopped = loop {
            let Some(folder) = stack.pop() else {
                break checks.verify(listing, context).err();
            };
            let found = match checks.visit(listing, &folder, context).into_result(notices) {
                Ok(Some(found)) => found,
                Ok(None) => continue,
                Err(error) => break Some(error),
            };
            stack.extend(found.folders.into_iter().rev());
            candidates.push(&root, &found.path, found.files, Symlinks::Follow);
        };
        if let Some(WalkError::Interrupted(interrupted)) = stopped {
            return Err(interrupted.into());
        }
        candidates.survey(&root, stopped, context)
    })
}

/// Collects signatures after a write using the plan's whole-wiki walk.
///
/// The plan already checked the indexes. A symlink now in place of a page
/// or index belongs to another writer, so skip it without probing its target.
/// Skip folders that disappeared or became files or links, along with
/// their descendants.
///
/// # Errors
///
/// Returns [`CountsError::Interrupted`] when the run is asked to stop.
pub fn survey_walk(root: &Path, tree: &Tree, context: Context<'_>) -> Result<Survey, CountsError> {
    let mut candidates = Candidates::default();
    for folder in &tree.folders {
        context.check_interrupt()?;
        candidates.push(
            root,
            &folder.path,
            folder.files.iter().cloned(),
            Symlinks::Skip,
        );
    }
    candidates.survey(root, None, context)
}

/// Only a fresh walk probes linked indexes so the reader can report them.
enum Symlinks {
    Follow,
    Skip,
}

#[derive(Default)]
struct Candidates {
    files: Vec<(RelativePath, Symlinks)>,
    dropped: HashSet<String>,
}

impl Candidates {
    fn push(
        &mut self,
        root: &Path,
        folder: &RelativePath,
        files: impl IntoIterator<Item = RelativePath>,
        index_symlinks: Symlinks,
    ) {
        let path = folder.as_str();
        let plain = fs::symlink_metadata(root.join(path)).is_ok_and(|metadata| metadata.is_dir());
        if !plain
            || folder
                .parent()
                .is_some_and(|parent| self.dropped.contains(parent))
        {
            self.dropped.insert(path.to_owned());
            return;
        }

        // A write may have created an index since the walk.
        let index = RelativePath::walked(walk::index_path(path));
        self.files.push((index, index_symlinks));
        self.files.extend(
            files
                .into_iter()
                .filter(|file| walk::is_page(file.as_str()))
                .map(|file| (file, Symlinks::Skip)),
        );
    }

    fn survey(
        self,
        root: &Path,
        stopped: Option<WalkError>,
        context: Context<'_>,
    ) -> Result<Survey, CountsError> {
        let files = parallel::map(self.files, context, |(path, symlinks)| {
            let absolute = root.join(path.as_str());
            let metadata = match symlinks {
                Symlinks::Follow => fs::metadata(&absolute),
                Symlinks::Skip => fs::symlink_metadata(&absolute),
            };
            let Some(metadata) = metadata.ok().filter(Metadata::is_file) else {
                return Ok::<_, Interrupted>(None);
            };
            Ok(Some(Surveyed {
                path,
                signature: Signature::from_metadata(&metadata),
            }))
        })?;
        Ok(Survey {
            files: files.into_iter().flatten().collect(),
            stopped,
        })
    }
}

/// File counts and the updated cache ready for [`store`].
#[derive(Debug, Default)]
pub struct Counted {
    cache: Cache,
    counts: Counts,
    dirty: bool,
}

impl Counted {
    /// Returns each file's count by path.
    pub fn counts(&self) -> &Counts {
        &self.counts
    }
}

/// Reuses a count if the signature matches and the count fits in the file's
/// byte length. Otherwise counts the words in the body. Invalid UTF-8 gives
/// zero words and files that disappear before the read are omitted.
///
/// # Errors
///
/// Returns [`CountsError::Read`] for the first unreadable file in walk order,
/// [`CountsError::Walk`] for a deferred walk failure or
/// [`CountsError::Interrupted`] when the run is asked to stop.
pub fn count(
    root: &Path,
    survey: Survey,
    mut cache: Cache,
    context: Context<'_>,
) -> Result<Counted, CountsError> {
    let results = parallel::map_with_scratch(
        &survey.files,
        context,
        ReadBuffer::default,
        |buffer, file| file.count(root, &cache, buffer),
    );
    let mut dirty = false;
    let mut counts = Counts::with_capacity(survey.files.len());
    for (file, result) in survey.files.into_iter().zip(results) {
        let key = file.path.as_str();
        let words = match result? {
            WordCount::Cached(words) => words,
            WordCount::Read(words) => {
                dirty = true;
                cache.entries.insert(
                    key.to_owned(),
                    CachedEntry {
                        signature: file.signature,
                        words,
                    },
                );
                words
            }
            WordCount::Gone => continue,
        };
        counts.insert(key.to_owned(), words);
    }
    if let Some(stopped) = survey.stopped {
        return Err(CountsError::Walk(stopped));
    }
    // Every counted key now has an entry. Any others have left the tree.
    if cache.entries.len() != counts.len() {
        cache.entries.retain(|key, _| counts.contains_key(key));
        dirty = true;
    }
    Ok(Counted {
        cache,
        counts,
        dirty,
    })
}

/// A Markdown file with its signature before the read.
#[derive(Debug, Clone)]
pub struct Surveyed {
    /// The file's path relative to the wiki root.
    pub path: RelativePath,
    signature: Signature,
}

impl Surveyed {
    fn count(
        &self,
        root: &Path,
        cache: &Cache,
        buffer: &mut ReadBuffer,
    ) -> Result<WordCount, CountsError> {
        // A link to the original index has its signature. Let the reader
        // refuse it as it would with an empty cache.
        let path = Path::new(self.path.as_str());
        if let Some(entry) = cache.entries.get(self.path.as_str())
            && entry.signature == self.signature
            && entry.words <= self.signature.size
            && (!path.ends_with(INDEX) || !root.join(path).is_symlink())
        {
            return Ok(WordCount::Cached(entry.words));
        }
        match buffer.read_text(root, &self.path) {
            Ok(text) => Ok(WordCount::Read(
                u64::try_from(wiki_format::body_words(&text))
                    .expect("a count of words should fit 64 bits"),
            )),
            Err(ReadError::Decode { .. }) => Ok(WordCount::Read(0)),
            Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => {
                Ok(WordCount::Gone)
            }
            Err(error) => Err(CountsError::Read(error)),
        }
    }
}

enum WordCount {
    Cached(u64),
    Read(u64),
    Gone,
}

/// Replaces the cache if an entry changed, creating the directory and its
/// `.gitignore` as needed. A failed write only costs a recount next time.
///
/// # Errors
///
/// Returns [`Interrupted`] when the run is asked to stop before replacement.
pub fn store(root: &Path, counted: &Counted, context: Context<'_>) -> Result<(), Interrupted> {
    if !counted.dirty {
        return Ok(());
    }
    match counted.cache.write(root, context) {
        Err(WriteAtomicError::Interrupted(interrupted)) => Err(interrupted),
        Ok(())
        | Err(
            WriteAtomicError::Os { .. }
            | WriteAtomicError::Write { .. }
            | WriteAtomicError::Replace { .. },
        ) => Ok(()),
    }
}

/// Adds each count to all its ancestors, including the root under the empty key.
pub(crate) fn folder_words(counts: &Counts) -> HashMap<&str, u64> {
    let mut sums = HashMap::new();
    for (path, words) in counts {
        let mut folder = path.as_str();
        loop {
            folder = folder.rsplit_once('/').map_or("", |(parent, _)| parent);
            *sums.entry(folder).or_default() += words;
            if folder.is_empty() {
                break;
            }
        }
    }
    sums
}
