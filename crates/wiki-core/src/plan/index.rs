//! Index planning in two parallel stages and an ordered pass.
//!
//! Stage A reads each index once and repairs its frontmatter. Stage B can
//! then build every folder's rows from child fields without waiting for
//! another folder to render. The final pass asks why each pruned target
//! was excluded, preserving the order of notices and errors.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use rayon::iter::IndexedParallelIterator as _;
use rayon::iter::IntoParallelRefIterator as _;
use wiki_format::Frontmatter;
use wiki_format::Index;
use wiki_format::IndexDelimiter;
use wiki_format::Link;

use crate::conflict;
use crate::context::Context;
use crate::context::Interrupted;
use crate::link;
use crate::link::SkipCause;
use crate::lint::CheckedFile;
use crate::lint::FileKind;
use crate::name;
use crate::notice::Notice;
use crate::parallel;
use crate::plan::ChildFields;
use crate::plan::Children;
use crate::plan::Listed;
use crate::plan::PageStage;
use crate::plan::Plan;
use crate::plan::PlanError;
use crate::plan::PlanPageError;
use crate::plan::Position;
use crate::plan::Retain;
use crate::plan::Source;
use crate::plan::Staged;
use crate::plan::block;
use crate::plan::block::Repair;
use crate::plan::index::rows::RowPlanner;
use crate::read;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::LINK_DELIMITERS;
use crate::settings::Settings;
use crate::walk;
use crate::walk::Folder;
use crate::walk::Listing;
use crate::walk::Tree;

mod links;
mod rows;

pub(crate) use crate::plan::index::links::expected_targets;
pub(crate) use crate::plan::index::links::file_label;
pub(crate) use crate::plan::index::links::folder_target;
pub(crate) use crate::plan::index::links::match_links;
pub(crate) use crate::plan::index::links::sort_links;
pub(crate) use crate::plan::index::rows::disk_fields;
pub(crate) use crate::plan::index::rows::row_page;

/// The label of the link to a folder's parent.
pub(crate) const PARENT_LABEL: &str = "..";

/// An index's source, proposed frontmatter and fields for its parent.
#[derive(Debug)]
pub struct IndexDraft {
    file: IndexFile,
    action: IndexAction,
    fields: ChildFields,
}

#[derive(Debug)]
struct IndexFile {
    position: Position,
    path: RelativePath,
    source: Source,
    conflicted: bool,
    block: Option<Frontmatter>,
}

#[derive(Debug)]
enum IndexAction {
    Skip(Notice),
    Render(Box<Header>),
}

#[derive(Debug)]
struct Header {
    frontmatter: Frontmatter,
    // Report a failed title read only when rendering needs the heading.
    heading: Result<String, PlanPageError>,
}

/// A folder and its index while both source and proposed text are available.
#[derive(Debug, Clone, Copy)]
pub struct IndexView<'a> {
    /// The folder after [`judge`] removes missing subfolders.
    pub folder: &'a Folder,
    /// Files in walk order, omitting pages that disappeared before planning.
    pub files: &'a [&'a RelativePath],
    /// Whether each file in [`Self::files`] is linked by its stem.
    pub stems: &'a [bool],
    /// The original index and its proposed text, or `None` for a new index.
    pub index: Option<CheckedFile<'a>>,
    /// The original rows and prose, parsed against child descriptions.
    pub parsed: &'a Index,
    /// Where the rows end in the source.
    pub delimiter: IndexDelimiter,
    /// Fields for all files in the plan, including later indexes.
    pub children: &'a Children<'a>,
}

/// An index ready for the ordered pass, or an error before pruning.
#[derive(Debug)]
pub struct IndexStage {
    outcome: Result<Box<Rows>, PlanError>,
}

/// The file starts with creation and name notices. A failure explaining
/// a prune takes precedence over any error rendering the remaining rows.
#[derive(Debug)]
struct Rows {
    file: Staged,
    pruned: Vec<Link>,
    after_pruning: Result<Vec<Notice>, PlanError>,
}

/// Plans all files reached by the walk, using one timestamp for the run.
///
/// [`judge`] rechecks folders before [`stage_pages`](crate::plan::stage_pages)
/// and [`stage_index_blocks`] read files. [`stage_index_rows`] renders each
/// index, then [`finish`] assembles the plan. Managed reads refuse links
/// between the root and the walk's starting folder.
///
/// `titles_required` seeds placeholder titles. The plan retains unchanged
/// files in `listed` for the check of edits since their last stamp.
///
/// # Errors
///
/// Returns the first [`PlanError`] in planning order. Pages follow walk
/// order, then indexes follow reverse folder order. Notices from checking
/// excluded targets remain in the [`Run`] even on failure.
pub fn plan(
    listing: &mut Listing<'_>,
    settings: &Settings,
    tree: Tree,
    now: String,
    titles_required: bool,
    listed: &Listed,
    context: Context<'_>,
) -> Run<Plan, PlanError> {
    planned(
        listing,
        settings,
        tree,
        now,
        titles_required,
        Input::Update(listed),
        context,
    )
}

