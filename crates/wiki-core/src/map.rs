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

use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsString;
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
use crate::walk::Listing;
use crate::walk::WalkError;

/// A row's label with a category: the category in brackets, a space and
/// the name.
pub static CATEGORY_LABEL: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"^\[([^\]]+)\] (.+)$", Flags::default())
        .expect("the gateway should compile the label of a category")
});

/// The index of every folder of a wiki.
const INDEX: &str = "_index.md";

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
    let result = mapped(listing, settings, name, options, context, &mut notices);
    Run { result, notices }
}

/// Draws the tree as [`map`] does, and pushes each notice onto `notices`
/// as it is emitted.
fn mapped(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Map, MapError> {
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
        } = counts::load_counts(listing, context);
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
    let rendered = context.time(
        || Stage::Rules,
        || {
            render(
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

/// One row of an index, with what the file system answers for it.
#[derive(Debug)]
struct Row {
    /// The category of its label, empty for none.
    category: String,
    /// Its label, less the category.
    base: String,
    /// Its description.
    desc: String,
    /// Whether it links a folder: whether its label ends with `/`.
    is_folder: bool,
    /// The Markdown page its target names, below the root, where it names
    /// one.
    page: Option<String>,
    /// Its target, which keys a file that is no page.
    target: String,
    /// Whether no entry of the folder answers to its target: the row leads
    /// nowhere.
    broken: bool,
    /// The folder its target is in, below the root as the row spells it,
    /// for a row that is not broken: the folder it links, for a folder's.
    child: String,
    /// Whether the folder a folder's row links holds its index as a file.
    child_index: bool,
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
    /// as v1 reads it, so an index that fails to read asks git nothing. A failure to read is kept with its folder, for the
    /// pass that reaches the folder to meet where v1 meets it.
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
                                .filter(|row| row.is_folder && !row.broken)
                                .map(|row| row.child.clone()),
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
        let mut lines = Vec::new();
        pass.map_folder(scope, "", 0, &view, &matches, &mut lines)?;
        let markerless = pass.warn_markerless(scope)?;
        Ok(Map {
            text: lines.join("\n"),
            markerless,
        })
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
            let matches_category = in_category(&row.category, Some(category));
            if !row.is_folder {
                if matches_category
                    && markdown.is_none_or(|markdown| markdown == row.page.is_some())
                {
                    found = true;
                }
                continue;
            }
            if matches_category {
                found = true;
            }
            if !row.broken
                && self.category_matches(&row.child, category, markdown, matches, nesting + 1)?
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
    /// the scope and indented by `indent`, to `lines`, as v1's
    /// `_map_folder` draws them.
    fn map_folder(
        &mut self,
        folder: &str,
        indent: &str,
        depth: u64,
        view: &View<'_>,
        matches: &HashSet<String>,
        lines: &mut Vec<String>,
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
                lines.push(format!("{indent}{name}/ (unindexed)"));
            }
            return Ok(());
        };
        let category = view.options.category.as_deref();
        let unit = &view.policy.indent;
        for row in &parsed.rows {
            let matches_category = in_category(&row.category, category);
            if !row.is_folder && !matches_category {
                continue;
            }
            let is_markdown = !row.is_folder && row.page.is_some();
            if !row.is_folder
                && view
                    .options
                    .markdown
                    .is_some_and(|markdown| markdown != is_markdown)
            {
                continue;
            }
            let unindexed = row.is_folder && !row.broken && !row.child_index;
            // A child folder is drawn first, so the filter can drop a folder
            // that shows no line.
            let mut child_lines = Vec::new();
            if row.is_folder
                && !unindexed
                && !row.broken
                && view.options.depth.is_none_or(|limit| depth < limit)
            {
                self.warn_markerless(&row.child)?;
                self.map_folder(
                    &row.child,
                    &format!("{indent}{unit}"),
                    depth + 1,
                    view,
                    matches,
                    &mut child_lines,
                )?;
            }
            // A folder past the depth still shows where a folder below it
            // matches.
            if row.is_folder
                && !matches_category
                && child_lines.is_empty()
                && (unindexed || row.broken || !matches.contains(&row.child))
            {
                continue;
            }
            let mut prefix = if row.category.is_empty() {
                row.base.clone()
            } else {
                format!("[{}] {}", row.category, row.base)
            };
            if unindexed {
                prefix.push_str(" (unindexed)");
            } else if row.broken {
                prefix.push_str(" (broken)");
            } else if view.options.words {
                prefix.push_str(&format!(" ({})", word_label(row, view)));
            }
            let desc = if view.options.desc {
                described(&row.desc, view.desc_limit, &view.policy.ellipsis)
            } else {
                String::new()
            };
            if desc.is_empty() {
                lines.push(format!("{indent}{prefix}"));
            } else {
                lines.push(format!("{indent}{prefix}: {desc}"));
            }
            lines.append(&mut child_lines);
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
pub fn parse_category(label: &str) -> (&str, &str) {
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
    let expected = expected_targets(root, folder, entries);
    let rows = parsed
        .links
        .into_iter()
        .filter(|link| link.label != PARENT)
        .map(|link| row(root, link, &expected))
        .collect();
    Parsed { markerless, rows }
}

/// Returns the targets the rows of the folder `folder` below `root` are to
/// link, in NFC, as v1's `_build_expected_links` gives them from the
/// folder's listing `entries`: its parent's index, each folder in it and
/// each file in it, a Markdown file by its stem where it links so. A folder
/// that is gone links its parent alone.
fn expected_targets(root: &Path, folder: &str, entries: Option<&Folder>) -> HashSet<String> {
    let mut targets = HashSet::new();
    if !folder.is_empty() {
        let parent = PurePath::new(folder).parent();
        let parent = if parent.as_str() == "." {
            String::new()
        } else {
            parent.as_str().to_owned()
        };
        targets.insert(unicode::nfc(&link_of(&parent)).into_owned());
    }
    let Some(entries) = entries else {
        return targets;
    };
    for child in &entries.folders {
        targets.insert(unicode::nfc(&link_of(child.as_str())).into_owned());
    }
    for page in &entries.files {
        let target = if name::links_by_stem(root, page) {
            name::link_target(page).unwrap_or_else(|| page.as_str().to_owned())
        } else {
            page.as_str().to_owned()
        };
        targets.insert(unicode::nfc(&target).into_owned());
    }
    targets
}

/// Returns `link`, a row of an index, with what the file system answers for
/// it, against the targets `expected` the index is to link.
fn row(root: &Path, link: Link, expected: &HashSet<String>) -> Row {
    let (category, base) = parse_category(&link.label);
    let (category, base) = (category.to_owned(), base.to_owned());
    let is_folder = base.ends_with('/');
    let page = name::target_page(root, &link.target)
        .map(|page| String::from_utf8_lossy(name::relpath(root, &page).as_bytes()).into_owned());
    let broken = !expected.contains(unicode::nfc(&link.target).as_ref());
    // A row that is not broken links an entry the listing holds, so its
    // target is a plain path below the root.
    let child = if broken {
        String::new()
    } else {
        link.target
            .rfind('/')
            .map_or_else(String::new, |at| link.target[..at].to_owned())
    };
    let child_index = is_folder && !broken && is_file(&root.join(index_of(&child)));
    Row {
        category,
        base,
        desc: link.desc,
        is_folder,
        page,
        target: link.target,
        broken,
        child,
        child_index,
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

/// Returns the word label of a row that is neither broken nor unindexed,
/// as v1 writes it: a page's count, or a folder's index's count and the
/// words below the folder, parted by `/`.
fn word_label(row: &Row, view: &View<'_>) -> String {
    let count = |key: &str| {
        view.counts
            .get(unicode::nfc(key).as_ref())
            .copied()
            .unwrap_or_default()
    };
    if row.is_folder {
        let index = count(&index_of(&row.child));
        // NOTE: v1 keys the folder by `str` of its path below the root,
        // which is `.` for the root itself, and its sums key the root as the
        // empty path: a row that links the root shows no words below it.
        let tree_key = if row.child.is_empty() {
            "."
        } else {
            row.child.as_str()
        };
        let tree = view
            .folder_words
            .get(unicode::nfc(tree_key).as_ref())
            .copied()
            .unwrap_or_default();
        return format!(
            "{}/{}",
            wiki_pytext::float::format_words(index),
            wiki_pytext::float::format_words(tree)
        );
    }
    let key = row.page.as_deref().unwrap_or(&row.target);
    wiki_pytext::float::format_words(count(key))
}

/// Returns the description `desc` as a line shows it: on one line, its
/// white space runs as one space; nothing for the placeholder; and cut to
/// `limit` characters, the last of them `ellipsis`, where the limit leaves
/// room for more than the mark.
fn described(desc: &str, limit: Option<usize>, ellipsis: &str) -> String {
    let folded = text::split(desc).collect::<Vec<&str>>().join(" ");
    if folded == PLACEHOLDER {
        return String::new();
    }
    let Some(limit) = limit else {
        return folded;
    };
    let length = text::len(&folded);
    if folded.is_empty() || (length <= limit) {
        return folded;
    }
    let mark = text::len(ellipsis);
    if limit > mark {
        let cut = text::offset(&folded, limit - mark);
        return format!("{}{ellipsis}", &folded[..cut]);
    }
    folded[..text::offset(&folded, limit)].to_owned()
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
