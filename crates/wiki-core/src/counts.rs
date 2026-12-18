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
use wiki_pytext::json::Int;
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

/// The word count of each Markdown file of a wiki, by its path below the
/// root in NFC, as v1's `_load_counts` returns them.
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
    entries: HashMap<String, CachedEntry>,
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
        let mut cache = read_cache(&root);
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
        let (counts, changed) = context.time(
            || Stage::Read,
            || count_into_cache(&root, surveyed, &mut cache, context),
        )?;
        context.time(
            || Stage::Output,
            || {
                if changed {
                    write_entries(&root, &cache.entries, context)
                } else {
                    Ok(())
                }
            },
        )?;
        Ok(counts)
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
    if let Some(entries) = parse_fast_cache(&text) {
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
    let mut stopped = None;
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
        candidates.push(&root, &found.path, found.files);
    }
    let result = candidates.ask(&root, stopped, context);
    Run { result, notices }
}

/// Asks each Markdown file of `tree`, a walk of the whole wiki at `root`,
/// for its mtime and size, as v1's `_load_counts` asks those of the walk a
/// writing `update` hands it: each folder's index, read through a link as
/// a plan reads it, and then its pages, less a page that has become a link
/// since the walk.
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
        candidates.push(root, &folder.path, folder.files.iter().cloned());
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
    let mut entries = HashMap::with_capacity(survey.files.len());
    let mut counts = HashMap::with_capacity(survey.files.len());
    let mut dirty = false;
    for (file, recount) in survey.files.into_iter().zip(recounted) {
        let (entry, words) = match recount {
            Recount::Fresh(words) => (cache.entries[&file.key].clone(), words),
            Recount::Counted(words) => {
                dirty = true;
                (
                    CachedEntry::Typed(Entry {
                        mtime: file.mtime,
                        size: file.size,
                        words,
                    }),
                    words,
                )
            }
            Recount::Gone => continue,
        };
        entries.insert(file.key.clone(), entry);
        counts.insert(file.key, words);
    }
    Ok(Counted {
        entries,
        counts,
        dirty,
    })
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
    write_entries(root, &counted.entries, context)
}

