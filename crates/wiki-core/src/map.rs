//! The `map` operation, v1's `Wiki.map` with `_map_folder`,
//! `_category_matches`, `_parse_category` and `_warn_markerless_index`: a
//! tree of the wiki drawn from its indexes' rows, each line an entry with
//! its word count and its description.
//!
//! The rows lead the tree, not the file system: a folder is reached where a
//! row of its parent's index links it and the parent holds it, so a row
//! whose entry is gone shows as broken and leads nowhere.
//!
//! Each folder the rows reach is read once: its index, parsed, and its
//! listing, with what the file system answers for each row. [`Indexes`]
//! holds them, and gathers them a level of the tree at a time, each level's
//! reads in parallel. The two passes v1 makes over the rows, the category
//! filter's and the render's, then read what it holds, and meet a failure
//! of a folder where v1 meets it, so a run reports the failure v1 reports.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::mem;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::LazyLock;

use wiki_format::Link;
use wiki_pytext::json::Int;
use wiki_pytext::path::PurePath;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::context::Context;
use crate::context::Interrupted;
use crate::counts;
use crate::counts::Counts;
use crate::counts::CountsError;
use crate::marker;
use crate::name;
use crate::name::ReadRootNameError;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::parallel;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::MapPolicy;
use crate::settings::Settings;
use crate::timing::Stage;
use crate::walk::Folder;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::WalkError;

/// A row's label with a category: the category in brackets, a space and
/// the name.
pub static CATEGORY_LABEL: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"^\[([^\]]+)\] (.+)$", Flags::default())
        .expect("the gateway should compile the label of a category")
});

/// The label of the row that links a folder's parent.
const PARENT: &str = "..";

/// The desc of a row v1 writes where none is given, which `map` leaves out.
const PLACEHOLDER: &str = "...";

/// How deep the two passes go into the tree before they stop, as Python
/// stops v1's recursion a few levels sooner (D14): only rows that lead back
/// to a folder above them reach it.
const RECURSION_LIMIT: usize = 1_000;

/// What `map` shows and how, as v1's `map` takes it.
#[derive(Debug, Clone, Default)]
pub struct MapOptions {
    /// The deepest level shown below the scope, which shows level 0 alone
    /// at 0; `None` for every level.
    pub depth: Option<u64>,
    /// Whether each line shows its row's description.
    pub desc: bool,
    /// The most characters of a description shown, or the settings' where
    /// `None`.
    pub desc_limit: Option<DescLimit>,
    /// The categories shown, or every entry where `None`; an empty list
    /// shows the entries with no category.
    pub category: Option<Vec<OsString>>,
    /// Whether the pages shown are the Markdown ones or the others; `None`
    /// for both. Folders show either way.
    pub markdown: Option<bool>,
    /// Whether each line shows its word count, which reads the counts.
    pub words: bool,
}

/// The most characters of a description `map` shows, as v1's
/// `desc_limit` takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescLimit {
    /// No cut: v1's -1.
    Uncut,
    /// At most this many.
    At(u64),
}

/// What `map` returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    /// The lines of the tree, with no line break after the last.
    pub text: String,
    /// Whether the scope's index lacks its delimiter, which the
    /// `index_markerless` notice reported: an empty tree is then no sign of
    /// an empty wiki.
    pub markerless: bool,
}

/// Summary metrics of a rendered map (`map --stat`) computed without joining
/// all lines into a single string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapStat {
    /// Line count matching Python `splitlines()`.
    pub lines: usize,
    /// Unicode code-point count matching Python `len()`.
    pub chars: usize,
    /// Whitespace-separated word count matching Python `split()`.
    pub words: usize,
    /// Whether the scope's index lacks its delimiter.
    pub markerless: bool,
}

