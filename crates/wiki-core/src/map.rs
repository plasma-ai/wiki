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

use wiki_format::IndexDelimiter;
use wiki_format::Link;
use wiki_pytext::json::Int;
use wiki_pytext::path::PurePath;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::counts;
use crate::counts::Counts;
use crate::counts::CountsError;
use crate::marker;
use crate::name;
use crate::name::ReadRootNameError;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::parallel;
use crate::plan;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::MapPolicy;
use crate::settings::Settings;
use crate::timing::Stage;
use crate::walk;
use crate::walk::Folder;
use crate::walk::INDEX;
use crate::walk::IndexChecks;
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

/// How deep the two recursive passes go before they stop.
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

from_interruptible!(MapError, ResolveNameError, Scope);
from_interruptible!(MapError, CountsError, Counts);
from_interruptible!(MapError, WalkError, Walk);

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
/// a tree that exceeds the depth limit, and [`MapError::Interrupted`]
/// where `context` asks the run to stop. The notices emitted before the
/// failure stay in the [`Run`].
pub fn map(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
) -> Run<Map, MapError> {
    mapped::<Text>(listing, settings, name, options, context)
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
    mapped::<Summary>(listing, settings, name, options, context)
}

/// Receives each visible row in the order the tree shows it.
trait Rows: Default {
    type Output;

    fn row(&mut self, write: impl FnOnce(&mut String));
    fn finish(self, markerless: bool) -> Self::Output;
}

/// The tree, with one newline between adjacent rows.
#[derive(Default)]
struct Text {
    buf: String,
}

impl Rows for Text {
    type Output = Map;

    fn row(&mut self, write: impl FnOnce(&mut String)) {
        if !self.buf.is_empty() {
            self.buf.push('\n');
        }
        write(&mut self.buf);
    }

    fn finish(self, markerless: bool) -> Map {
        Map {
            text: self.buf,
            markerless,
        }
    }
}

/// A size summary needs only one row of scratch space.
#[derive(Default)]
struct Summary {
    buf: String,
    lines: usize,
    chars: usize,
    words: usize,
    /// Does the next separator add a line to the joined text?
    extra_line: bool,
    has_row: bool,
}

impl Rows for Summary {
    type Output = MapStat;

    fn row(&mut self, write: impl FnOnce(&mut String)) {
        self.buf.clear();
        write(&mut self.buf);
        self.chars += usize::from(self.has_row) + text::len(&self.buf);
        self.words += text::split(&self.buf).count();
        self.lines += usize::from(self.extra_line) + text::splitlines(&self.buf).count();
        self.has_row = true;
        // splitlines counts an unterminated last line. A separator after a
        // CR completes a CRLF. Only an empty or otherwise terminated row
        // gains another line when we append the separator.
        self.extra_line = self.buf.is_empty()
            || self
                .buf
                .ends_with(|c| c != '\r' && unicode::LINE_BREAK.contains(c));
    }