/// Writes `entries` atomically to `.wiki/cache/word_counts.v2.json` after
/// ensuring the cache directory and its `.gitignore` exist.
fn write_entries(
    root: &Path,
    entries: &HashMap<String, CachedEntry>,
    context: Context<'_>,
) -> Result<(), Interrupted> {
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
        let text = format_cache_json(entries);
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

/// Counts `survey` against `cache` and updates `cache.entries` in place,
/// returning `(counts, changed)` without cloning unchanged cache keys/entries.
fn count_into_cache(
    root: &Path,
    survey: Survey,
    cache: &mut Cache,
    context: Context<'_>,
) -> Result<(Counts, bool), CountsError> {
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
    let mut counts = HashMap::with_capacity(survey.files.len());
    let mut updates: HashMap<String, Entry> = HashMap::new();
    let mut dirty = false;
    for (file, recount) in survey.files.into_iter().zip(recounted) {
        match recount {
            Recount::Fresh(words) => {
                if !updates.is_empty() {
                    updates.remove(&file.key);
                }
                counts.insert(file.key, words);
            }
            Recount::Counted(words) => {
                dirty = true;
                updates.insert(
                    file.key.clone(),
                    Entry {
                        mtime: file.mtime,
                        size: file.size,
                        words,
                    },
                );
                counts.insert(file.key, words);
            }
            Recount::Gone => {}
        }
    }
    for (key, entry) in updates {
        cache.entries.insert(key, CachedEntry::Typed(entry));
    }
    let removed = counts.len() != cache.entries.len();
    if dirty || removed {
        if removed {
            cache.entries.retain(|key, _| counts.contains_key(key));
        }
        return Ok((counts, true));
    }
    Ok((counts, false))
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

/// A canonical cached entry for one Markdown file.
#[derive(Debug, Clone, Copy)]
struct Entry {
    /// Its mtime, as Python's `st_mtime` holds it.
    mtime: f64,
    /// Its size in bytes.
    size: u64,
    /// Its body word count.
    words: u64,
}

/// One entry loaded from the cache file: either a valid canonical [`Entry`]
/// from the fast parser or a raw JSON [`Value`] from the fallback parser.
#[derive(Debug, Clone)]
enum CachedEntry {
    /// A canonical `{mtime, size, words}` entry parsed without a JSON AST.
    Typed(Entry),
    /// A raw JSON value loaded via [`json::loads`] for edge cases or
    /// hand-edited entries.
    Raw(Value),
}

impl CachedEntry {
    /// Converts this entry into a JSON [`Value`], used only when falling back
    /// to [`json::dumps`] for caches containing [`CachedEntry::Raw`] entries.
    fn to_value(&self) -> Value {
        match self {
            Self::Typed(entry) => Value::Dict(vec![
                ("mtime".to_owned(), Value::Float(entry.mtime)),
                ("size".to_owned(), Value::Int(Int::from(entry.size))),
                ("words".to_owned(), Value::Int(Int::from(entry.words))),
            ]),
            Self::Raw(value) => value.clone(),
        }
    }
}

/// Single-pass scanner for the canonical `{ "<path>": { "mtime": <f64>,
/// "size": <u64>, "words": <u64> } }` JSON that [`store`] writes. Returns
/// `None` on any escape sequence, non-canonical field, bare integer `mtime`,
/// or edge case so the caller falls back to Python's full `json::loads`.
fn parse_fast_cache(text: &str) -> Option<HashMap<String, CachedEntry>> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut pos = skip_ws(bytes, 0);
    if pos >= len || bytes[pos] != b'{' {
        return None;
    }
    pos = skip_ws(bytes, pos + 1);
    if pos < len && bytes[pos] == b'}' {
        return (skip_ws(bytes, pos + 1) == len).then_some(HashMap::new());
    }
    let mut entries = HashMap::with_capacity(len / 88);
    loop {
        let (key, next) = scan_plain_str(text, bytes, pos)?;
        pos = skip_ws(bytes, next);
        if pos >= len || bytes[pos] != b':' {
            return None;
        }
        pos = skip_ws(bytes, pos + 1);
        if pos >= len || bytes[pos] != b'{' {
            return None;
        }
        pos = skip_ws(bytes, pos + 1);

        let mut mtime: Option<f64> = None;
        let mut size: Option<u64> = None;
        let mut words: Option<u64> = None;
        loop {
            let (field, after_key) = scan_plain_str(text, bytes, pos)?;
            pos = skip_ws(bytes, after_key);
            if pos >= len || bytes[pos] != b':' {
                return None;
            }
            pos = skip_ws(bytes, pos + 1);
            match field {
                "mtime" if mtime.is_none() => {
                    let (val, after_num) = scan_finite_f64(text, bytes, pos)?;
                    mtime = Some(val);
                    pos = after_num;
                }
                "size" if size.is_none() => {
                    let (val, after_num) = scan_u64(text, bytes, pos)?;
                    size = Some(val);
                    pos = after_num;
                }
                "words" if words.is_none() => {
                    let (val, after_num) = scan_u64(text, bytes, pos)?;
                    words = Some(val);
                    pos = after_num;
                }
                _ => return None,
            }
            pos = skip_ws(bytes, pos);
            if pos >= len {
                return None;
            }
            match bytes[pos] {
                b',' => pos = skip_ws(bytes, pos + 1),
                b'}' => {
                    pos = skip_ws(bytes, pos + 1);
                    break;
                }
                _ => return None,
            }
        }

        let entry = Entry {
            mtime: mtime?,
            size: size?,
            words: words?,
        };
        entries.insert(key.to_owned(), CachedEntry::Typed(entry));
        if pos >= len {
            return None;
        }
        match bytes[pos] {
            b',' => pos = skip_ws(bytes, pos + 1),
            b'}' => return (skip_ws(bytes, pos + 1) == len).then_some(entries),
            _ => return None,
        }
    }
}

/// Advances `pos` past any RFC 8259 JSON whitespace bytes.
fn skip_ws(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\n' | b'\r' | b'\t') {
        pos += 1;
    }
    pos
}