/// Plans a new wiki with `root_text` as the unwritten root index.
///
/// No files are listed by Git during initialization.
///
/// # Errors
///
/// Returns the same errors as [`plan`].
pub fn plan_unwritten_root(
    listing: &mut Listing<'_>,
    settings: &Settings,
    tree: Tree,
    now: String,
    titles_required: bool,
    root_text: &str,
    context: Context<'_>,
) -> Run<Plan, PlanError> {
    planned(
        listing,
        settings,
        tree,
        now,
        titles_required,
        Input::Init(root_text),
        context,
    )
}

#[derive(Clone, Copy)]
enum Input<'a> {
    Update(&'a Listed),
    Init(&'a str),
}

fn planned(
    listing: &mut Listing<'_>,
    settings: &Settings,
    tree: Tree,
    now: String,
    titles_required: bool,
    input: Input<'_>,
    context: Context<'_>,
) -> Run<Plan, PlanError> {
    Run::collect(|notices| {
        let unlisted;
        let (listed, root_text) = match input {
            Input::Update(listed) => (listed, None),
            Input::Init(text) => {
                unlisted = Listed::default();
                (&unlisted, Some(text))
            }
        };
        let root = listing.root();
        let tree = judge(root, tree);
        let pages = crate::plan::stage_pages(root, &tree, &now, titles_required, listed, context)?;
        let drafts = stage_blocks(root, &tree, &now, titles_required, root_text, context)?;
        let indexes =
            stage_index_rows(root, &tree, &pages, drafts, &now, settings, listed, context)?;
        finish(listing, now, pages, indexes, context).into_result(notices)
    })
}

/// Drops missing folders, symlinks and their subtrees from a walk.
///
/// A parent can list a folder that disappears before the walk enters it.
/// Only folders the walk visited and the recheck kept can supply rows.
/// An unreadable directory fails later, when its index is read.
pub fn judge(root: &Path, mut tree: Tree) -> Tree {
    let mut dropped = HashSet::new();
    tree.folders.retain(|folder| {
        // Joining an empty component adds a slash and follows a root symlink.
        let path = if folder.path.is_root() {
            root.to_path_buf()
        } else {
            root.join(folder.path.as_str())
        };
        let plain = !is_link(&path) && fs::metadata(&path).is_ok_and(|metadata| metadata.is_dir());
        let parent = folder.path.parent();
        if !plain || parent.is_some_and(|parent| dropped.contains(parent)) {
            dropped.insert(folder.path.as_str().to_owned());
            return false;
        }
        true
    });
    let kept: HashSet<_> = tree
        .folders
        .iter()
        .map(|folder| folder.path.clone())
        .collect();
    for folder in &mut tree.folders {
        folder.folders.retain(|child| kept.contains(child));
    }
    tree
}

/// Reads and repairs each index's frontmatter in reverse folder order.
///
/// Missing indexes get fresh blocks. Invalid names, truncated indexes and
/// unsafe repairs leave the source intact with a notice. A failed read or
/// repair occupies the index's position so the ordered pass can report it.
///
/// # Errors
///
/// Returns [`Interrupted`] when the run is asked to stop.
pub fn stage_index_blocks(
    root: &Path,
    tree: &Tree,
    now: &str,
    titles_required: bool,
    context: Context<'_>,
) -> Result<Vec<Result<IndexDraft, PlanError>>, Interrupted> {
    stage_blocks(root, tree, now, titles_required, None, context)
}

fn stage_blocks(
    root: &Path,
    tree: &Tree,
    now: &str,
    titles_required: bool,
    root_text: Option<&str>,
    context: Context<'_>,
) -> Result<Vec<Result<IndexDraft, PlanError>>, Interrupted> {
    let numbered = tree.folders.par_iter().rev().enumerate();
    parallel::map(numbered, context, |(number, folder)| {
        let text = root_text.filter(|_| folder.path.is_root());
        Ok(draft_index(
            root,
            &folder.path,
            Position::Index(number),
            now,
            titles_required,
            text,
        ))
    })
}

fn draft_index(
    root: &Path,
    folder: &RelativePath,
    position: Position,
    now: &str,
    titles_required: bool,
    root_text: Option<&str>,
) -> Result<IndexDraft, PlanError> {
    let path = index_of(folder);
    let source = match root_text {
        Some(text) => Source {
            text: Some(text.to_owned()),
            crlf: false,
        },
        None => read::read_source(root, &path)?,
    };
    let block = source
        .text
        .as_deref()
        .and_then(|text| wiki_format::parse_page(text).0);
    // Use the block already read so a concurrent edit cannot change the name.
    let name = if folder.is_root() {
        name::root_name_from(root, block.as_ref()).map_err(|error| match error {
            name::ReadRootNameError::Field(error) => {
                PlanError::Index(PlanPageError::from_field(error))
            }
            error => PlanError::RootName(error),
        })?
    } else {
        name::entry_name(root, folder)
    };
    let conflicted = source.text.as_deref().is_some_and(conflict::is_conflicted);
    let file = IndexFile {
        position,
        path,
        source,
        conflicted,
        block,
    };
    let (action, fields) = file.prepare(folder, name, now, titles_required)?;
    Ok(IndexDraft {
        file,
        action,
        fields,
    })
}

impl IndexFile {
    fn prepare(
        &self,
        folder: &RelativePath,
        name: String,
        now: &str,
        titles_required: bool,
    ) -> Result<(IndexAction, ChildFields), PlanError> {
        let skipped = |notice| {
            let text = self.source.text.as_deref().unwrap_or_default();
            let read = self.block.as_ref();
            (
                IndexAction::Skip(notice),
                block::child_fields(text, read, read, now),
            )
        };
        // The whole folder path appears in child targets, even when the walk
        // starts below an invalid ancestor. A root name is only a heading.
        if folder.as_str().contains(LINK_DELIMITERS) || name.contains(['\r', '\n']) {
            return Ok(skipped(Notice::NameSkip {
                path: self.path.as_str().to_owned(),
                reason: "cannot render the folder path in an index".to_owned(),
            }));
        }
        let plan = if let Some(read) = &self.block {
            match block::repair(read, &name, now, titles_required)
                .map_err(|error| PlanError::Index(error.into()))?
            {
                Repair::Refused(reason) => {
                    return Ok(skipped(block::malformed(&self.path, reason)));
                }
                Repair::Ready(plan) => plan,
            }
        } else if self.source.text.is_some() {
            return Ok(skipped(Notice::IndexTruncated {
                path: self.path.as_str().to_owned(),
            }));
        } else {
            block::fresh(&name, None, now, titles_required)
        };
        let frontmatter = plan.frontmatter;
        let fields = block::child_fields(
            frontmatter.as_str(),
            Some(&frontmatter),
            plan.written.as_ref().ok(),
            now,
        );
        let heading = plan
            .written
            .and_then(|written| written.title().map_err(PlanPageError::from_field))
            .map(|title| if title.is_empty() { name } else { title });
        Ok((
            IndexAction::Render(Box::new(Header {
                frontmatter,
                heading,
            })),
            fields,
        ))
    }

    fn checked<'a>(
        &'a self,
        planned: Option<&'a str>,
        notices: &'a [Notice],
    ) -> Option<CheckedFile<'a>> {
        let text = self.source.text.as_deref()?;
        let refusal = match notices.first() {
            Some(Notice::FrontmatterMalformed { reason, .. }) => Some(reason.as_str()),
            _ => None,
        };
        Some(CheckedFile {
            kind: FileKind::Index,
            path: &self.path,
            text,
            crlf: self.source.crlf,
            block: self.block.as_ref(),
            planned: planned.unwrap_or(text),
            refusal,
        })
    }
}

