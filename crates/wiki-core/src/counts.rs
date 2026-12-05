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
//! size, [`count`] reads the files whose entry is stale, and [`store`]
//! writes the cache where an entry changed. [`load_counts`] runs them in
//! that order.

use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::str;

use wiki_pytext::codec;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Int;
use wiki_pytext::json::LoadError;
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
use crate::timing::Stage;
use crate::walk;
use crate::walk::Listing;
use crate::walk::WalkError;

/// The folder of a wiki's caches, below its root, v1's `WIKI_CACHE`.
pub const CACHE: &str = ".wiki/cache";

/// The file of the word counts, in the cache folder.
pub const COUNTS: &str = "word_counts.v2.json";

/// The text of the cache folder's `.gitignore`, which keeps git off every
/// file in it.
const GITIGNORE: &str = "*\n";

/// The index of every folder of a wiki.
const INDEX: &str = "_index.md";

/// The word count of each Markdown file of a wiki, by its path below the
/// root in NFC, as v1's `_load_counts` returns them.
pub type Counts = HashMap<String, u64>;

/// The failure of a refresh of the counts.
#[derive(Debug, thiserror::Error)]
pub enum CountsError {
    /// The cache holds an integer of more digits than Python's `int` reads,
    /// which v1 fails on as Python's `ValueError` words it.
    #[error(transparent)]
    Cache(LoadError),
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
    entries: HashMap<String, Value>,
}

