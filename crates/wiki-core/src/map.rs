//! The wiki tree in index order.
//!
//! A row can name a missing target, and an unlinked file contributes to word
//! counts without appearing in the tree. Only listed child folders can lead
//! to another index. [`Indexes`] reads them in parallel by level and keeps
//! failures for the traversal that first reaches them in row order.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::sync::Arc;

use wiki_format::IndexDelimiter;

use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::counts;
use crate::counts::Counts;
use crate::counts::CountsError;
use crate::map::indexes::Indexed;
use crate::map::output::Rows;
use crate::map::output::Summary;
use crate::map::output::Text;
use crate::map::output::View;
use crate::map::row::Parsed;
use crate::map::row::Target;
use crate::name;
use crate::name::ReadRootNameError;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::MapPolicy;
use crate::settings::Settings;
use crate::timing::Stage;
use crate::walk;
use crate::walk::Listing;
use crate::walk::WalkError;

mod indexes;
mod output;
mod row;

pub use crate::map::indexes::IndexProbe;
pub use crate::map::indexes::Indexes;
pub use crate::map::row::CATEGORY_LABEL;
pub(crate) use crate::map::row::parse_category;

/// The entries and details to show in a map.
#[derive(Debug, Clone, Default)]
pub struct MapOptions {
    /// The deepest level to show. Zero shows only the scope's own rows.
    /// `None` shows every level.
    pub depth: Option<u64>,
    /// Whether to show descriptions.
    pub desc: bool,
    /// The description length limit, or `None` to use the wiki's setting.
    pub desc_limit: Option<DescLimit>,
    /// The categories to show. An empty list selects uncategorized rows.
    /// `None` shows all categories.
    pub category: Option<Vec<OsString>>,
    /// Selects Markdown pages (`true`), other files (`false`) or both (`None`).
    /// Folders pass either filter.
    pub markdown: Option<bool>,
    /// Whether to load and display word counts.
    pub words: bool,
}

/// A command-line override for the description length limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescLimit {
    /// Disables truncation (`--desc-limit -1`).
    Uncut,
    /// Limits each description to this many characters, including the ellipsis.
    At(u64),
}

/// The rendered wiki tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    /// The rows joined by newlines, without a trailing separator.
    pub text: String,
    /// Whether the scope's index lacks a clear delimiter. An empty map in
    /// this case need not mean the wiki is empty.
    pub markerless: bool,
}

/// The size of the rendered tree (`map --stat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapStat {
    /// Number of lines in the rendered map.
    pub lines: usize,
    /// Number of Unicode code points.
    pub chars: usize,
    /// Number of whitespace-separated words.
    pub words: usize,
    /// Whether the scope's index lacks a clear delimiter.
    pub markerless: bool,
}

