//! Word counts for Markdown files, cached by path as spelled on disk.
//! The cache lives beside v1's `word_counts.json`, which this module never
//! reads or replaces.
//!
//! [`load_counts`] first collects file signatures with [`survey`] or, for a
//! walk already made, [`survey_walk`]. Then [`count`] reads only stale files
//! and [`store`] replaces the cache if anything changed. A file edited during
//! the read keeps its earlier signature so the next run can detect the edit.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::fs::Metadata;
use std::io;
use std::path::Path;
use std::str;

use serde::Deserialize;
use serde::Serialize;
use wiki_pytext::path::PurePath;

use crate::cache::Signature;
use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::parallel;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::timing::Stage;
use crate::walk;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::Tree;
use crate::walk::WalkError;

/// The folder of a wiki's caches, below its root, v1's `WIKI_CACHE`.
pub const CACHE: &str = ".wiki/cache";

/// The file of the word counts, in the cache folder.
pub const COUNTS: &str = "word_counts.v2.json";

/// The text of the cache folder's `.gitignore`, which keeps git off every
/// file in it.
pub(crate) const GITIGNORE: &str = "*\n";

/// The word count of each Markdown file by its path as the walk spells it.
pub type Counts = HashMap<String, u64>;

/// The failure of a refresh of the counts.
#[derive(Debug, thiserror::Error)]
pub enum CountsError {
    /// The walk cannot list a folder, finds a name it refuses, or cannot
    /// run git.
    #[error(transparent)]
    Walk(WalkError),
    /// A stale file cannot be read for a reason other than its being gone.
    #[error(transparent)]
    Read(ReadError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// The cache before the walk. Entries are ordered by path for writing.
#[derive(Debug, Default)]
pub struct Cache {
    entries: BTreeMap<String, CachedEntry>,
}

/// The word count and the file signature it was computed from.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CachedEntry {
    signature: Signature,
    words: u64,
}

/// A Markdown file a survey reached, with its signature before the read.
#[derive(Debug, Clone)]
pub struct Surveyed {
    /// The file, below the root, as the walk spells it.
    pub path: RelativePath,
    signature: Signature,
}

/// What [`survey`] found: the Markdown files of each folder the walk
/// reached, in the walk's order, and why the walk stopped short, if it did.
#[derive(Debug)]
pub struct Survey {
    /// The files, each folder's index first and then its pages.
    pub files: Vec<Surveyed>,
    /// The failure of the listing of a folder the walk reached after every
    /// folder of `files`, which v1 meets only once it has counted them.
    pub stopped: Option<WalkError>,
}

/// What [`count`] found: the entry and the count of each file, and whether
/// an entry differs from the cache's.
#[derive(Debug, Default)]
pub struct Counted {
    /// Each file's entry by its key, as the cache is to hold it.
    entries: BTreeMap<String, CachedEntry>,
    /// Each file's count by its key.
    counts: Counts,
    /// Whether an entry was added, updated or removed.
    dirty: bool,
}

impl Counted {
    /// Returns the count of each file, by its key.
    pub fn counts(&self) -> &Counts {
        &self.counts
    }
}

/// Returns the word count of each Markdown file of the wiki `listing`
/// lists, as v1's `_load_counts` does: from the cache where a file's entry
/// is fresh, and from the file where it is stale, with the cache written
/// again where an entry changed.
///
/// The files are those of `walked`, a walk of the whole wiki that a run has
/// made already, each folder judged again ([`survey_walk`]); else those a
/// walk of `listing` from the root finds ([`survey`]). A root that is a
/// link has nothing of its own to count, and the cache is left as it was:
/// the folder it leads to is another tree's.
///
/// # Errors
///
/// Returns the errors of [`survey`] and [`count`], and
/// [`CountsError::Interrupted`] where `context` asks the run to stop. A
/// failed write of the cache is no error. The notices of the walk stay in
/// the [`Run`].
pub fn load_counts(
    listing: &mut Listing<'_>,
    walked: Option<&Tree>,
    context: Context<'_>,
) -> Run<Counts, CountsError> {
    let mut notices = Vec::new();
    let result = (|| {
        let root = listing.root().to_path_buf();
        if fs::symlink_metadata(&root).is_ok_and(|metadata| metadata.is_symlink()) {
            return Ok(Counts::new());
        }
        let cache = read_cache(&root);
        let surveyed = context.time(
            || Stage::Walk,
            || match walked {
                Some(tree) => survey_walk(&root, tree, context),
                None => {
                    let Run {
                        result,
                        notices: walked,
                    } = survey(listing, context);
                    notices.extend(walked);
                    result
                }
            },
        )?;
        let counted = context.time(|| Stage::Read, || count(&root, surveyed, cache, context))?;
        context.time(|| Stage::Output, || store(&root, &counted, context))?;
        Ok(counted.counts)
    })();
    Run { result, notices }
}

/// Reads the cache of the wiki at `root`, before the walk.
///
/// An unreadable, damaged or incompatible cache leaves every file to be
/// counted again. The reader checks the open handle without waiting, so
/// even a FIFO swapped in at the cache path cannot block the run.
pub fn read_cache(root: &Path) -> Cache {
    let Ok(bytes) = read::read_regular(root, &Path::new(CACHE).join(COUNTS)) else {
        return Cache::default();
    };
    Cache {
        entries: serde_json::from_slice(&bytes).unwrap_or_default(),
    }
}

/// Walks the wiki from its root and collects each Markdown file's signature.
///
/// A folder the walk cannot list ends the walk there, and the survey holds
/// the failure, which v1 meets once it has counted the files before it.
///
/// # Errors
///
/// Returns [`CountsError::Interrupted`] where `context` asks the run to
/// stop. The notices of the walk stay in the [`Run`].
pub fn survey(listing: &mut Listing<'_>, context: Context<'_>) -> Run<Survey, CountsError> {
    let mut notices = Vec::new();
    let root = listing.root().to_path_buf();
    let mut candidates = Candidates::default();
    let mut checks = walk::IndexChecks::default();
    let mut stopped = None;
    let mut stack = vec![RelativePath::root()];
    while let Some(folder) = stack.pop() {
        let Run {
            result,
            notices: listed,
        } = checks.visit(listing, &folder, context);
        notices.extend(listed);
        let found = match result {
            Ok(found) => found,
            Err(error) => {
                stopped = Some(error);
                break;
            }
        };
        let Some(found) = found else {
            continue;
        };
        stack.extend(found.folders.iter().rev().cloned());
        candidates.push(&root, &found.path, found.files, true);
    }
    let result = match stopped.or_else(|| checks.verify(listing, context).err()) {
        Some(WalkError::Interrupted(interrupted)) => Err(interrupted.into()),
        stopped => candidates.ask(&root, stopped, context),
    };
    Run { result, notices }
}

/// Collects the file signatures of a whole-wiki walk after a writing
/// `update`. The plan has already checked the indexes.
/// A link now at an index or page belongs to another writer, so the
/// refresh skips it without consulting its target.
///
/// Each folder is judged again: one that is gone, or has become a link or a
/// file since the walk, is passed by with every folder below it, and so is
/// a file that is gone or is no file. A folder that cannot be searched by
/// then holds no file the survey can ask.
///
/// # Errors
///
/// Returns [`CountsError::Interrupted`] where `context` asks the run to
/// stop.
pub fn survey_walk(root: &Path, tree: &Tree, context: Context<'_>) -> Result<Survey, CountsError> {
    let mut candidates = Candidates::default();
    for folder in &tree.folders {
        context.check_interrupt()?;
        candidates.push(root, &folder.path, folder.files.iter().cloned(), false);
    }
    candidates.ask(root, None, context)
}

/// Reuses a count when its file signature matches and it fits in the
/// file's byte length. Otherwise counts the words of the body, taking 0
/// for invalid UTF-8 and omitting a file gone before its read.
///
/// # Errors
///
/// Returns [`CountsError::Read`] for the first file in the walk's order
/// that cannot be read, else the failure the survey holds, and
/// [`CountsError::Interrupted`] where `context` asks the run to stop.
pub fn count(
    root: &Path,
    survey: Survey,
    cache: Cache,
    context: Context<'_>,
) -> Result<Counted, CountsError> {
    let recount = |buffer: &mut read::ReadBuffer, file: &Surveyed| {
        // A link to the original index has its signature. Let the reader
        // refuse it as it would with an empty cache.
        let path = Path::new(file.path.as_str());
        if let Some(entry) = cache.entries.get(file.path.as_str())
            && entry.signature == file.signature
            && entry.words <= file.signature.size
            && (!path.ends_with(INDEX) || !root.join(path).is_symlink())
        {
            return Ok(Recount::Fresh(entry.words));
        }
        match buffer.read_text(root, &file.path) {
            Ok(text) => Ok(Recount::Counted(
                u64::try_from(wiki_format::body_words(&text))
                    .expect("a count of words should fit 64 bits"),
            )),
            Err(ReadError::Decode { .. }) => Ok(Recount::Counted(0)),
            Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => {
                Ok(Recount::Gone)
            }
            Err(error) => Err(CountsError::Read(error)),
        }
    };
    let recounted =
        parallel::map_with_scratch(&survey.files, context, read::ReadBuffer::default, recount);
    let mut dirty = false;
    let mut entries = cache.entries;
    let mut counts = Counts::with_capacity(survey.files.len());
    for (file, recount) in survey.files.into_iter().zip(recounted) {
        let key = file.path.as_str();
        let words = match recount? {
            Recount::Fresh(words) => words,
            Recount::Counted(words) => {
                dirty = true;
                entries.insert(
                    key.to_owned(),
                    CachedEntry {
                        signature: file.signature,
                        words,
                    },
                );
                words
            }
            Recount::Gone => continue,
        };
        counts.insert(key.to_owned(), words);
    }
    if let Some(stopped) = survey.stopped {
        return Err(CountsError::Walk(stopped));
    }
    // Every counted key now has an entry. Any others have left the tree.
    if entries.len() != counts.len() {
        entries.retain(|key, _| counts.contains_key(key));
        dirty = true;
    }
    Ok(Counted {
        entries,
        counts,
        dirty,
    })
}

/// Writes the cache when an entry changed or was removed.
/// Creates the cache folder and its `.gitignore` first, where missing.
///
/// The cache only saves work, so a write that fails is passed over, and
/// the next run counts again.
///
/// # Errors
///
/// Returns [`Interrupted`] where `context` asks the run to stop before the
/// cache is replaced.
pub fn store(root: &Path, counted: &Counted, context: Context<'_>) -> Result<(), Interrupted> {
    if !counted.dirty {
        return Ok(());
    }
    let folder = root.join(CACHE);
    let written = (|| {
        fs::create_dir_all(&folder).map_err(|error| WriteAtomicError::Os {
            path: folder.clone(),
            error,
        })?;
        let gitignore = folder.join(".gitignore");
        if !gitignore.exists() {
            filesystem::write_atomic(&gitignore, GITIGNORE.as_bytes(), context)?;
        }
        let mut bytes = serde_json::to_vec(&counted.entries)
            .expect("string keys and integer fields should serialize to JSON");
        bytes.push(b'\n');
        filesystem::write_atomic(&folder.join(COUNTS), &bytes, context)
    })();
    match written {
        Err(WriteAtomicError::Interrupted(interrupted)) => Err(interrupted),
        Ok(())
        | Err(
            WriteAtomicError::Os { .. }
            | WriteAtomicError::Write { .. }
            | WriteAtomicError::Replace { .. },
        ) => Ok(()),
    }
}

/// Returns the words below each folder of a wiki, as v1's `_folder_words`
/// sums them: each file's count added to every folder above it, the root's
/// under the empty key.
pub(crate) fn folder_words(counts: &Counts) -> HashMap<String, u64> {
    let mut sums: HashMap<String, u64> = HashMap::new();
    for (path, words) in counts {
        let mut folder = path.as_str();
        loop {
            folder = folder.rfind('/').map_or("", |at| &folder[..at]);
            if let Some(total) = sums.get_mut(folder) {
                *total += words;
            } else {
                sums.insert(folder.to_owned(), *words);
            }
            if folder.is_empty() {
                break;
            }
        }
    }
    sums
}

/// The files a survey asks, in the walk's order, and the folders it has
/// dropped so far.
#[derive(Default)]
struct Candidates {
    /// Each file, and whether to follow a link when checking its metadata.
    files: Vec<(RelativePath, bool)>,
    /// The folders dropped, with every folder below them.
    dropped: HashSet<String>,
}

impl Candidates {
    /// Adds the index of `folder`, a walked folder of the wiki at `root`,
    /// and those of its `files` whose suffix is `.md`, where the folder
    /// still stands: a folder swapped for a link or a file since its
    /// listing is dropped, with what the walk found below it.
    fn push(
        &mut self,
        root: &Path,
        folder: &RelativePath,
        files: impl IntoIterator<Item = RelativePath>,
        follow_index: bool,
    ) {
        let above = walk::parent(folder.as_str().as_bytes());
        let above = str::from_utf8(above).expect("the folder of a walked path should be text");
        let plain = fs::symlink_metadata(root.join(folder.as_str()))
            .is_ok_and(|metadata| metadata.is_dir());
        if (!folder.is_root() && self.dropped.contains(above)) || !plain {
            self.dropped.insert(folder.as_str().to_owned());
            return;
        }
        let index = if folder.is_root() {
            INDEX.to_owned()
        } else {
            format!("{folder}/{INDEX}")
        };
        self.files.push((RelativePath::walked(index), follow_index));
        self.files.extend(
            files
                .into_iter()
                .filter(|file| PurePath::suffix_of(file.as_str()) == ".md")
                .map(|file| (file, false)),
        );
    }