/// The failure of [`map`].
#[derive(Debug, thiserror::Error)]
pub enum MapError {
    /// A block of the settings fails its check.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The scope names no folder the map can show.
    #[error(transparent)]
    Scope(ResolveNameError),
    /// The counts cannot be read.
    #[error(transparent)]
    Counts(CountsError),
    /// A folder the rows reach cannot be listed.
    #[error(transparent)]
    Walk(WalkError),
    /// An index cannot be read.
    #[error(transparent)]
    Read(ReadError),
    /// The name of a scope with no index cannot be read.
    #[error(transparent)]
    RootName(ReadRootNameError),
    /// The rows lead deeper than Python lets v1 follow them, as Python's
    /// `RecursionError` words it.
    #[error("maximum recursion depth exceeded")]
    Recursion,
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ResolveNameError> for MapError {
    fn from(error: ResolveNameError) -> Self {
        match error {
            ResolveNameError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Scope(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<CountsError> for MapError {
    fn from(error: CountsError) -> Self {
        match error {
            CountsError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Counts(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for MapError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

/// Returns the tree of the wiki `listing` lists, as v1's `map` does.
///
/// The settings are checked first, every block; then the scope `name`
/// resolves, the whole wiki where it is empty; then the counts are read
/// where the lines show them, which refreshes their cache. The tree is
/// drawn from the scope's index, a line for each row but its parent's, a
/// folder's lines followed by those of the folder its row links, and a
/// scope with no index is one line that says so. A notice says where an
/// index the tree reads lacks its delimiter: each folder's before its
/// lines, and the scope's once the tree is drawn.
///
/// # Errors
///
/// Returns [`MapError::Settings`] for a block that fails its check,
/// [`MapError::Scope`] for a scope that names no folder, the errors of the
/// counts, [`MapError::Walk`] and [`MapError::Read`] for a folder or an
/// index the rows reach that cannot be read, [`MapError::Recursion`] for
/// rows that lead back above themselves, and [`MapError::Interrupted`]
/// where `context` asks the run to stop. The notices emitted before the
/// failure stay in the [`Run`].
pub fn map(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
) -> Run<Map, MapError> {
    let mut notices = Vec::new();
    let result = mapped_text(listing, settings, name, options, context, &mut notices);
    Run { result, notices }
}

/// Computes the summary metrics of [`map`] (`map --stat`) without keeping all
/// rendered lines in memory simultaneously.
///
/// # Errors
///
/// Returns the same errors and notices as [`map`].
pub fn map_stat(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
) -> Run<MapStat, MapError> {
    let mut notices = Vec::new();
    let result = mapped_stat(listing, settings, name, options, context, &mut notices);
    Run { result, notices }
}

/// Computes Python-equivalent `(lines, chars, words)` metrics for a single
/// contiguous rendered map string `text`.
fn summarize_text(text: &str, markerless: bool) -> MapStat {
    if text.is_empty() {
        return MapStat {
            lines: 0,
            chars: 0,
            words: 0,
            markerless,
        };
    }
    let lines = text::splitlines(text).count();
    let chars = text::len(text);
    let words = text::split(text).count();
    MapStat {
        lines,
        chars,
        words,
        markerless,
    }
}

/// Streaming accumulator for `map --stat` when no category-filter rollback is
/// needed, avoiding retaining the full rendered text in memory while matching
/// Python's `splitlines()` / `split()` semantics on every Unicode line break.
#[derive(Default)]
struct StatSink {
    /// Count of rendered rows pushed so far.
    rows: usize,
    /// Total Unicode scalar count including `\n` separators between rows.
    chars: usize,
    /// Total whitespace-separated word count across all rows.
    words: usize,
    /// Reusable single-line scratch buffer.
    line_buf: String,
    /// Count of Python line breaks seen across the joined output so far.
    breaks: usize,
    /// Whether the most recently seen character was a lone `\r` that could
    /// pair with the next `\n` join separator into a single `\r\n` break.
    prev_ended_cr: bool,
    /// Whether the joined output so far ends with a Python line break.
    ended_with_break: bool,
}

impl StatSink {
    /// Records one rendered row already formatted into `self.line_buf`.
    fn commit_row(&mut self) {
        if self.rows > 0 {
            self.chars += 1;
            if !self.prev_ended_cr {
                self.breaks += 1;
            }
            self.ended_with_break = true;
            self.prev_ended_cr = false;
        }
        self.rows += 1;
        self.chars += text::len(&self.line_buf);
        self.words += text::split(&self.line_buf).count();
        if !self.line_buf.is_empty() {
            if !self
                .line_buf
                .contains(|c: char| unicode::LINE_BREAK.contains(c))
            {
                self.ended_with_break = false;
                self.prev_ended_cr = false;
            } else {
                let mut chars = self.line_buf.chars().peekable();
                while let Some(c) = chars.next() {
                    if c == '\r' && chars.peek() == Some(&'\n') {
                        let _ = chars.next();
                        self.breaks += 1;
                        self.ended_with_break = true;
                        self.prev_ended_cr = false;
                    } else if unicode::LINE_BREAK.contains(c) {
                        self.breaks += 1;
                        self.ended_with_break = true;
                        self.prev_ended_cr = c == '\r';
                    } else {
                        self.ended_with_break = false;
                        self.prev_ended_cr = false;
                    }
                }
            }
        }
        self.line_buf.clear();
    }

    /// Finalizes accumulated metrics into a [`MapStat`].
    fn finish(self, markerless: bool) -> MapStat {
        let lines = if self.chars == 0 {
            0
        } else if self.ended_with_break {
            self.breaks
        } else {
            self.breaks + 1
        };
        MapStat {
            lines,
            chars: self.chars,
            words: self.words,
            markerless,
        }
    }
}

/// Output destination for recursive map rendering: either a single contiguous
/// text buffer (supporting O(1) truncation rollback for category filters) or a
/// zero-retention stat accumulator.
enum RenderSink {
    /// Single contiguous output buffer for `map`.
    Text {
        /// Rendered lines separated by `\n`.
        buf: String,
        /// Number of lines currently in `buf`.
        rows: usize,
    },
    /// Streaming accumulator for `map --stat` (when `category` is `None`).
    Stat(StatSink),
}

impl RenderSink {
    /// Creates a new text sink.
    fn text() -> Self {
        Self::Text {
            buf: String::new(),
            rows: 0,
        }
    }

    /// Creates a new streaming stat sink.
    fn stat() -> Self {
        Self::Stat(StatSink::default())
    }

    /// Returns a rollback checkpoint `(byte_len, row_count)` for text sinks.
    fn checkpoint(&self) -> (usize, usize) {
        match self {
            Self::Text { buf, rows } => (buf.len(), *rows),
            Self::Stat(stat) => (0, stat.rows),
        }
    }

    /// Restores a text sink back to `checkpoint`.
    fn rollback(&mut self, checkpoint: (usize, usize)) {
        match self {
            Self::Text { buf, rows } => {
                buf.truncate(checkpoint.0);
                *rows = checkpoint.1;
            }
            Self::Stat(_) => unreachable!("stat sink does not support rollback"),
        }
    }

    /// Returns the number of rows currently committed.
    fn row_count(&self) -> usize {
        match self {
            Self::Text { rows, .. } => *rows,
            Self::Stat(stat) => stat.rows,
        }
    }

    /// Opens a new row and returns a mutable buffer to format the row into.
    fn begin_row(&mut self) -> &mut String {
        match self {
            Self::Text { buf, rows } => {
                if *rows > 0 {
                    buf.push('\n');
                }
                *rows += 1;
                buf
            }
            Self::Stat(stat) => {
                stat.line_buf.clear();
                &mut stat.line_buf
            }
        }
    }

    /// Commits the row opened by [`Self::begin_row`].
    fn end_row(&mut self) {
        if let Self::Stat(stat) = self {
            stat.commit_row();
        }
    }
}

/// Prepares validated settings, scope, counts, and gathered indexes for [`map`]
/// and [`map_stat`].
fn prepare_map<'s>(
    listing: &mut Listing<'_>,
    settings: &'s Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(&'s MapPolicy, RelativePath, Counts, Indexes), MapError> {
    settings.validate().map_err(MapError::Settings)?;
    let policy = settings.map().map_err(MapError::Settings)?;
    let scope = if name.is_empty() {
        RelativePath::root()
    } else {
        let Run {
            result,
            notices: resolved,
        } = name::resolve_folder(listing, name, context);
        notices.extend(resolved);
        result?
    };
    let counts = if options.words {
        let Run {
            result,
            notices: counted,
        } = counts::load_counts(listing, None, context);
        notices.extend(counted);
        result?
    } else {
        Counts::new()
    };
    let mut indexes = Indexes::new();
    let reach = if options.category.is_some() {
        None
    } else {
        options.depth
    };
    let gathered = context.time(
        || Stage::Read,
        || indexes.gather(listing, scope.as_str(), reach, context),
    );
    notices.extend(gathered.notices);
    gathered.result?;
    Ok((policy, scope, counts, indexes))
}

/// Draws the tree's contiguous text as [`map`] does, pushing each notice onto
/// `notices` as it is emitted.
fn mapped_text(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Map, MapError> {
    let (policy, scope, counts, mut indexes) =
        prepare_map(listing, settings, name, options, context, notices)?;
    let rendered = context.time(
        || Stage::Rules,
        || {
            render_to_sink(
                listing,
                &mut indexes,
                scope.as_str(),
                options,
                policy,
                &counts,
                context,
                RenderSink::text(),
            )
        },
    );
    notices.extend(rendered.notices);
    rendered.result.map(|(sink, markerless)| match sink {
        RenderSink::Text { buf, .. } => Map {
            text: buf,
            markerless,
        },
        RenderSink::Stat(_) => unreachable!("text render uses a text sink"),
    })
}

/// Computes `map --stat` directly through a streaming sink when unfiltered, or
/// via the single contiguous buffer when category filtering requires rollback.
fn mapped_stat(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<MapStat, MapError> {
    let (policy, scope, counts, mut indexes) =
        prepare_map(listing, settings, name, options, context, notices)?;
    let sink = if options.category.is_some() {
        RenderSink::text()
    } else {
        RenderSink::stat()
    };
    let rendered = context.time(
        || Stage::Rules,
        || {
            render_to_sink(
                listing,
                &mut indexes,
                scope.as_str(),
                options,
                policy,
                &counts,
                context,
                sink,
            )
        },
    );
    notices.extend(rendered.notices);
    rendered.result.map(|(sink, markerless)| match sink {
        RenderSink::Stat(stat) => stat.finish(markerless),
        RenderSink::Text { buf, .. } => summarize_text(&buf, markerless),
    })
}

/// The indexes of the folders the rows reach, each read once.
#[derive(Debug, Default)]
pub struct Indexes {
    /// Each folder read so far, by its path below the root as the row that
    /// reaches it spells it.
    folders: HashMap<String, Indexed>,
}

/// What a folder held when it was read.
///
/// A failure is taken out when a pass meets it, which ends the run.
#[derive(Debug)]
struct Indexed {
    /// Whether its index is a file.
    index_file: bool,
    /// The failure of its listing, where its index is a file and the
    /// listing failed.
    failed_listing: Option<WalkError>,
    /// Its index, where it is a file and was read: `None` where it is gone.
    index: Result<Option<Arc<Parsed>>, ReadError>,
}

/// Which comes first in the read of a folder: its listing or its index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    /// The index, as v1 reads the scope's.
    ReadFirst,
    /// The listing, as v1 lists a folder a row reaches before its index.
    ListFirst,
}

/// An index as the rows of the tree read it.
#[derive(Debug)]
struct Parsed {
    /// Whether it lacks its delimiter where its folder holds an entry a row
    /// would link, as [`marker::index_missing_marker`] judges it.
    markerless: bool,
    /// Its rows, less its parent's, each with what the file system answers
    /// for it.
    rows: Vec<Row>,
}

/// Mutually exclusive page or folder payload of one index [`Row`].
#[derive(Debug)]
enum RowKind {
    /// A non-folder row, holding the resolved Markdown page path below the
    /// root when its target names one.
    Page {
        /// The Markdown page its target names, below the root, where it names
        /// one.
        path: Option<Box<str>>,
    },
    /// A folder row, holding the child folder path below the root and whether
    /// that folder holds its index as a file.
    Folder {
        /// The folder it links, below the root as the row spells it (empty
        /// when broken or linking the root).
        child: Box<str>,
        /// Whether the child folder holds its index as a file.
        has_index: bool,
    },
}

/// One row of an index, stored compactly to minimize heap headers at 100k+
/// pages while preserving exact rendering fields.
#[derive(Debug)]
struct Row {
    /// Full link label; slice `[1..1 + category_len]` (when `category_len > 0`)
    /// recovers `category` without an extra heap allocation.
    label: Box<str>,
    /// Byte length of the category inside `label` (`0` when uncategorized).
    category_len: usize,
    /// Its description.
    desc: Box<str>,
    /// Its target, which keys a file that is no page.
    target: Box<str>,
    /// Whether no entry of the folder answers to its target: the row leads
    /// nowhere.
    broken: bool,
    /// Page-specific or folder-specific metadata.
    kind: RowKind,
}

impl Row {
    /// Returns the category of this row's label, or `""` when uncategorized.
    fn category(&self) -> &str {
        if self.category_len == 0 {
            ""
        } else {
            &self.label[1..1 + self.category_len]
        }
    }

    /// Returns whether this row links a folder.
    fn is_folder(&self) -> bool {
        matches!(self.kind, RowKind::Folder { .. })
    }

    /// Returns the Markdown page path below the root for a page row.
    fn page(&self) -> Option<&str> {
        match &self.kind {
            RowKind::Page { path } => path.as_deref(),
            RowKind::Folder { .. } => None,
        }
    }

    /// Returns the child folder path below the root for a folder row.
    fn child(&self) -> &str {
        match &self.kind {
            RowKind::Folder { child, .. } => child,
            RowKind::Page { .. } => "",
        }
    }

    /// Returns whether a folder row's target folder holds an `_index.md` file.
    fn child_index(&self) -> bool {
        matches!(
            self.kind,
            RowKind::Folder {
                has_index: true,
                ..
            }
        )
    }
}

impl Indexes {
    /// Returns no folder read.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads each folder the rows reach from the folder `scope` below the
    /// root, a level of the tree at a time: down to `reach` levels below
    /// it, or every level where `None`. A folder already read is not read
    /// again.
    ///
    /// Each level's folders are listed in turn, and their indexes read and
    /// their rows asked about in parallel. A folder whose index is no file
    /// is neither listed nor read, as v1 lists a folder only once it has an
    /// index to read. The scope's index is read before the scope is listed,
    /// as v1 reads it, so an index that fails to read asks git nothing. A
    /// failure to read is kept with its folder, for the pass that reaches
    /// the folder to meet where v1 meets it.
    ///
    /// # Errors
    ///
    /// Returns [`Interrupted`] where `context` asks the run to stop. The
    /// notices of the listings stay in the [`Run`].
    pub fn gather(
        &mut self,
        listing: &mut Listing<'_>,
        scope: &str,
        reach: Option<u64>,
        context: Context<'_>,
    ) -> Run<(), Interrupted> {
        let mut notices = Vec::new();
        let result = self.gathered(listing, scope, reach, context, &mut notices);
        Run { result, notices }
    }

    /// Reads the folders as [`Indexes::gather`] does, and pushes each
    /// notice onto `notices` as it is emitted.
    fn gathered(
        &mut self,
        listing: &mut Listing<'_>,
        scope: &str,
        reach: Option<u64>,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Interrupted> {
        let mut level = vec![scope.to_owned()];
        let mut depth = 0;
        while !level.is_empty() {
            let mut seen = HashSet::new();
            let fresh: Vec<String> = level
                .into_iter()
                .filter(|folder| !self.folders.contains_key(folder) && seen.insert(folder.clone()))
                .collect();
            // v1 reads the scope's index before it lists the scope, and lists
            // a folder a row reaches before it reads that folder's index.
            let order = if depth == 0 {
                Order::ReadFirst
            } else {
                Order::ListFirst
            };
            self.read(listing, &fresh, order, context, notices)?;
            level = Vec::new();
            if reach.is_none_or(|reach| depth < reach) {
                for folder in &fresh {
                    if let Ok(Some(parsed)) = &self.folders[folder].index {
                        level.extend(
                            parsed
                                .rows
                                .iter()
                                .filter(|row| row.is_folder() && !row.broken)
                                .map(|row| row.child().to_owned()),
                        );
                    }
                }
            }
            depth += 1;
        }
        Ok(())
    }

    /// Returns whether the index of each of `folders` below the root of
    /// `listing` is a file: the first step of a read of them, which a
    /// folder whose index is no file ends, as v1 lists a folder only once
    /// it has an index to read.
    ///
    /// # Errors
    ///
    /// Returns [`Interrupted`] where `context` asks the run to stop.
    pub fn probe(
        listing: &Listing<'_>,
        folders: &[String],
        context: Context<'_>,
    ) -> Result<Vec<bool>, Interrupted> {
        let root = listing.root();
        parallel::map(folders, context, |folder| {
            Ok::<_, Interrupted>(is_file(&root.join(index_of(folder))))
        })
    }

    /// Reads each of `folders` whose index `probed` found a file, as the
    /// step of a read after [`Indexes::probe`]: each folder is listed in
    /// turn, and the indexes read and their rows asked about in parallel.
    /// The two steps stand apart so a test can change the tree between
    /// them, as v1's tests do.
    ///
    /// # Errors
    ///
    /// Returns [`Interrupted`] where `context` asks the run to stop. The
    /// notices of the listings stay in the [`Run`].
    pub fn read_probed(
        &mut self,
        listing: &mut Listing<'_>,
        folders: &[String],
        probed: &[bool],
        context: Context<'_>,
    ) -> Run<(), Interrupted> {
        let mut notices = Vec::new();
        let result = self.list_and_parse(
            listing,
            folders,
            probed,
            Order::ListFirst,
            context,
            &mut notices,
        );
        Run { result, notices }
    }

    /// Reads each of `folders` as [`Indexes::probe`] and then
    /// [`Indexes::read_probed`] do, in the order `order` names, and pushes
    /// each notice of their listings onto `notices`.
    fn read(
        &mut self,
        listing: &mut Listing<'_>,
        folders: &[String],
        order: Order,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Interrupted> {
        let probed = Self::probe(listing, folders, context)?;
        self.list_and_parse(listing, folders, &probed, order, context, notices)
    }

    /// Reads each of `folders` as [`Indexes::read_probed`] does, in the
    /// order `order` names, and pushes each notice of their listings onto
    /// `notices`.
    ///
    /// Where the index is read first, an index that fails to read or is
    /// gone leaves its folder unlisted, so the read asks git nothing.
    fn list_and_parse(
        &mut self,
        listing: &mut Listing<'_>,
        folders: &[String],
        probed: &[bool],
        order: Order,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Interrupted> {
        let root = listing.root().to_path_buf();
        let mut listed = Vec::with_capacity(folders.len());
        // the text of each index read before its folder's listing
        let mut read = Vec::with_capacity(folders.len());
        for (folder, &index_file) in folders.iter().zip(probed) {
            let text = (index_file && order == Order::ReadFirst).then(|| read_index(&root, folder));
            read.push(text);
            if !index_file || matches!(read.last(), Some(Some(Err(_) | Ok(None)))) {
                listed.push(None);
                continue;
            }
            let path = RelativePath::new(folder.as_str())
                .expect("a folder a row reaches should be a path below the root");
            let Run {
                result,
                notices: found,
            } = listing.find_entries(&path, context);
            notices.extend(found);
            if let Err(WalkError::Interrupted(interrupted)) = result {
                return Err(interrupted);
            }
            listed.push(Some(result));
        }
        let items: Vec<_> = folders
            .iter()
            .zip(probed)
            .zip(&listed)
            .zip(&read)
            .map(|(((folder, &index_file), listed), text)| {
                let entries = listed
                    .as_ref()
                    .and_then(|result| result.as_ref().ok()?.as_ref());
                (folder, index_file, entries, text.as_ref())
            })
            .collect();
        let parsed = parallel::map(&items, context, |&(folder, index_file, entries, text)| {
            let parsed = match text {
                Some(Ok(Some(text))) => Ok(Some(parse_text(&root, folder, text, entries))),
                // A failed read is taken from its text below.
                Some(_) => Ok(None),
                None if index_file => parse(&root, folder, entries),
                None => Ok(None),
            };
            Ok::<_, Interrupted>(parsed.map(|parsed| parsed.map(Arc::new)))
        })?;
        for ((((folder, &index_file), listed), index), text) in
            folders.iter().zip(probed).zip(listed).zip(parsed).zip(read)
        {
            let index = match text {
                Some(Err(error)) => Err(error),
                _ => index,
            };
            self.folders.insert(
                folder.clone(),
                Indexed {
                    index_file,
                    failed_listing: listed.and_then(Result::err),
                    index,
                },
            );
        }
        Ok(())
    }
}

/// What the lines of a map show, and how.
struct View<'v> {
    /// The options of the run.
    options: &'v MapOptions,
    /// The wiki's map policy: the indent of a level and the mark of a cut
    /// description.
    policy: &'v MapPolicy,
    /// The most characters of a description shown, or `None` for no cut.
    desc_limit: Option<usize>,
    /// The count of each Markdown file.
    counts: &'v Counts,
    /// The words below each folder.
    folder_words: &'v HashMap<String, u64>,
}

/// Draws the tree from the folder `scope` in the order v1 draws it: the
/// category filter's pass first, where there is a filter, then the lines,
/// then the notice of the scope's index; and pushes each notice onto
/// `notices` as it is emitted.
///
/// A folder `indexes` does not hold is read when a pass reaches it.
///
/// # Errors
///
/// Returns the errors of [`map`] but those of the settings, the scope and
/// the counts.
pub fn render(
    listing: &mut Listing<'_>,
    indexes: &mut Indexes,
    scope: &str,
    options: &MapOptions,
    policy: &MapPolicy,
    counts: &Counts,
    context: Context<'_>,
) -> Run<Map, MapError> {
    let Run { result, notices } = render_to_sink(
        listing,
        indexes,
        scope,
        options,
        policy,
        counts,
        context,
        RenderSink::text(),
    );
    Run {
        result: result.map(|(sink, markerless)| match sink {
            RenderSink::Text { buf, .. } => Map {
                text: buf,
                markerless,
            },
            RenderSink::Stat(_) => unreachable!("render uses a text sink"),
        }),
        notices,
    }
}

/// Renders the map directly into `sink`, shared by [`render`], [`map`], and
/// [`map_stat`].
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper mirrors render()'s inputs plus the output sink"
)]
fn render_to_sink(
    listing: &mut Listing<'_>,
    indexes: &mut Indexes,
    scope: &str,
    options: &MapOptions,
    policy: &MapPolicy,
    counts: &Counts,
    context: Context<'_>,
    mut sink: RenderSink,
) -> Run<(RenderSink, bool), MapError> {
    let mut notices = Vec::new();
    let folder_words = counts::folder_words(counts);
    let view = View {
        options,
        policy,
        desc_limit: desc_limit(options.desc_limit, policy.desc_limit.as_ref()),
        counts,
        folder_words: &folder_words,
    };
    let mut pass = Pass {
        listing,
        indexes,
        context,
        notices: &mut notices,
    };
    let result = (|| {
        let mut matches = HashSet::new();
        if let Some(category) = &options.category {
            pass.category_matches(scope, category, options.markdown, &mut matches, 0)?;
        }
        let mut indent = String::new();
        pass.map_folder(scope, &mut indent, 0, &view, &matches, &mut sink)?;
        let markerless = pass.warn_markerless(scope)?;
        Ok((sink, markerless))
    })();
    Run { result, notices }
}

/// One pass over the rows, which reads what [`Indexes`] holds, and meets a
/// folder's failure where v1 meets it.
struct Pass<'p, 'l> {
    /// The listing of the wiki, for a folder not yet read.
    listing: &'p mut Listing<'l>,
    /// The folders read.
    indexes: &'p mut Indexes,
    /// The run.
    context: Context<'p>,
    /// The notices of the run.
    notices: &'p mut Vec<Notice>,
}

impl Pass<'_, '_> {
    /// Adds to `matches` each folder from `folder` down whose rows show a
    /// line under the category filter `category` and the Markdown filter
    /// `markdown`, as v1's `_category_matches` does, and returns whether
    /// `folder`'s rows show one.
    ///
    /// A page shows where its category matches and the Markdown filter
    /// keeps it, broken or not; a folder shows where its category matches,
    /// or where a folder below it shows. A broken row leads nowhere.
    fn category_matches(
        &mut self,
        folder: &str,
        category: &[OsString],
        markdown: Option<bool>,
        matches: &mut HashSet<String>,
        nesting: usize,
    ) -> Result<bool, MapError> {
        if nesting >= RECURSION_LIMIT {
            return Err(MapError::Recursion);
        }
        let Some(parsed) = self.opened(folder)? else {
            return Ok(false);
        };
        let mut found = false;
        for row in &parsed.rows {
            let matches_category = in_category(row.category(), Some(category));
            if !row.is_folder() {
                if matches_category
                    && markdown.is_none_or(|markdown| markdown == row.page().is_some())
                {
                    found = true;
                }
                continue;
            }
            if matches_category {
                found = true;
            }
            if !row.broken
                && self.category_matches(row.child(), category, markdown, matches, nesting + 1)?
            {
                found = true;
            }
        }
        if found {
            matches.insert(folder.to_owned());
        }
        Ok(found)
    }

    /// Appends the lines of the folder `folder`, at the level `depth` below
    /// the scope and indented by `indent`, directly into `sink`, as v1's
    /// `_map_folder` draws them.
    fn map_folder(
        &mut self,
        folder: &str,
        indent: &mut String,
        depth: u64,
        view: &View<'_>,
        matches: &HashSet<String>,
        sink: &mut RenderSink,
    ) -> Result<(), MapError> {
        if usize::try_from(depth).is_ok_and(|depth| depth >= RECURSION_LIMIT) {
            return Err(MapError::Recursion);
        }
        self.context.check_interrupt()?;
        let Some(parsed) = self.opened(folder)? else {
            // A scope with no index is one line that says so; a folder
            // below it with none has no lines.
            if depth == 0 {
                let path = RelativePath::new(folder)
                    .expect("a folder a row reaches should be a path below the root");
                let name =
                    name::path_to_name(self.listing.root(), &path).map_err(MapError::RootName)?;
                let out = sink.begin_row();
                let _ = write!(out, "{indent}{name}/ (unindexed)");
                sink.end_row();
            }
            return Ok(());
        };
        let category = view.options.category.as_deref();
        let unit = &view.policy.indent;
        for row in &parsed.rows {
            let is_folder = row.is_folder();
            let matches_category = in_category(row.category(), category);
            if !is_folder && !matches_category {
                continue;
            }
            let is_markdown = !is_folder && row.page().is_some();
            if !is_folder
                && view
                    .options
                    .markdown
                    .is_some_and(|markdown| markdown != is_markdown)
            {
                continue;
            }
            let unindexed = is_folder && !row.broken && !row.child_index();
            let checkpoint = sink.checkpoint();
            {
                let out = sink.begin_row();
                out.push_str(indent);
                out.push_str(&row.label);
                if unindexed {
                    out.push_str(" (unindexed)");
                } else if row.broken {
                    out.push_str(" (broken)");
                } else if view.options.words {
                    out.push_str(" (");
                    write_word_label(out, row, view);
                    out.push(')');
                }
                if view.options.desc {
                    write_described(out, &row.desc, view.desc_limit, &view.policy.ellipsis);
                }
            }
            sink.end_row();
            let rows_after_parent = sink.row_count();
            if is_folder
                && !unindexed
                && !row.broken
                && view.options.depth.is_none_or(|limit| depth < limit)
            {
                self.warn_markerless(row.child())?;
                let prev_indent = indent.len();
                indent.push_str(unit);
                let result = self.map_folder(row.child(), indent, depth + 1, view, matches, sink);
                indent.truncate(prev_indent);
                result?;
            }
            // A folder past the depth still shows where a folder below it
            // matches; if neither it nor any rendered/matching descendant
            // matched the filter, roll back the parent line cleanly.
            if is_folder
                && !matches_category
                && sink.row_count() == rows_after_parent
                && (unindexed || row.broken || !matches.contains(row.child()))
            {
                sink.rollback(checkpoint);
            }
        }
        Ok(())
    }

    /// Emits the `index_markerless` notice where the index of the folder
    /// `folder` lacks its delimiter, as v1's `_warn_markerless_index` does,
    /// and returns whether it does.
    ///
    /// The folder is listed before its index is read, so the listing's
    /// failure is met first. A failed read of an index whose folder holds
    /// nothing to link, which v1 meets only in the render, is met here: the
    /// render reads the same folder straight after.
    fn warn_markerless(&mut self, folder: &str) -> Result<bool, MapError> {
        let indexed = self.indexed(folder)?;
        if !indexed.index_file {
            return Ok(false);
        }
        if let Some(error) = indexed.failed_listing.take() {
            return Err(error.into());
        }
        let missing = match mem::replace(&mut indexed.index, Ok(None)) {
            Err(error) => return Err(MapError::Read(error)),
            Ok(index) => {
                let missing = index.as_ref().is_some_and(|parsed| parsed.markerless);
                indexed.index = Ok(index);
                missing
            }
        };
        if missing {
            self.notices.push(Notice::IndexMarkerless {
                path: index_of(folder),
            });
        }
        Ok(missing)
    }

    /// Returns the rows of the index of the folder `folder`, as v1's two
    /// passes open a folder: `None` where its index is no file or is gone;
    /// the failure of the read of its index first, then of its listing.
    fn opened(&mut self, folder: &str) -> Result<Option<Arc<Parsed>>, MapError> {
        let indexed = self.indexed(folder)?;
        if !indexed.index_file {
            return Ok(None);
        }
        let parsed = match mem::replace(&mut indexed.index, Ok(None)) {
            Err(error) => return Err(MapError::Read(error)),
            Ok(None) => return Ok(None),
            Ok(Some(parsed)) => {
                indexed.index = Ok(Some(Arc::clone(&parsed)));
                parsed
            }
        };
        if let Some(error) = indexed.failed_listing.take() {
            return Err(error.into());
        }
        Ok(Some(parsed))
    }

    /// Returns what the folder `folder` held, read now where no pass has
    /// read it, with no folder below it.
    fn indexed(&mut self, folder: &str) -> Result<&mut Indexed, MapError> {
        if !self.indexes.folders.contains_key(folder) {
            self.indexes.read(
                self.listing,
                &[folder.to_owned()],
                Order::ListFirst,
                self.context,
                self.notices,
            )?;
        }
        Ok(self
            .indexes
            .folders
            .get_mut(folder)
            .expect("a folder read should be held"))
    }
}

/// Returns `label` split into its category and its name, as v1's
/// `_parse_category` does: `[store] db/` is `store` and `db/`, and a label
/// with no category is the empty category and the label.
pub(crate) fn parse_category(label: &str) -> (&str, &str) {
    match CATEGORY_LABEL.match_start(label) {
        Some(matched) => (
            matched
                .get(1)
                .expect("the label's category should be its first group"),
            matched
                .get(2)
                .expect("the label's name should be its second group"),
        ),
        None => ("", label),
    }
}

/// Reads the index of the folder `folder` below `root`, listed as
/// `entries`, and asks the file system about each of its rows.
fn parse(root: &Path, folder: &str, entries: Option<&Folder>) -> Result<Option<Parsed>, ReadError> {
    Ok(read_index(root, folder)?.map(|text| parse_text(root, folder, &text, entries)))
}

/// Reads the index of the folder `folder` below `root`, or `None` where it
/// is gone.
fn read_index(root: &Path, folder: &str) -> Result<Option<String>, ReadError> {
    let index = RelativePath::new(index_of(folder))
        .expect("the index of a folder below the root should be a path below it");
    read::current_text(root, &index, None)
}

/// Reads `text`, the index of the folder `folder` below `root`, listed as
/// `entries`, and asks the file system about each of its rows.
fn parse_text(root: &Path, folder: &str, text: &str, entries: Option<&Folder>) -> Parsed {
    let markerless = entries.is_some_and(|entries| marker::index_missing_marker(text, entries));
    let parsed = wiki_format::parse_index(text, marker::DELIMITER);
    let (expected, non_files) = expected_targets(root, folder, entries);
    let rows = parsed
        .links
        .into_iter()
        .filter(|link| link.label != PARENT)
        .map(|link| row(root, link, &expected, &non_files))
        .collect();
    Parsed { markerless, rows }
}

/// Returns the targets the rows of the folder `folder` below `root` are to
/// link, in NFC, as v1's `_build_expected_links` gives them from the
/// folder's listing `entries`, plus the set of literal stem paths already
/// proven not to exist as files so [`row`] can skip redundant stem probes.
fn expected_targets<'e>(
    root: &Path,
    folder: &str,
    entries: Option<&'e Folder>,
) -> (HashSet<Cow<'e, str>>, HashSet<&'e str>) {
    let cap = entries.map_or(1, |e| 1 + e.folders.len() + e.files.len());
    let mut targets = HashSet::with_capacity(cap);
    let mut non_files = HashSet::new();
    if !folder.is_empty() {
        let parent = PurePath::parent_of(folder);
        let parent = if parent == "." { "" } else { parent };
        targets.insert(Cow::Owned(unicode::nfc(&link_of(parent)).into_owned()));
    }
    let Some(entries) = entries else {
        return (targets, non_files);
    };
    for child in &entries.folders {
        targets.insert(Cow::Owned(
            unicode::nfc(&link_of(child.as_str())).into_owned(),
        ));
    }
    for page in &entries.files {
        let path = page.as_str();
        let target = if PurePath::suffix_of(path) == ".md" {
            let stem = &path[..path.len() - 3];
            if !is_file(&root.join(stem)) {
                non_files.insert(stem);
                stem
            } else {
                path
            }
        } else {
            path
        };
        targets.insert(unicode::nfc(target));
    }
    (targets, non_files)
}

/// Returns `link`, a row of an index, with what the file system answers for
/// it, against the targets `expected` the index is to link.
fn row(
    root: &Path,
    link: Link,
    expected: &HashSet<Cow<'_, str>>,
    non_files: &HashSet<&str>,
) -> Row {
    let (category, base) = parse_category(&link.label);
    let category_len = category.len();
    let is_folder = base.ends_with('/');
    let broken = !expected.contains(unicode::nfc(&link.target).as_ref());
    let kind = if is_folder {
        // A row that is not broken links an entry the listing holds, so its
        // target is a plain path below the root; only folder rows read `child`.
        let child = if !broken {
            link.target
                .rfind('/')
                .map_or_else(String::new, |at| link.target[..at].to_owned())
        } else {
            String::new()
        };
        let has_index = !broken && is_file(&root.join(index_of(&child)));
        RowKind::Folder {
            child: child.into_boxed_str(),
            has_index,
        }
    } else {
        let resolved_page = if non_files.contains(link.target.as_str()) {
            let candidate = root.join(format!("{}.md", link.target));
            is_file(&candidate).then_some(candidate)
        } else {
            name::target_page(root, &link.target)
        };
        let path = resolved_page.map(|page| {
            String::from_utf8_lossy(name::relpath(root, &page).as_bytes())
                .into_owned()
                .into_boxed_str()
        });
        RowKind::Page { path }
    };
    Row {
        label: link.label.into_boxed_str(),
        category_len,
        desc: link.desc.into_boxed_str(),
        target: link.target.into_boxed_str(),
        broken,
        kind,
    }
}

/// Returns whether the category `category` of a row passes the filter
/// `filter`: any category where there is none, one of the list's where the
/// list holds any, and no category where it is empty.
fn in_category(category: &str, filter: Option<&[OsString]>) -> bool {
    match filter {
        None => true,
        Some([]) => category.is_empty(),
        Some(categories) => categories
            .iter()
            .any(|wanted| wanted.as_bytes() == category.as_bytes()),
    }
}

/// Appends the word label of a row that is neither broken nor unindexed
/// directly to `out`, matching v1's `(page)` or `(page/tree)` formatting.
fn write_word_label(out: &mut String, row: &Row, view: &View<'_>) {
    let count = |key: &str| {
        view.counts
            .get(unicode::nfc(key).as_ref())
            .copied()
            .unwrap_or_default()
    };
    if row.is_folder() {
        let child = row.child();
        let index = count(&index_of(child));
        // NOTE: v1 keys the folder by `str` of its path below the root,
        // which is `.` for the root itself, and its sums key the root as the
        // empty path: a row that links the root shows no words below it.
        let tree_key = if child.is_empty() { "." } else { child };
        let tree = view
            .folder_words
            .get(unicode::nfc(tree_key).as_ref())
            .copied()
            .unwrap_or_default();
        out.push_str(&wiki_pytext::float::format_words(index));
        out.push('/');
        out.push_str(&wiki_pytext::float::format_words(tree));
        return;
    }
    let key = row.page().unwrap_or(&row.target);
    out.push_str(&wiki_pytext::float::format_words(count(key)));
}

/// Appends `: <desc>` directly to `out` when `desc` is non-empty and not the
/// placeholder, folding whitespace runs to a single space and truncating to
/// `limit` characters with `ellipsis` when needed.
fn write_described(out: &mut String, desc: &str, limit: Option<usize>, ellipsis: &str) {
    if limit == Some(0) {
        return;
    }
    let mut parts = text::split(desc);
    let Some(first) = parts.next() else {
        return;
    };
    let second = parts.next();
    if second.is_none() && first == PLACEHOLDER {
        return;
    }
    out.push_str(": ");
    let start = out.len();
    out.push_str(first);
    if let Some(word) = second {
        out.push(' ');
        out.push_str(word);
        for word in parts {
            out.push(' ');
            out.push_str(word);
        }
    }
    let Some(limit) = limit else {
        return;
    };
    let length = text::len(&out[start..]);
    if length <= limit {
        return;
    }
    let mark = text::len(ellipsis);
    if limit > mark {
        let cut = text::offset(&out[start..], limit - mark);
        out.truncate(start + cut);
        out.push_str(ellipsis);
    } else {
        let cut = text::offset(&out[start..], limit);
        out.truncate(start + cut);
    }
}

/// Returns the most characters of a description shown, from the option
/// `given` or else the policy's `setting`, or `None` for no cut. A count
/// past any length a text holds cuts nothing.
fn desc_limit(given: Option<DescLimit>, setting: Option<&Int>) -> Option<usize> {
    match given {
        Some(DescLimit::Uncut) => None,
        Some(DescLimit::At(count)) => Some(usize::try_from(count).unwrap_or(usize::MAX)),
        None => setting.map(|count| count.as_str().parse().unwrap_or(usize::MAX)),
    }
}

/// Returns the index of the folder `folder` below the root.
fn index_of(folder: &str) -> String {
    if folder.is_empty() {
        INDEX.to_owned()
    } else {
        format!("{folder}/{INDEX}")
    }
}

/// Returns the target a row links the folder `folder` below the root by:
/// its index, less the suffix.
fn link_of(folder: &str) -> String {
    if folder.is_empty() {
        "_index".to_owned()
    } else {
        format!("{folder}/_index")
    }
}

/// Returns whether `path` is a file, through a link.
fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that streaming [`StatSink`] matches [`summarize_text`] across
    /// empty inputs, trailing empty lines, and embedded line separators.
    #[test]
    fn stat_sink_matches_summarize_text_metrics() {
        let check = |rows: &[&str], markerless: bool| {
            let mut sink = StatSink::default();
            for row in rows {
                sink.line_buf.push_str(row);
                sink.commit_row();
            }
            let streamed = sink.finish(markerless);
            let joined = rows.join("\n");
            let exact = summarize_text(&joined, markerless);
            assert_eq!(streamed, exact, "rows={rows:?}");
        };

        check(&[], true);
        check(&[""], false);
        check(&["", ""], false);
        check(&["alpha beta", "gamma"], false);
        check(&["alpha", ""], false);
        check(&["a\r", "b"], false);
        check(&["a\r", ""], false);
        check(&["a\u{2028}"], false);
        check(&["a\u{2028}b", "c"], false);
        check(&["a", "\n"], false);
        check(&["\r"], false);
        check(&["\r", "\n"], false);
        check(&["a\r\nb", "c\u{0085}d", "e"], false);
    }
}