/// A failure while building the wiki tree.
#[derive(Debug, thiserror::Error)]
pub enum MapError {
    /// A settings block is invalid.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The scope names no folder the map can show.
    #[error(transparent)]
    Scope(ResolveNameError),
    /// The counts cannot be read.
    #[error(transparent)]
    Counts(CountsError),
    /// A folder cannot be listed or fails an index ownership check.
    #[error(transparent)]
    Walk(WalkError),
    /// An index cannot be read.
    #[error(transparent)]
    Read(ReadError),
    /// The name of an unindexed scope cannot be read.
    #[error(transparent)]
    RootName(ReadRootNameError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(MapError, ResolveNameError, Scope);
from_interruptible!(MapError, CountsError, Counts);
from_interruptible!(MapError, WalkError, Walk);

/// Returns the wiki tree rooted at `name`, or the whole tree for an empty name.
///
/// Checks all settings before resolving the scope. If the map shows word
/// counts, refreshes the cache for the entire wiki before reading indexes.
/// See [`render`] for row and warning order.
///
/// # Errors
///
/// Returns [`MapError::Settings`] for invalid settings, [`MapError::Scope`]
/// for an unknown folder, [`MapError::Counts`] for a failed refresh, or an
/// error from [`render`]. The [`Run`] retains notices emitted before failure.
pub fn map(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
) -> Run<Map, MapError> {
    build::<Text>(listing, settings, name, options, context)
}

/// Computes the size of [`map`] while buffering only one rendered row.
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
    build::<Summary>(listing, settings, name, options, context)
}

fn build<R: Rows>(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    options: &MapOptions,
    context: Context<'_>,
) -> Run<R::Output, MapError> {
    Run::collect(|notices| {
        settings.validate().map_err(MapError::Settings)?;
        let policy = settings.map().map_err(MapError::Settings)?;
        let scope = name::resolve_scope(listing, name, context, notices)?;
        let counts = if options.words {
            counts::load_counts(listing, None, context).into_result(notices)?
        } else {
            Counts::new()
        };

        // A matching descendant can make a folder visible even when the
        // descendant itself lies below the display depth.
        let reach = if options.category.is_some() {
            None
        } else {
            options.depth
        };
        let scope = scope.as_str();
        let mut indexes = Indexes::new();
        context
            .time(
                || Stage::Read,
                || indexes.gather(listing, scope, reach, context),
            )
            .into_result(notices)?;
        context
            .time(
                || Stage::Rules,
                || {
                    let view = View::new(options, policy, &counts);
                    render_rows::<R>(listing, &mut indexes, scope, view, context)
                },
            )
            .into_result(notices)
    })
}

/// Renders the rows below `scope`, reading any indexes missing from `indexes`.
///
/// Only the first link to a folder expands it. Parent links are omitted.
/// An unindexed scope gets a single line. A category filter visits the full
/// subtree before rendering. Delimiter warnings precede each child's rows
/// and follow the whole tree for the scope.
///
/// # Errors
///
/// Returns [`MapError::Walk`] for a failed listing or invalid index,
/// [`MapError::Read`] for an unreadable index, [`MapError::RootName`] when
/// an unindexed root's name is not UTF-8, or [`MapError::Interrupted`] when
/// the run is asked to stop.
///
/// # Panics
///
/// Panics if `scope` must be read or displayed and is not a valid [`RelativePath`].
pub fn render(
    listing: &mut Listing<'_>,
    indexes: &mut Indexes,
    scope: &str,
    options: &MapOptions,
    policy: &MapPolicy,
    counts: &Counts,
    context: Context<'_>,
) -> Run<Map, MapError> {
    let view = View::new(options, policy, counts);
    render_rows::<Text>(listing, indexes, scope, view, context)
}

fn render_rows<R: Rows>(
    listing: &mut Listing<'_>,
    indexes: &mut Indexes,
    scope: &str,
    view: View<'_>,
    context: Context<'_>,
) -> Run<R::Output, MapError> {
    Run::collect(|notices| {
        let mut tree = Tree {
            listing,
            indexes,
            context,
            notices,
            view,
            matching: HashSet::new(),
        };
        if tree.view.options.category.is_some() {
            tree.find_matches(scope)?;
        }
        let mut rows = R::default();
        tree.render(scope, &mut rows)?;
        let markerless = tree.warn_markerless(scope)?;
        tree.indexes.checks.verify(tree.listing, context)?;
        Ok(rows.finish(markerless))
    })
}

/// The category pass and the display pass share the same index snapshots.
struct Tree<'a, 'l> {
    listing: &'a mut Listing<'l>,
    indexes: &'a mut Indexes,
    context: Context<'a>,
    notices: &'a mut Vec<Notice>,
    view: View<'a>,
    /// Folders with at least one matching row anywhere below them.
    matching: HashSet<Box<str>>,
}

impl Tree<'_, '_> {
    fn find_matches(&mut self, scope: &str) -> Result<(), MapError> {
        let mut pending = vec![Box::<str>::from(scope)];
        while let Some(folder) = pending.pop() {
            let Some(index) = self.open(&folder)? else {
                continue;
            };
            // Push in reverse so an unreadable child fails in index order.
            let mut found = false;
            for row in index.rows.iter().rev() {
                self.context.check_interrupt()?;
                found |= row.matches(self.view.options);
                if let Some(child) = row.child_to_visit() {
                    pending.push(child.path.clone());
                }
            }
            if found {
                // Every match makes the folders leading to it visible.
                let mut path = folder.as_ref();
                while path != scope && self.matching.insert(path.into()) {
                    let Some((parent, _)) = path.rsplit_once('/') else {
                        break;
                    };
                    path = parent;
                }
            }
        }
        Ok(())
    }

    fn render(&mut self, scope: &str, rows: &mut impl Rows) -> Result<(), MapError> {
        let Some(index) = self.open(scope)? else {
            let path = RelativePath::new(scope).expect("the scope should be a path below the root");
            let name = if path.is_root() {
                name::root_name_from(self.listing.root(), None).map_err(MapError::RootName)?
            } else {
                name::folder_name(&path)
            };
            rows.row(|out| {
                let _ = write!(out, "{name}/ (unindexed)");
            });
            return Ok(());
        };

        // Each parent resumes at the row after the folder we descended into.
        let mut stack = vec![(index, 0)];
        let mut indent = String::new();
        while let Some((index, start)) = stack.pop() {
            let depth = stack.len();
            indent.truncate(depth * self.view.policy.indent.len());
            for (position, row) in index.rows.iter().enumerate().skip(start) {
                self.context.check_interrupt()?;
                if row.matches(self.view.options)
                    || matches!(&row.target, Target::Folder(Some(child))
                        if child.has_index && self.matching.contains(&child.path))
                {
                    rows.row(|out| self.view.write_row(out, &indent, row));
                }

                let Some(child) = row.child_to_visit() else {
                    continue;
                };
                if self
                    .view
                    .options
                    .depth
                    .is_some_and(|limit| depth as u64 >= limit)
                {
                    continue;
                }
                // A hidden folder still gives its delimiter warning.
                self.warn_markerless(&child.path)?;
                if child.has_index
                    && let Some(child) = self.open(&child.path)?
                {
                    stack.push((index, position + 1));
                    stack.push((child, 0));
                    indent.push_str(&self.view.policy.indent);
                    break;
                }
            }
        }
        Ok(())
    }

    fn open(&mut self, folder: &str) -> Result<Option<Arc<Parsed>>, MapError> {
        self.context.check_interrupt()?;
        self.indexed(folder)?.open()
    }

    fn warn_markerless(&mut self, folder: &str) -> Result<bool, MapError> {
        let Some(delimiter) = self.indexed(folder)?.warning()? else {
            return Ok(false);
        };
        let path = walk::index_path(folder);
        self.notices.push(match delimiter {
            IndexDelimiter::Ambiguous(_) => Notice::IndexAmbiguous { path },
            _ => Notice::IndexMarkerless { path },
        });
        Ok(true)
    }

    fn indexed(&mut self, folder: &str) -> Result<&mut Indexed, Interrupted> {
        self.indexes
            .get_or_read(self.listing, folder, self.context, self.notices)
    }
}