/// A Markdown file a survey reached, with what the file system answered
/// for it.
#[derive(Debug, Clone)]
pub struct Surveyed {
    /// The file, below the root, as the walk spells it.
    pub path: RelativePath,
    /// Its key in the counts: its path in NFC.
    pub key: String,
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
    entries: HashMap<String, Value>,
    /// Each file's count by its key.
    counts: Counts,
    /// Whether a file's entry was made again.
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
/// A root that is a link has nothing of its own to count, and the cache is
/// left as it was: the folder it leads to is another tree's.
///
/// # Errors
///
/// Returns the errors of [`read_cache`], [`survey`] and [`count`], and
/// [`CountsError::Interrupted`] where `context` asks the run to stop. A
/// failed write of the cache is no error. The notices of the walk stay in
/// the [`Run`].
pub fn load_counts(listing: &mut Listing<'_>, context: Context<'_>) -> Run<Counts, CountsError> {
    let mut notices = Vec::new();
    let result = (|| {
        let root = listing.root().to_path_buf();
        if fs::symlink_metadata(&root).is_ok_and(|metadata| metadata.is_symlink()) {
            return Ok(Counts::new());
        }
        let cache = read_cache(&root)?;
        let Run {
            result,
            notices: walked,
        } = context.time(|| Stage::Walk, || survey(listing, context));
        notices.extend(walked);
        let counted = context.time(|| Stage::Read, || count(&root, result?, &cache, context))?;
        context.time(|| Stage::Output, || store(&root, &cache, &counted, context))?;
        Ok(counted.counts)
    })();
    Run { result, notices }
}

/// Reads the cache of the wiki at `root`, as v1 does before its walk.
///
/// # Errors
///
/// Returns [`CountsError::Cache`] where the file holds an integer of more
/// digits than Python reads; any other file that does not read as JSON
/// holds no entry, and so does one nested past the reader's depth or with
/// a lone surrogate, which v1 reads (D15).
pub fn read_cache(root: &Path) -> Result<Cache, CountsError> {
    let Ok(bytes) = fs::read(root.join(CACHE).join(COUNTS)) else {
        return Ok(Cache::default());
    };
    let Ok(text) = codec::read_text(&bytes) else {
        return Ok(Cache::default());
    };
    let value = match json::loads(&text) {
        Ok(value) => value,
        Err(LoadError::Digits(digits)) => {
            return Err(CountsError::Cache(LoadError::Digits(digits)));
        }
        Err(LoadError::Syntax(_) | LoadError::UnheldSurrogate(_) | LoadError::TooDeep) => {
            return Ok(Cache::default());
        }
    };
    let Value::Dict(pairs) = value else {
        return Ok(Cache::default());
    };
    Ok(Cache {
        entries: pairs.into_iter().collect(),
    })
}

/// Walks the wiki `listing` lists from its root, as v1's `_load_counts`
/// walks it, and asks each Markdown file it reaches for its mtime and size:
/// each folder's index, read through a link as a plan reads it, and then
/// its pages, less a page that has become a link since the walk.
///
/// A folder that is gone, or has become a link or a file since its listing,
/// is passed by with every folder below it, and so is a file that is gone
/// or is no file. A folder the walk cannot list ends the walk there, and
/// the survey holds the failure, which v1 meets once it has counted the
/// files before it.
///
/// # Errors
///
/// Returns [`CountsError::Interrupted`] where `context` asks the run to
/// stop. The notices of the walk stay in the [`Run`].
pub fn survey(listing: &mut Listing<'_>, context: Context<'_>) -> Run<Survey, CountsError> {
    let mut notices = Vec::new();
    let root = listing.root().to_path_buf();
    let mut candidates = Vec::new();
    let mut stopped = None;
    let mut dropped: HashSet<String> = HashSet::new();
    let mut stack = vec![RelativePath::root()];
    while let Some(folder) = stack.pop() {
        let Run {
            result,
            notices: listed,
        } = listing.find_entries(&folder, context);
        notices.extend(listed);
        let found = match result {
            Ok(found) => found,
            Err(WalkError::Interrupted(interrupted)) => {
                return Run {
                    result: Err(interrupted.into()),
                    notices,
                };
            }
            Err(error) => {
                stopped = Some(error);
                break;
            }
        };
        let Some(found) = found else {
            continue;
        };
        stack.extend(found.folders.iter().rev().cloned());
        // A folder swapped for a link or a file since its listing is
        // dropped, with what the walk found below it.
        let above = walk::parent(folder.as_str().as_bytes());
        let above = str::from_utf8(above).expect("the folder of a walked path should be text");
        let plain = fs::symlink_metadata(root.join(folder.as_str()))
            .is_ok_and(|metadata| metadata.is_dir());
        if (!folder.is_root() && dropped.contains(above)) || !plain {
            dropped.insert(folder.as_str().to_owned());
            continue;
        }
        let index = if folder.is_root() {
            INDEX.to_owned()
        } else {
            format!("{folder}/{INDEX}")
        };
        candidates.push((RelativePath::walked(index), true));
        candidates.extend(
            found
                .files
                .into_iter()
                .filter(|file| PurePath::new(file.as_str()).suffix() == ".md")
                .map(|file| (file, false)),
        );
    }
    let asked = parallel::map(&candidates, context, |(path, index)| {
        Ok::<_, Interrupted>(surveyed(&root, path, *index))
    });
    let result = match asked {
        Ok(files) => Ok(Survey {
            files: files.into_iter().flatten().collect(),
            stopped,
        }),
        Err(interrupted) => Err(interrupted.into()),
    };
    Run { result, notices }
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
    cache: &Cache,
    context: Context<'_>,
) -> Result<Counted, CountsError> {
    let recounted = parallel::map(&survey.files, context, |file| {
        if let Some(words) = cache.fresh(file) {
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
    let mut counted = Counted::default();
    for (file, recount) in survey.files.into_iter().zip(recounted) {
        let (entry, words) = match recount {
            Recount::Fresh(words) => (cache.entries[&file.key].clone(), words),
            Recount::Counted(words) => {
                counted.dirty = true;
                (entry(&file, words), words)
            }
            Recount::Gone => continue,
        };
        counted.entries.insert(file.key.clone(), entry);
        counted.counts.insert(file.key, words);
    }
    Ok(counted)
}

/// Writes the cache of the wiki at `root` with the entries of `counted`,
/// as v1's `_write_counts` does, where an entry was made again or the keys
/// differ from those of `cache`: the cache folder and its `.gitignore`
/// first, where they are missing.
///
/// The cache only saves work, so a write that fails is passed over, and
/// the next run counts again.
///
/// # Errors
///
/// Returns [`Interrupted`] where `context` asks the run to stop before the
/// cache is replaced.
pub fn store(
    root: &Path,
    cache: &Cache,
    counted: &Counted,
    context: Context<'_>,
) -> Result<(), Interrupted> {
    let same_keys = (counted.entries.len() == cache.entries.len())
        && counted
            .entries
            .keys()
            .all(|key| cache.entries.contains_key(key));
    if !counted.dirty && same_keys {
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
        let entries = Value::Dict(
            counted
                .entries
                .iter()
                .map(|(key, entry)| (key.clone(), entry.clone()))
                .collect(),
        );
        let options = DumpOptions {
            indent: Some(2),
            sort_keys: true,
            ..DumpOptions::default()
        };
        let text = json::dumps(&entries, options) + "\n";
        filesystem::write_atomic(&folder.join(COUNTS), text.as_bytes(), context)
    })();
    match written {
        Err(WriteAtomicError::Interrupted(interrupted)) => Err(interrupted),
        Ok(()) | Err(WriteAtomicError::Os { .. }) => Ok(()),
    }
}

/// Returns the words below each folder of a wiki, as v1's `_folder_words`
/// sums them: each file's count added to every folder above it, the root's
/// under the empty key.
pub fn folder_words(counts: &Counts) -> HashMap<String, u64> {
    let mut sums: HashMap<String, u64> = HashMap::new();
    for (path, words) in counts {
        let mut folder = path.as_str();
        loop {
            folder = folder.rfind('/').map_or("", |at| &folder[..at]);
            *sums.entry(folder.to_owned()).or_default() += words;
            if folder.is_empty() {
                break;
            }
        }
    }
    sums
}

impl Cache {
    /// Returns the count the cache holds for `file` where its entry is
    /// fresh: a mapping whose `mtime` and `size` equal the file's, as
    /// Python compares a number of JSON with one of the file system, and
    /// whose `words` is an integer that is no `bool`.
    ///
    /// A count below 0 or past the file's size in bytes is stale and
    /// counted again (D15): a word takes a byte at least, so only a cache
    /// written by hand holds one, and the sums of the counts stay below the
    /// size of the tree.
    fn fresh(&self, file: &Surveyed) -> Option<u64> {
        let Some(Value::Dict(fields)) = self.entries.get(&file.key) else {
            return None;
        };
        let field = |name: &str| {
            fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
        };
        let same_mtime = field("mtime").is_some_and(|value| equals_float(value, file.mtime));
        let same_size = field("size").is_some_and(|value| equals_integer(value, file.size));
        let words = match field("words") {
            Some(Value::Int(words)) => words.as_str().parse().ok(),
            _ => None,
        };
        words.filter(|&words| same_mtime && same_size && (words <= file.size))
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
/// survey asks for it: an index through a link, and a page only where it
/// is no link. `None` where it is gone or is no file.
fn surveyed(root: &Path, path: &RelativePath, index: bool) -> Option<Surveyed> {
    let absolute = root.join(path.as_str());
    let metadata = if index {
        fs::metadata(&absolute)
    } else {
        fs::symlink_metadata(&absolute)
    }
    .ok()
    .filter(Metadata::is_file)?;
    Some(Surveyed {
        path: path.clone(),
        key: unicode::nfc(path.as_str()).into_owned(),
        mtime: st_mtime(&metadata),
        size: metadata.size(),
    })
}

/// Returns the mtime of `metadata` as Python's `st_mtime` holds it: the
/// seconds as a double, plus the nanoseconds as a double times 1e-9.
#[expect(
    clippy::cast_precision_loss,
    reason = "Python makes the double of the seconds and of the nanoseconds the same way"
)]
fn st_mtime(metadata: &Metadata) -> f64 {
    (metadata.mtime() as f64) + (metadata.mtime_nsec() as f64) * 1e-9
}

/// Returns the entry the cache holds for `file` once its body counts
/// `words`, as v1 makes it.
fn entry(file: &Surveyed, words: u64) -> Value {
    Value::Dict(vec![
        ("mtime".to_owned(), Value::Float(file.mtime)),
        ("size".to_owned(), Value::Int(Int::from(file.size))),
        ("words".to_owned(), Value::Int(Int::from(words))),
    ])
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