/// Scans an unescaped JSON string literal with no control characters.
fn scan_plain_str<'a>(text: &'a str, bytes: &[u8], pos: usize) -> Option<(&'a str, usize)> {
    if pos >= bytes.len() || bytes[pos] != b'"' {
        return None;
    }
    let start = pos + 1;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return Some((&text[start..i], i + 1));
        }
        if b == b'\\' || b < 0x20 {
            return None;
        }
        i += 1;
    }
    None
}

/// Scans a non-negative canonical JSON integer fitting in `u64`.
fn scan_u64(text: &str, bytes: &[u8], pos: usize) -> Option<(u64, usize)> {
    let start = pos;
    let mut i = pos;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start || i - start > 20 {
        return None;
    }
    // Reject leading zeroes like `01`, and reject float syntax like `1.0` / `1e2`.
    if i - start > 1 && bytes[start] == b'0' {
        return None;
    }
    if i < bytes.len() && matches!(bytes[i], b'.' | b'e' | b'E') {
        return None;
    }
    let val = text[start..i].parse::<u64>().ok()?;
    Some((val, i))
}

/// Scans a finite RFC 8259 JSON floating-point literal (requiring `.` or
/// `e`/`E`) as `f64`. Bare integers return `None` so callers fall back to
/// exact `Value::Int` comparison in [`equals_float`].
fn scan_finite_f64(text: &str, bytes: &[u8], pos: usize) -> Option<(f64, usize)> {
    let start = pos;
    let mut i = pos;
    if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'0' {
        i += 1;
        if i < bytes.len() && bytes[i].is_ascii_digit() {
            return None;
        }
    } else if bytes[i].is_ascii_digit() {
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    } else {
        return None;
    }
    let mut has_dot_or_exp = false;
    if i < bytes.len() && bytes[i] == b'.' {
        has_dot_or_exp = true;
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac_start {
            return None;
        }
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        has_dot_or_exp = true;
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return None;
        }
    }
    if !has_dot_or_exp || i - start > 64 {
        return None;
    }
    let val = text[start..i].parse::<f64>().ok()?;
    val.is_finite().then_some((val, i))
}

