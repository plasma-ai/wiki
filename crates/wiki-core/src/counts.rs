//! The word counts of a wiki's Markdown files, and the cache that keeps them
//! between runs, as v1's `_load_counts`, `_write_counts` and `_folder_words`
//! read, refresh and sum them.
//!
//! The cache is a file of 2.0's own below `.wiki/cache/`, which holds what
//! v1's `word_counts.json` holds: an entry of each file's mtime, size and
//! word count under its path, written as v1 writes the file. The engine
//! never opens v1's file, and v1 never opens this one, so a run of either
//! version leaves the other's cache as it was.
//!
//! A refresh is three stages, each a function a test can run by itself:
//! [`survey`] walks the wiki and asks each Markdown file for its mtime and
//! size, or [`survey_walk`] asks the files of a walk already made, [`count`]
//! reads the files whose entry is stale, and [`store`] writes the cache
//! where an entry changed. [`load_counts`] runs them in that order. Every
//! file is asked for its mtime and size before any is read, so a file that
//! changes between the two is cached with its old mtime and counted again
//! by the next run, never cached with a new mtime and an old count.

use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::str;

use wiki_pytext::codec;
use wiki_pytext::float;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Value;
use wiki_pytext::path::PurePath;
use wiki_pytext::unicode;

use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::parallel;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::stamp;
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

/// What the cache file held when the run read it: each entry by its key,
/// as Python's `json.loads` reads the file, and nothing for a file that is
/// gone, cannot be read or holds no JSON object.
#[derive(Debug, Default)]
pub struct Cache {
    /// The entries by key, the last where the file holds a key twice, as
    /// Python's reader keeps it.
    entries: HashMap<String, CachedEntry>,
}