    fn finish(self, markerless: bool) -> MapStat {
        MapStat {
            lines: self.lines,
            chars: self.chars,
            words: self.words,
            markerless,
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

/// Runs the same walk and render for the tree and its size summary.
fn mapped<R: Rows>(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
) -> Run<R::Output, MapError> {
    let mut notices = Vec::new();
    let result = (|| {
        let (policy, scope, counts, mut indexes) =
            prepare_map(listing, settings, name, options, context, &mut notices)?;
        let rendered = context.time(
            || Stage::Rules,
            || {
                render_rows::<R>(
                    listing,
                    &mut indexes,
                    scope.as_str(),
                    options,
                    policy,
                    &counts,
                    context,
                )
            },
        );
        notices.extend(rendered.notices);
        rendered.result
    })();
    Run { result, notices }
}

/// The indexes of the folders the rows reach, each read once.
#[derive(Debug, Default)]
pub struct Indexes {
    /// Each folder read so far, by its path as the listing spells it.
    folders: HashMap<String, Indexed>,
    /// Checks index ownership within the folders the rows reach.
    checks: IndexChecks,
}

/// What a folder held when it was read.
///
/// A failure is taken out when a pass meets it, which ends the run.
#[derive(Debug)]
struct Indexed {
    /// The failure of its listing, where its index is a file and the
    /// listing failed.
    failed_listing: Option<WalkError>,
    /// Its index, where it is a file and was read: `None` where it is gone.
    index: Result<Option<Arc<Parsed>>, MapError>,
}

/// What a map found at an index path before listing the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexProbe {
    /// A file, checked for links when it is opened.
    File,
    /// No index, including a directory or a link to one.
    Unindexed,
    /// A link whose target cannot be reached.
    BrokenLink,
    /// A special file such as a FIFO.
    NotFile,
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
    /// The missing or ambiguous delimiter to report when the rows are read.
    warning: Option<IndexDelimiter>,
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
        /// The listed child's path below the root, empty for a broken row.
        child: Box<str>,
        /// Whether the child folder holds its index as a file.
        has_index: bool,
        /// Only the first row for a listed child leads into its subtree.
        first: bool,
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

    /// Returns the folder to visit, keeping repeated labels without expanding
    /// their subtrees again at every level of a damaged index.
    fn child_to_visit(&self) -> Option<&str> {
        match &self.kind {
            RowKind::Folder { child, first, .. } => first.then_some(child),
            RowKind::Page { .. } => None,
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
            let fresh: Vec<String> = level
                .into_iter()
                .filter(|folder| !self.folders.contains_key(folder))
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
                                .filter_map(Row::child_to_visit)
                                .map(str::to_owned),
                        );
                    }
                }
            }
            depth += 1;
        }
        Ok(())
    }

    /// Checks each index before listing its folder. A bad index is kept
    /// for the pass that reaches it, so failures follow row order.
    ///
    /// # Errors
    ///
    /// Returns [`Interrupted`] where `context` asks the run to stop.
    pub fn probe(
        listing: &Listing<'_>,
        folders: &[String],
        context: Context<'_>,
    ) -> Result<Vec<IndexProbe>, Interrupted> {
        let root = listing.root();
        parallel::map(folders, context, |folder| {
            let index = root.join(index_of(folder));
            Ok::<_, Interrupted>(match fs::metadata(&index) {
                Ok(metadata) if metadata.is_file() => IndexProbe::File,
                Ok(metadata) if metadata.is_dir() => IndexProbe::Unindexed,
                Ok(_) => IndexProbe::NotFile,
                Err(error) if walk::is_broken_link(&index, &error) => IndexProbe::BrokenLink,
                Err(_) => IndexProbe::Unindexed,
            })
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
        probed: &[IndexProbe],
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
        probed: &[IndexProbe],
        order: Order,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Interrupted> {
        let root = listing.root().to_path_buf();
        let mut listed = Vec::with_capacity(folders.len());
        // the text of each index read before its folder's listing
        let mut read = Vec::with_capacity(folders.len());
        for (folder, probe) in folders.iter().zip(probed) {
            let text = match probe {
                IndexProbe::File => (order == Order::ReadFirst).then(|| read_index(&root, folder)),
                IndexProbe::Unindexed => Some(Ok(None)),
                IndexProbe::BrokenLink => Some(Err(MapError::Walk(WalkError::IndexBrokenLink {
                    path: index_of(folder).into(),
                }))),
                IndexProbe::NotFile => Some(Err(MapError::Walk(WalkError::IndexNotFile {
                    path: index_of(folder).into(),
                }))),
            };
            read.push(text);
            if matches!(read.last(), Some(Some(Err(_) | Ok(None)))) {
                listed.push(None);
                continue;
            }
            let path = RelativePath::new(folder.as_str())
                .expect("a folder a row reaches should be a path below the root");
            let Run {
                result,
                notices: found,
            } = self.checks.visit(listing, &path, context);
            notices.extend(found);
            if let Err(WalkError::Interrupted(interrupted)) = result {
                return Err(interrupted);
            }
            listed.push(Some(result));
        }
        let items: Vec<_> = folders
            .iter()
            .zip(&listed)
            .zip(&read)
            .map(|((folder, listed), text)| {
                let entries = listed
                    .as_ref()
                    .and_then(|result| result.as_ref().ok()?.as_ref());
                (folder, entries, text.as_ref())
            })
            .collect();
        let parsed = parallel::map(&items, context, |&(folder, entries, text)| {
            let parsed = match text {
                Some(Ok(Some(text))) => Ok(Some(parse_text(&root, folder, text, entries))),
                // A failed read is taken from its text below.
                Some(_) => Ok(None),
                None => parse(&root, folder, entries),
            };
            Ok::<_, Interrupted>(parsed.map(|parsed| parsed.map(Arc::new)))
        })?;
        for (((folder, listed), index), text) in folders.iter().zip(listed).zip(parsed).zip(read) {
            let index = match text {
                Some(Err(error)) => Err(error),
                _ => index,
            };
            self.folders.insert(
                folder.clone(),
                Indexed {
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
    render_rows::<Text>(listing, indexes, scope, options, policy, counts, context)
}

/// Renders each visible row in tree order.
fn render_rows<R: Rows>(
    listing: &mut Listing<'_>,
    indexes: &mut Indexes,
    scope: &str,
    options: &MapOptions,
    policy: &MapPolicy,
    counts: &Counts,
    context: Context<'_>,
) -> Run<R::Output, MapError> {
    let mut sink = R::default();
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
        pass.indexes.checks.verify(pass.listing, context)?;
        Ok(sink.finish(markerless))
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
        self.context.check_interrupt()?;
        let Some(parsed) = self.opened(folder)? else {
            return Ok(false);
        };
        let mut found = false;
        for row in &parsed.rows {
            self.context.check_interrupt()?;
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
            if let Some(child) = row.child_to_visit()
                && self.category_matches(child, category, markdown, matches, nesting + 1)?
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
        sink: &mut impl Rows,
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
                let name = if path.is_root() {
                    name::root_name_from(self.listing.root(), None).map_err(MapError::RootName)?
                } else {
                    name::entry_name(self.listing.root(), &path)
                };
                sink.row(|out| {
                    let _ = write!(out, "{indent}{name}/ (unindexed)");
                });
            }
            return Ok(());
        };
        let category = view.options.category.as_deref();
        let unit = &view.policy.indent;
        for row in &parsed.rows {
            self.context.check_interrupt()?;
            let matches_category = in_category(row.category(), category);
            // The category pass finds matching descendants even below the
            // depth limit. A hidden folder still gives its delimiter notice.
            let visible = if row.is_folder() {
                matches_category || (row.child_index() && matches.contains(row.child()))
            } else {
                matches_category
                    && view
                        .options
                        .markdown
                        .is_none_or(|markdown| markdown == row.page().is_some())
            };
            if visible {
                sink.row(|out| {
                    out.push_str(indent);
                    out.push_str(&row.label);
                    if row.broken {
                        out.push_str(" (broken)");
                    } else if row.is_folder() && !row.child_index() {
                        out.push_str(" (unindexed)");
                    } else if view.options.words {
                        out.push_str(" (");
                        write_word_label(out, row, view);
                        out.push(')');
                    }
                    if view.options.desc {
                        write_described(out, &row.desc, view.desc_limit, &view.policy.ellipsis);
                    }
                });
            }
            if let Some(child) = row.child_to_visit()
                && view.options.depth.is_none_or(|limit| depth < limit)
            {
                self.warn_markerless(child)?;
                if !row.child_index() {
                    continue;
                }
                let prev_indent = indent.len();
                indent.push_str(unit);
                let result = self.map_folder(child, indent, depth + 1, view, matches, sink);
                indent.truncate(prev_indent);
                result?;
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
        if let Some(error) = indexed.failed_listing.take() {
            return Err(error.into());
        }
        let index = mem::replace(&mut indexed.index, Ok(None))?;
        let warning = index.as_ref().and_then(|parsed| parsed.warning);
        indexed.index = Ok(index);
        if let Some(delimiter) = warning {
            let path = index_of(folder);
            self.notices.push(match delimiter {
                IndexDelimiter::Ambiguous(_) => Notice::IndexAmbiguous { path },
                _ => Notice::IndexMarkerless { path },
            });
        }
        Ok(warning.is_some())
    }

    /// Returns the rows of the index of the folder `folder`, as v1's two
    /// passes open a folder: `None` where its index is no file or is gone;
    /// the failure of the read of its index first, then of its listing.
    fn opened(&mut self, folder: &str) -> Result<Option<Arc<Parsed>>, MapError> {
        let indexed = self.indexed(folder)?;
        let Some(parsed) = mem::replace(&mut indexed.index, Ok(None))? else {
            return Ok(None);
        };
        indexed.index = Ok(Some(Arc::clone(&parsed)));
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
fn parse(root: &Path, folder: &str, entries: Option<&Folder>) -> Result<Option<Parsed>, MapError> {
    Ok(read_index(root, folder)?.map(|text| parse_text(root, folder, &text, entries)))
}

/// Reads the index of the folder `folder` below `root`, or `None` where it
/// is gone.
fn read_index(root: &Path, folder: &str) -> Result<Option<String>, MapError> {
    let index = RelativePath::new(index_of(folder))
        .expect("the index of a folder below the root should be a path below it");
    read::current_text(root, &index, None).map_err(MapError::Read)
}

/// Reads `text`, the index of the folder `folder` below `root`, listed as
/// `entries`, and asks the file system about each of its rows.
fn parse_text(root: &Path, folder: &str, text: &str, entries: Option<&Folder>) -> Parsed {
    let mut expected = expected_targets(root, folder, entries);
    let files = expected
        .files
        .iter()
        .map(|(target, path)| (target.to_string(), path.to_string()));
    let folders = expected
        .children
        .values()
        .map(|path| (link_of(path), index_of(path)));
    let (parsed, delimiter) = marker::parse_index(text, folders.chain(files), |path| {
        // Only a listed page can corroborate a disputed break. A child
        // we cannot read supplies no description.
        if PurePath::suffix_of(path) != ".md" {
            return String::new();
        }
        let Ok(page) = read::read_text(root, &RelativePath::walked(path.clone())) else {
            return String::new();
        };
        let Some(block) = wiki_format::parse_page(&page).0 else {
            return String::new();
        };
        block.desc().ok().flatten().unwrap_or_default().into_owned()
    });
    let warning = entries
        .is_some_and(|entries| marker::index_missing_marker(delimiter, entries))
        .then_some(delimiter);
    expected.resolve_aliases(&parsed.links);
    let rows = parsed
        .links
        .into_iter()
        .filter(|link| link.label != PARENT)
        .map(|link| row(root, link, &mut expected))
        .collect();
    Parsed { warning, rows }
}

/// The targets of one index. Only listed child folders can be descended into.
#[derive(Default)]
struct Targets<'e> {
    /// Each file target and its unambiguous alias resolve to the listed spelling.
    files: HashMap<Cow<'e, str>, Cow<'e, str>>,
    /// Each child path and its unambiguous alias resolve to the listed spelling.
    children: HashMap<Cow<'e, str>, &'e str>,
    /// Listed children already linked by a folder row.
    seen: HashSet<&'e str>,
}

impl<'e> Targets<'e> {
    /// Reserve all exact matches before accepting a different spelling, as
    /// update does. Only a missing target with a possible Unicode alias
    /// needs the planner's second pass.
    fn resolve_aliases(&mut self, links: &[Link]) {
        let unicode = self
            .files
            .keys()
            .chain(self.children.keys())
            .any(|key| !key.is_ascii());
        if !links.iter().any(|link| {
            (unicode || !link.target.is_ascii())
                && !self.files.contains_key(link.target.as_str())
                && self.child(&link.target).is_none()
        }) {
            return;
        }
        let expected: Vec<_> = self
            .files
            .keys()
            .map(ToString::to_string)
            .chain(self.children.keys().map(|path| link_of(path)))
            .map(|target| (target, String::new()))
            .collect();
        for (alias, listed) in plan::match_links(links, &expected).aliases {
            if let Some(file) = self.files.get(listed) {
                self.files
                    .insert(Cow::Owned(alias.to_owned()), file.clone());
            } else if let Some(child) = self.child(listed)
                && let Some(path) = alias.strip_suffix("/_index")
            {
                self.children.insert(Cow::Owned(path.to_owned()), child);
            }
        }
    }

    /// A normalized match identifies a listed folder. The row's own spelling
    /// may name a symlink, so always open the path from the listing.
    fn child(&self, target: &str) -> Option<&'e str> {
        let path = target.strip_suffix("/_index")?;
        self.children.get(path).copied()
    }
}

/// Collects the targets the folder's index may link from its listing.
fn expected_targets<'e>(root: &Path, folder: &str, entries: Option<&'e Folder>) -> Targets<'e> {
    let mut targets = Targets {
        files: HashMap::with_capacity(entries.map_or(1, |e| 1 + e.files.len())),
        ..Targets::default()
    };
    if !folder.is_empty() {
        let parent = PurePath::parent_of(folder);
        let parent = if parent == "." { "" } else { parent };
        targets
            .files
            .insert(Cow::Owned(link_of(parent)), Cow::Owned(index_of(parent)));
    }
    let Some(entries) = entries else {
        return targets;
    };
    targets.children.reserve(entries.folders.len());
    for child in &entries.folders {
        let path = child.as_str();
        targets.children.insert(Cow::Borrowed(path), path);
    }
    for page in &entries.files {
        let path = page.as_str();
        let target = if name::links_by_stem(root, page) {
            &path[..path.len() - 3]
        } else {
            path
        };
        targets
            .files
            .insert(Cow::Borrowed(target), Cow::Borrowed(path));
    }
    targets
}

/// Returns `link`, a row of an index, with what the file system answers for
/// it, against the targets `expected` the index is to link.
fn row(root: &Path, link: Link, expected: &mut Targets<'_>) -> Row {
    let (category, base) = parse_category(&link.label);
    let category_len = category.len();
    let (kind, broken) = if base.ends_with('/') {
        let child = expected.child(&link.target);
        let has_index = child.is_some_and(|path| is_file(&root.join(index_of(path))));
        let kind = RowKind::Folder {
            child: child.unwrap_or_default().into(),
            has_index,
            first: child.is_some_and(|path| expected.seen.insert(path)),
        };
        (kind, child.is_none())
    } else {
        // The counts walk may have listed the file before it disappeared.
        // Check only a listed path, never a row's arbitrary target.
        let index = expected.child(&link.target).map(index_of);
        let target = link.target.as_str();
        let linked = expected
            .files
            .get(target)
            .map(AsRef::as_ref)
            .or(index.as_deref());
        let file = linked
            .or_else(|| {
                // An explicit .md link can outlive a stem collision. The
                // listed file still gives the broken row its type.
                let stem = target.strip_suffix(".md")?;
                let path = expected.files.get(stem)?.as_ref();
                (path == target).then_some(path)
            })
            .filter(|path| fs::symlink_metadata(root.join(path)).is_ok_and(|meta| meta.is_file()));
        let path = file
            .filter(|path| PurePath::suffix_of(path) == ".md")
            .map(Box::from);
        let broken = index.is_none() && (linked.is_none() || file.is_none());
        (RowKind::Page { path }, broken)
    };
    Row {
        label: link.label.into_boxed_str(),
        category_len,
        desc: link.desc.into_boxed_str(),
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
    let count = |key: &str| view.counts.get(key).copied().unwrap_or_default();
    if row.is_folder() {
        let child = row.child();
        let index = count(&index_of(child));
        let tree = view.folder_words.get(child).copied().unwrap_or_default();
        out.push_str(&wiki_pytext::float::format_words(index));
        out.push('/');
        out.push_str(&wiki_pytext::float::format_words(tree));
        return;
    }
    let words = row.page().map_or(0, count);
    out.push_str(&wiki_pytext::float::format_words(words));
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
    use test_case::test_case;

    use super::Rows as _;
    use super::Summary;

    /// Checks that the separator between streamed rows completes CRLF but follows other line breaks.
    #[test_case(&["", ""], 1, 1, 0; "two empty rows")]
    #[test_case(&["a\r", "b"], 2, 4, 2; "CR before a separator")]
    #[test_case(&["a\r", ""], 1, 3, 1; "final CRLF")]
    #[test_case(&["a\u{2028}", "b"], 3, 4, 2; "Unicode break before a separator")]
    #[test_case(&["é\r\nb", "c\u{0085}d", "e"], 5, 10, 5; "embedded line breaks")]
    fn streamed_rows_count_line_boundaries(
        rows: &[&str],
        lines: usize,
        chars: usize,
        words: usize,
    ) {
        let mut summary = Summary::default();
        for row in rows {
            summary.row(|out| out.push_str(row));
        }
        let stat = summary.finish(false);
        assert_eq!((stat.lines, stat.chars, stat.words), (lines, chars, words));
    }
}