/// Builds and renders rows for each folder in reverse walk order.
///
/// The walk supplies the parent, child folders and files. Pages missing
/// at stage A are omitted. New entries wait until the next walk. A matched
/// row keeps its spelling and any wrapping of the child's description.
/// An index can read planned fields only from files earlier in the plan.
///
/// # Errors
///
/// Returns [`Interrupted`] when the run is asked to stop. Index failures
/// stay in their [`IndexStage`] until [`finish`].
#[expect(
    clippy::too_many_arguments,
    reason = "the row stage combines the walk and both sets of stage A results"
)]
pub fn stage_index_rows(
    root: &Path,
    tree: &Tree,
    pages: &[Option<PageStage>],
    drafts: Vec<Result<IndexDraft, PlanError>>,
    now: &str,
    settings: &Settings,
    listed: &Listed,
    context: Context<'_>,
) -> Result<Vec<IndexStage>, Interrupted> {
    let staged = stage_checked_index_rows(
        root,
        tree,
        pages,
        drafts,
        now,
        settings,
        Retain::ForUpdate(listed),
        &|_| (),
        context,
    )?;
    Ok(staged.into_iter().map(|(stage, _)| stage).collect())
}

/// Runs lint's folder check while the worker holds both index texts.
/// A failed plan has no check result.
#[expect(
    clippy::too_many_arguments,
    reason = "lint supplies a check to run while the index texts are still available"
)]
pub(crate) fn stage_checked_index_rows<T: Send>(
    root: &Path,
    tree: &Tree,
    pages: &[Option<PageStage>],
    drafts: Vec<Result<IndexDraft, PlanError>>,
    now: &str,
    settings: &Settings,
    retain: Retain<'_>,
    check: &(impl Fn(&IndexView<'_>) -> T + Sync),
    context: Context<'_>,
) -> Result<Vec<(IndexStage, Option<T>)>, Interrupted> {
    let mut children = Children::with_capacity(pages.len() + drafts.len());
    let mut gone = HashSet::new();
    for (path, page) in tree.markdown_pages().into_iter().zip(pages) {
        if let Some(page) = page {
            children.insert(path, page.staged.position, &page.fields);
        } else {
            gone.insert(path);
        }
    }
    // Share only the fields needed by other workers. Each worker owns its
    // source and can release both texts as soon as its check finishes.
    let mut blocks = Vec::with_capacity(drafts.len());
    let indexes: Vec<_> = drafts
        .into_iter()
        .map(|draft| {
            let IndexDraft {
                file,
                action,
                fields,
            } = draft?;
            blocks.push((file.path.clone(), file.position, fields));
            Ok((file, action))
        })
        .collect();
    for (path, position, fields) in &blocks {
        children.insert(path, *position, fields);
    }
    let items = tree.folders.par_iter().rev().zip(indexes);
    parallel::map(items, context, |(folder, index)| {
        let result = index.and_then(|(file, action)| {
            let planner = RowPlanner::new(root, folder, &gone, &children, file.position, now);
            planner.stage(file, action, settings, retain, check)
        });
        let (outcome, checked) = match result {
            Ok((rows, checked)) => (Ok(Box::new(rows)), checked),
            Err(error) => (Err(error), None),
        };
        Ok((IndexStage { outcome }, checked))
    })
}

/// Combines pages and indexes into the plan stamped `now`.
///
/// Each prune checks the listing's exclusions in original row order. The
/// reason for skipping a link precedes the corresponding prune notice.
///
/// # Errors
///
/// Returns the first [`PlanError`] in index order. A failed exclusion check
/// takes precedence over later rendering failures. Git notices stay in the
/// [`Run`] even on failure.
pub fn finish(
    listing: &mut Listing<'_>,
    now: String,
    pages: Vec<Option<PageStage>>,
    indexes: Vec<IndexStage>,
    context: Context<'_>,
) -> Run<Plan, PlanError> {
    Run::collect(|notices| {
        let mut files: Vec<_> = pages
            .into_iter()
            .flatten()
            .map(|page| page.staged)
            .collect();
        for index in indexes {
            files.push(finish_index(listing, index, context, notices)?);
        }
        Ok(Plan::new(now, files))
    })
}

fn finish_index(
    listing: &mut Listing<'_>,
    index: IndexStage,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Staged, PlanError> {
    let Rows {
        mut file,
        pruned,
        after_pruning,
    } = *index.outcome?;
    let path = file.path.as_str();
    for Link { target, label, .. } in pruned {
        match link::skip_cause(listing, &target, context, notices)? {
            Some(SkipCause::Link) => file.notices.push(Notice::SymlinkSkip {
                path: path.to_owned(),
                target: target.clone(),
                label: label.clone(),
            }),
            Some(SkipCause::Pattern(pattern)) => file.notices.push(Notice::ExcludeSkip {
                path: path.to_owned(),
                target: target.clone(),
                label: label.clone(),
                pattern,
            }),
            Some(SkipCause::Gitignore) => file.notices.push(Notice::GitignoreSkip {
                path: path.to_owned(),
                target: target.clone(),
                label: label.clone(),
            }),
            None => {}
        }
        file.notices.push(Notice::LinkPrune {
            path: path.to_owned(),
            target,
            label,
        });
    }
    file.notices.extend(after_pruning?);
    Ok(file)
}

fn index_of(folder: &RelativePath) -> RelativePath {
    RelativePath::walked(walk::index_path(folder.as_str()))
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
}