    /// Asks each file below `root` for its signature, and returns the
    /// survey of those that are files, which holds `stopped`, the failure
    /// that ended the walk, if one did.
    fn ask(
        self,
        root: &Path,
        stopped: Option<WalkError>,
        context: Context<'_>,
    ) -> Result<Survey, CountsError> {
        let asked = parallel::map(self.files, context, |(path, follow)| {
            Ok::<_, Interrupted>(surveyed(root, path, follow))
        })?;
        Ok(Survey {
            files: asked.into_iter().flatten().collect(),
            stopped,
        })
    }
}

/// What [`count`] found for one file.
enum Recount {
    /// The cache's count, which is fresh.
    Fresh(u64),
    /// The count of the file's body, read again.
    Counted(u64),
    /// Nothing: the file is gone.
    Gone,
}

/// Returns the file `path` below `root` with its signature, as a
/// survey asks for it. Only a fresh walk probes a linked index, so the
/// reader can report the link. `None` where it is gone or is no file.
fn surveyed(root: &Path, path: RelativePath, follow: bool) -> Option<Surveyed> {
    let absolute = root.join(path.as_str());
    let metadata = if follow {
        fs::metadata(&absolute)
    } else {
        fs::symlink_metadata(&absolute)
    }
    .ok()
    .filter(Metadata::is_file)?;
    Some(Surveyed {
        path,
        signature: Signature::from_metadata(&metadata),
    })
}