/// A Markdown file a survey reached, with what the file system answered
/// for it.
#[derive(Debug, Clone)]
pub struct Surveyed {
    /// The file, below the root, as the walk spells it.
    pub path: RelativePath,
    /// Its mtime, as Python's `st_mtime` holds it.
    pub mtime: f64,
    /// Its size in bytes.
    pub size: u64,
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
    entries: HashMap<String, CachedEntry>,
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
/// The cache only saves work, so a file that cannot be read, or holds no
/// JSON object Python's reader takes, holds no entry, and every file is
/// counted again. It is opened as a page is, without waiting, and judged on
/// the open handle, so a FIFO at the path, there from the start or swapped
/// in, holds no run in its open.
pub fn read_cache(root: &Path) -> Cache {
    let Ok(bytes) = read::read_regular(root, &Path::new(CACHE).join(COUNTS)) else {
        return Cache::default();
    };
    let Ok(text) = codec::read_text(&bytes) else {
        return Cache::default();
    };
    if let Some(entries) = read_entries(&text) {
        return Cache { entries };
    }
    let Ok(Value::Dict(pairs)) = json::loads(&text) else {
        return Cache::default();
    };
    Cache {
        entries: pairs
            .into_iter()
            .map(|(key, value)| (key, CachedEntry::Raw(value)))
            .collect(),
    }
}

/// Walks the wiki `listing` lists from its root, as v1's `_load_counts`
/// walks it, and asks each Markdown file it reaches for its mtime and size,
/// as [`survey_walk`] asks those of a walk.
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

/// Asks each Markdown file of `tree`, a walk of the whole wiki at `root`,
/// for its mtime and size, as v1's `_load_counts` asks those of the walk a
/// writing `update` hands it. The plan has already checked the indexes.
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

/// Returns the count of each file of `survey` in the wiki at `root`, as v1
/// gives it: the cache's where the entry in `cache` is fresh, and else the
/// words of the file's body, read again; 0 for a body that is not UTF-8,
/// and no count for a file that is gone before its read.
///
/// An entry is fresh where its mtime and size equal the file's, as Python
/// compares the numbers, and its count is an integer.
///
/// # Errors
///
/// Returns [`CountsError::Read`] for the first file in the walk's order
/// that cannot be read, else the failure the survey holds, and
/// [`CountsError::Interrupted`] where `context` asks the run to stop.
pub fn count(
    root: &Path,
    survey: Survey,
    mut cache: Cache,
    context: Context<'_>,
) -> Result<Counted, CountsError> {
    // An NFC-only cache can hold the count of either spelling under the
    // composed key. If the missing spelling fits that entry, recount both.
    let mut dirty = false;
    if !cache.entries.is_empty() {
        for file in &survey.files {
            let path = file.path.as_str();
            if path.is_ascii() || cache.entries.contains_key(path) {
                continue;
            }
            let key = unicode::nfc(path);
            if key != path && cache.fresh(&key, file).is_some() {
                cache.entries.remove(key.as_ref());
                dirty = true;
            }
        }
    }
    let recounted = parallel::map(&survey.files, context, |file| {
        // A link to the original index has the same mtime and size. Let
        // the reader refuse it as it would with an empty cache.
        let path = Path::new(file.path.as_str());
        if let Some(words) = cache.fresh(file.path.as_str(), file)
            && (!path.ends_with(INDEX) || !root.join(path).is_symlink())
        {
            return Ok(Recount::Fresh(words));
        }
        match read::read_text(root, &file.path) {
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
    })?;
    if let Some(stopped) = survey.stopped {
        return Err(CountsError::Walk(stopped));
    }
    let mut entries = cache.entries;
    let mut counts = Counts::with_capacity(survey.files.len());
    for (file, recount) in survey.files.into_iter().zip(recounted) {
        let key = file.path.as_str();
        let words = match recount {
            Recount::Fresh(words) => words,
            Recount::Counted(words) => {
                dirty = true;
                entries.insert(
                    key.to_owned(),
                    CachedEntry::Page {
                        mtime: file.mtime,
                        size: file.size,
                        words,
                    },
                );
                words
            }
            Recount::Gone => continue,
        };
        counts.insert(key.to_owned(), words);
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

/// Writes the cache of the wiki at `root` with the entries of `counted`,
/// as v1's `_write_counts` does, where an entry changed or was removed.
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
        let text = format_cache_json(&counted.entries);
        filesystem::write_atomic(&folder.join(COUNTS), text.as_bytes(), context)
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

/// A cache entry as written by [`store`], or a value the JSON reader
/// accepted in a different form. Fresh entries retain any extra fields.
#[derive(Debug)]
enum CachedEntry {
    Page { mtime: f64, size: u64, words: u64 },
    Raw(Value),
}

/// Reads the five lines per page that [`store`] writes without building
/// a JSON object per page. The JSON reader still decodes every scalar.
/// Any other layout or type goes through the full reader in [`read_cache`].
fn read_entries(text: &str) -> Option<HashMap<String, CachedEntry>> {
    let mut lines = text.strip_prefix("{\n")?.strip_suffix("\n}\n")?.split('\n');
    let mut entries = HashMap::new();
    loop {
        let key = lines.next()?.strip_prefix("  ")?.strip_suffix(": {")?;
        let mtime = lines
            .next()?
            .strip_prefix("    \"mtime\": ")?
            .strip_suffix(',')?;
        let size = lines
            .next()?
            .strip_prefix("    \"size\": ")?
            .strip_suffix(',')?;
        let words = lines.next()?.strip_prefix("    \"words\": ")?;
        let Value::Str(key) = json::loads(key).ok()? else {
            return None;
        };
        let Value::Float(mtime) = json::loads(mtime).ok()? else {
            return None;
        };
        let entry = CachedEntry::Page {
            mtime,
            size: unsigned(size)?,
            words: unsigned(words)?,
        };
        entries.insert(key, entry);
        match lines.next()? {
            "  }," => {}
            "  }" if lines.next().is_none() => return Some(entries),
            _ => return None,
        }
    }
}

/// Reads a cache size or count, which must fit a `u64`.
fn unsigned(text: &str) -> Option<u64> {
    let Value::Int(integer) = json::loads(text).ok()? else {
        return None;
    };
    integer.as_str().parse().ok()
}

/// Writes entries as Python's `json.dumps` does with sorted keys and a
/// two-space indent, without copying the cache into a tree of JSON values.
fn format_cache_json(entries: &HashMap<String, CachedEntry>) -> String {
    if entries.is_empty() {
        return "{}\n".to_owned();
    }
    let mut ordered: Vec<_> = entries.iter().collect();
    ordered.sort_unstable_by_key(|(key, _)| *key);
    let mut out = String::from("{\n");
    for (index, (key, entry)) in ordered.into_iter().enumerate() {
        if index > 0 {
            out.push_str(",\n");
        }
        out.push_str("  ");
        out.push_str(&json::dumps(
            &Value::Str(key.clone()),
            DumpOptions::default(),
        ));
        out.push_str(": ");
        match entry {
            CachedEntry::Page { mtime, size, words } => {
                let mtime = float::py_float_repr(*mtime);
                // A write to a String cannot fail.
                let _ = write!(
                    out,
                    "{{\n    \"mtime\": {mtime},\n    \"size\": {size},\n    \"words\": {words}\n  }}"
                );
            }
            CachedEntry::Raw(value) => {
                let options = DumpOptions {
                    indent: Some(2),
                    sort_keys: true,
                    ..DumpOptions::default()
                };
                out.push_str(&json::dumps(value, options).replace('\n', "\n  "));
            }
        }
    }
    out.push_str("\n}\n");
    out
}

impl Cache {
    /// Returns the count the cache holds for `file` where its entry is
    /// fresh: a mapping whose `mtime` and `size` equal the file's, as
    /// Python compares a number of JSON with one of the file system, and
    /// whose `words` is an integer that is no `bool`.
    ///
    /// A count below 0 or past the file's size in bytes is stale and
    /// counted again: a word takes a byte at least, so only a cache written
    /// by hand holds one, and the sums of the counts stay below the size of
    /// the tree.
    fn fresh(&self, key: &str, file: &Surveyed) -> Option<u64> {
        match self.entries.get(key)? {
            CachedEntry::Page { mtime, size, words } => {
                (*mtime == file.mtime && *size == file.size && *words <= file.size)
                    .then_some(*words)
            }
            CachedEntry::Raw(Value::Dict(fields)) => {
                let field = |name: &str| {
                    fields
                        .iter()
                        .find(|(key, _)| key == name)
                        .map(|(_, value)| value)
                };
                let same_mtime =
                    field("mtime").is_some_and(|value| equals_float(value, file.mtime));
                let same_size = field("size").is_some_and(|value| equals_integer(value, file.size));
                let words = match field("words") {
                    Some(Value::Int(words)) => words.as_str().parse().ok(),
                    _ => None,
                };
                words.filter(|&words| same_mtime && same_size && (words <= file.size))
            }
            CachedEntry::Raw(_) => None,
        }
    }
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

    /// Asks each file below `root` for its mtime and size, and returns the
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

/// Returns the file `path` below `root` with its mtime and size, as a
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
        mtime: st_mtime(&metadata),
        size: metadata.size(),
    })
}

/// Returns the mtime of `metadata` as Python's `st_mtime` holds it
/// ([`stamp::st_mtime`]).
fn st_mtime(metadata: &Metadata) -> f64 {
    stamp::st_mtime(metadata.mtime() as f64, metadata.mtime_nsec() as f64)
}

/// Returns whether `value` equals the double `number` as Python compares
/// them: a float by its value, an integer or a `bool` where the double is
/// that whole number.
fn equals_float(value: &Value, number: f64) -> bool {
    match value {
        Value::Float(float) => *float == number,
        Value::Int(int) => integral(number).is_some_and(|whole| whole == int.as_str()),
        Value::Bool(flag) => number == f64::from(u8::from(*flag)),
        Value::Null | Value::Str(_) | Value::List(_) | Value::Dict(_) => false,
    }
}

/// Returns whether `value` equals the integer `number` as Python compares
/// them: an integer by its value, a float where it is that whole number,
/// and a `bool` as 0 or 1.
fn equals_integer(value: &Value, number: u64) -> bool {
    match value {
        Value::Int(int) => int.as_str() == number.to_string(),
        Value::Float(float) => integral(*float).is_some_and(|whole| whole == number.to_string()),
        Value::Bool(flag) => number == u64::from(*flag),
        Value::Null | Value::Str(_) | Value::List(_) | Value::Dict(_) => false,
    }
}

/// Returns the decimal text of `number` where it is a whole number, as
/// Python's `int` of it writes it.
fn integral(number: f64) -> Option<String> {
    if !number.is_finite() || (number.fract() != 0.0) {
        return None;
    }
    // A finite whole double is written in full by the fixed form, which
    // never writes a fraction of one.
    let text = format!("{number:.0}");
    Some(if text == "-0" { "0".to_owned() } else { text })
}