/// Formats `entries` into byte-for-byte identical indented, sorted JSON as
/// `json::dumps(..., indent=2, sort_keys=true) + "\n"`, bypassing the
/// intermediate `Value` AST whenever every entry is canonical.
fn format_cache_json(entries: &HashMap<String, CachedEntry>) -> String {
    if entries.is_empty() {
        return "{}\n".to_owned();
    }
    let mut ordered: Vec<(&str, Entry)> = Vec::with_capacity(entries.len());
    for (key, entry) in entries {
        let CachedEntry::Typed(typed) = entry else {
            let dict = Value::Dict(
                entries
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_value()))
                    .collect(),
            );
            return json::dumps(
                &dict,
                DumpOptions {
                    indent: Some(2),
                    sort_keys: true,
                    ..DumpOptions::default()
                },
            ) + "\n";
        };
        ordered.push((key.as_str(), *typed));
    }
    ordered.sort_unstable_by_key(|(key, _)| *key);
    let mut out = String::with_capacity(ordered.len() * 96 + 4);
    out.push_str("{\n");
    let last = ordered.len() - 1;
    for (index, (key, entry)) in ordered.into_iter().enumerate() {
        out.push_str("  ");
        if key
            .bytes()
            .all(|b| (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\')
        {
            out.push('"');
            out.push_str(key);
            out.push('"');
        } else {
            out.push_str(&json::dumps(
                &Value::Str(key.to_owned()),
                DumpOptions::default(),
            ));
        }
        let mtime = float::py_float_repr(entry.mtime);
        let size = entry.size;
        let words = entry.words;
        // A write to a String cannot fail.
        let _ = write!(
            out,
            ": {{\n    \"mtime\": {mtime},\n    \"size\": {size},\n    \"words\": {words}\n  }}"
        );
        if index < last {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("}\n");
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
    fn fresh(&self, file: &Surveyed) -> Option<u64> {
        match self.entries.get(&file.key)? {
            CachedEntry::Typed(entry) => {
                (entry.mtime == file.mtime && entry.size == file.size && entry.words <= file.size)
                    .then_some(entry.words)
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
    /// Each file, and whether it is a folder's index.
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
        self.files.push((RelativePath::walked(index), true));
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
        let asked = parallel::map_owned(self.files, context, |(path, index)| {
            Ok::<_, Interrupted>(surveyed(root, path, index))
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
/// survey asks for it: an index through a link, and a page only where it
/// is no link. `None` where it is gone or is no file.
fn surveyed(root: &Path, path: RelativePath, index: bool) -> Option<Surveyed> {
    let absolute = root.join(path.as_str());
    let metadata = if index {
        fs::metadata(&absolute)
    } else {
        fs::symlink_metadata(&absolute)
    }
    .ok()
    .filter(Metadata::is_file)?;
    let key = unicode::nfc(path.as_str()).into_owned();
    Some(Surveyed {
        path,
        key,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that the direct JSON formatter produces byte-for-byte identical
    /// output to `wiki_pytext::json::dumps` (indent 2, sorted keys) across
    /// ASCII, Unicode, escaped keys, empty caches, and caches containing raw
    /// fallback entries.
    #[test]
    fn fast_cache_format_matches_json_dumps_byte_for_byte() {
        let mut entries = HashMap::new();
        entries.insert(
            "notes/alpha.md".to_owned(),
            CachedEntry::Typed(Entry {
                mtime: 1_700_000_000.5,
                size: 128,
                words: 19,
            }),
        );
        entries.insert(
            "café/\"quoted\"\\page.md".to_owned(),
            CachedEntry::Typed(Entry {
                mtime: 1_700_000_001.0,
                size: 42,
                words: 0,
            }),
        );

        let expected_ast = Value::Dict(
            entries
                .iter()
                .map(|(key, entry)| (key.clone(), entry.to_value()))
                .collect(),
        );
        let expected = json::dumps(
            &expected_ast,
            DumpOptions {
                indent: Some(2),
                sort_keys: true,
                ..DumpOptions::default()
            },
        ) + "\n";

        assert_eq!(format_cache_json(&entries), expected);
        assert_eq!(format_cache_json(&HashMap::new()), "{}\n");

        // Adding a raw hand-edited entry preserves its exact fields verbatim.
        let mut mixed = entries;
        mixed.insert(
            "hand/edited.md".to_owned(),
            CachedEntry::Raw(Value::Dict(vec![
                ("extra".to_owned(), Value::Bool(true)),
                ("mtime".to_owned(), Value::Int(Int::from(10_u64))),
                ("size".to_owned(), Value::Float(1.0)),
                ("words".to_owned(), Value::Int(Int::from(1_u64))),
            ])),
        );
        let mixed_expected = json::dumps(
            &Value::Dict(
                mixed
                    .iter()
                    .map(|(key, entry)| (key.clone(), entry.to_value()))
                    .collect(),
            ),
            DumpOptions {
                indent: Some(2),
                sort_keys: true,
                ..DumpOptions::default()
            },
        ) + "\n";
        assert_eq!(format_cache_json(&mixed), mixed_expected);
    }

    /// Checks that the fast scanner round-trips canonical caches and returns
    /// `None` on non-canonical or invalid JSON (including bare integer `mtime`
    /// values above `2^53`) so the caller falls back to `wiki_pytext::json::loads`.
    #[test]
    fn fast_cache_parser_round_trips_and_falls_back_on_edge_cases() {
        let mut entries = HashMap::new();
        entries.insert(
            "a/b.md".to_owned(),
            CachedEntry::Typed(Entry {
                mtime: 1_700_000_000.25,
                size: 512,
                words: 80,
            }),
        );
        let text = format_cache_json(&entries);
        let parsed = parse_fast_cache(&text).expect("canonical JSON should parse on the fast path");
        assert_eq!(parsed.len(), 1);
        assert!(matches!(
            parsed.get("a/b.md"),
            Some(CachedEntry::Typed(Entry {
                mtime,
                size: 512,
                words: 80,
            })) if (*mtime - 1_700_000_000.25).abs() < f64::EPSILON
        ));
        assert!(parse_fast_cache("{}\n").is_some_and(|map| map.is_empty()));
        assert!(
            parse_fast_cache(r#"{"a.md": {"mtime": -1.5e+2, "size": 1, "words": 0}}"#).is_some()
        );
        assert!(
            parse_fast_cache(r#"{"a.md": {"mtime": 0.0e-1, "size": 1, "words": 0}}"#).is_some()
        );

        for edge in [
            r#"{"a.md": {"mtime": 9007199254740993, "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime": 0, "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime": +1.0, "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime": 01.0, "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime": 1., "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime": 1e, "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime": 1.0e+, "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime": -"#,
            r#"{"a.md": {"mtime": 1.0, "size": 1.0, "words": 1}}"#,
            r#"{"a.md": {"mtime": 1.0, "size": 01, "words": 1}}"#,
            r#"{"a.md": {"mtime": 1.0, "size": 1, "words": true}}"#,
            r#"{"a.md": {"mtime": 1.0, "size": 1, "extra": 0}}"#,
            r#"{"a.md": {"mtime": 1.0, "size": 1}}"#,
            r#"{"a.md" {"mtime": 1.0, "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime" 1.0, "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime": 1.0 "size": 1, "words": 1}}"#,
            r#"{"a.md": {"mtime": 1.0"#,
            r#"{"a.md": {"mtime": 1.0, "size": 1, "words": 1}"#,
            r#"{"a.md": {"mtime": 1.0, "size": 1, "words": 1} x"#,
            r#"{"unterminated"#,
            r#"{"\ud800": {"mtime": 1.0, "size": 1, "words": 1}}"#,
            "[]",
        ] {
            assert!(
                parse_fast_cache(edge).is_none(),
                "edge case should fall back: {edge}"
            );
        }

        let mut raw_cache = Cache::default();
        raw_cache
            .entries
            .insert("a.md".to_owned(), CachedEntry::Raw(Value::Null));
        let surveyed = Surveyed {
            path: RelativePath::walked("a.md".to_owned()),
            key: "a.md".to_owned(),
            mtime: 1.0,
            size: 1,
        };
        assert_eq!(raw_cache.fresh(&surveyed), None);
    }

    /// Checks that `count_into_cache` preserves an existing fresh entry when
    /// an earlier NFC-colliding path with the same key was recounted, matching
    /// `count()`.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes temporary pages in a fresh tempdir"
    )]
    fn count_into_cache_preserves_fresh_entry_on_nfc_key_collision() -> anyhow::Result<()> {
        let running = std::sync::atomic::AtomicBool::new(false);
        let context = Context::new(&running);
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("first.md"), "one two three\n")?;
        fs::write(root.join("second.md"), "alpha beta\n")?;

        let mut cache = Cache::default();
        cache.entries.insert(
            "cafe.md".to_owned(),
            CachedEntry::Typed(Entry {
                mtime: 200.0,
                size: 11,
                words: 2,
            }),
        );
        let survey = Survey {
            files: vec![
                Surveyed {
                    path: RelativePath::walked("first.md".to_owned()),
                    key: "cafe.md".to_owned(),
                    mtime: 100.0,
                    size: 14,
                },
                Surveyed {
                    path: RelativePath::walked("second.md".to_owned()),
                    key: "cafe.md".to_owned(),
                    mtime: 200.0,
                    size: 11,
                },
            ],
            stopped: None,
        };
        let (counts, changed) = count_into_cache(root, survey, &mut cache, context)?;
        assert!(changed);
        assert_eq!(counts.get("cafe.md"), Some(&2));
        assert!(matches!(
            cache.entries.get("cafe.md"),
            Some(CachedEntry::Typed(Entry {
                mtime,
                size: 11,
                words: 2,
            })) if (*mtime - 200.0).abs() < f64::EPSILON
        ));
        Ok(())
    }
}
