//! The plan of an index, v1's `_plan_index`, in its two stages, and the
//! driver of the plan, v1's `_plan`.
//!
//! v1 plans an index in one call, after the indexes of the folders below
//! it. The engine splits that call where its reads of other files begin.
//! Stage A reads the index once and settles its frontmatter block, which
//! turns on nothing but the index's own text: the block is repaired, or
//! kept as it is written, and the fields its parent's index reads of it are
//! read. Stage B builds the rows from the folder's listing and the fields
//! stage A read of each file in it, and renders the index. Each stage is
//! one parallel map, and the pass after them asks why each pruned row's
//! target is taken out, which reads the listing's fence, and puts every
//! file and notice in v1's order.
//!
//! v1 lists each folder again while it plans. The engine lists a folder
//! once, in the walk: stage B's listing is the walk's, less the folders the
//! judge dropped and the pages stage A found gone, which gives v1's rows
//! for a folder or a page deleted or replaced after the walk. A file or a
//! folder created after the walk has no row until the next run, and a page
//! a folder has taken the place of is no folder here.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use rayon::iter::IndexedParallelIterator as _;
use rayon::iter::IntoParallelRefIterator as _;
use wiki_format::Frontmatter;
use wiki_format::Index;
use wiki_format::IndexDelimiter;
use wiki_format::Link;
use wiki_format::ReadFieldError;
use wiki_format::RepairError;
use wiki_format::RepairOptions;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::conflict;
use crate::context::Context;
use crate::context::Interrupted;
use crate::link;
use crate::link::SkipCause;
use crate::lint::CheckedFile;
use crate::lint::FileKind;
use crate::map;
use crate::marker;
use crate::marker::DELIMITER;
use crate::name;
use crate::notice::Notice;
use crate::parallel;
use crate::plan::ChildFields;
use crate::plan::Children;
use crate::plan::Kept;
use crate::plan::Listed;
use crate::plan::NONMAPPING;
use crate::plan::PageStage;
use crate::plan::Plan;
use crate::plan::PlanError;
use crate::plan::PlanPageError;
use crate::plan::Position;
use crate::plan::ReadChildError;
use crate::plan::Retain;
use crate::plan::Source;
use crate::plan::Staged;
use crate::plan::UNADDRESSABLE;
use crate::plan::page;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::LINK_DELIMITERS;
use crate::settings::Settings;
use crate::walk::Folder;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::Tree;

/// The suffix of a page.
const PAGE_SUFFIX: &str = ".md";

/// The label of the row that links a folder's parent.
const PARENT: &str = "..";

/// The desc a row or a fresh block is seeded with.
const PLACEHOLDER_DESC: &str = "...";

/// What stage A found of one index.
#[derive(Debug)]
pub struct IndexDraft {
    /// Where the index stands in v1's order.
    position: Position,
    /// The index, relative to the wiki's root.
    path: RelativePath,
    /// What the stage read of the index.
    source: Source,
    /// Whether the text read holds a merge conflict marker outside a
    /// `no-lint` region.
    conflicted: bool,
    /// What the index of the folder above reads of the planned block.
    fields: ChildFields,
    /// The block of the text read, where it holds a closed one: the value
    /// the planner read, which `lint` checks.
    block: Option<Frontmatter>,
    /// The index kept as it is written, or what its rows are built on.
    body: Body,
}

impl IndexDraft {
    /// Returns the reason the planner keeps the block as it is written,
    /// where it does: the reason of the draft's `frontmatter_malformed`
    /// notice.
    fn refusal(&self) -> Option<&str> {
        match &self.body {
            Body::Kept(Notice::FrontmatterMalformed { reason, .. }) => Some(reason),
            Body::Kept(_) | Body::Planned(_) => None,
        }
    }
}

/// What stage B builds an index's text from.
#[derive(Debug)]
enum Body {
    /// The index is kept as it is written, for the reason the notice gives.
    Kept(Notice),
    /// The index is planned.
    Planned(Box<Drafted>),
}

/// The parts of a planned index that stage A settles.
#[derive(Debug)]
struct Drafted {
    /// The planned block.
    frontmatter: Frontmatter,
    /// The heading, the block's title as a write leaves the block or else
    /// the index's name, or the error v1 raises as it reads the title.
    heading: Result<String, PlanPageError>,
}

/// What stage B hands a check of one folder's index: the folder, its
/// listing, and the index as the plan read it.
#[derive(Debug, Clone, Copy)]
pub struct IndexView<'a> {
    /// The folder, as the judged walk holds it.
    pub folder: &'a Folder,
    /// The files of the folder that the walk keeps, less the pages stage A
    /// found gone, in the walk's order.
    pub files: &'a [&'a RelativePath],
    /// Whether each of `files` is linked by its stem.
    pub stems: &'a [bool],
    /// The index as the plan read it, or `None` where it is not there.
    pub index: Option<CheckedFile<'a>>,
    /// The rows and prose, read against the descriptions of the children.
    pub parsed: &'a Index,
    /// Where those rows end in the source.
    pub delimiter: IndexDelimiter,
    /// What stage A read of each file of the plan.
    pub children: &'a Children<'a>,
}

/// What stage B hands on of one index.
#[derive(Debug)]
pub struct IndexStage {
    /// The rows of the index, or the failure v1 raises before it prunes
    /// one: stage A's, or stage B's.
    outcome: Result<Box<Rows>, PlanError>,
}

/// The rows stage B built of one index, and what the pass needs to finish
/// its record.
#[derive(Debug)]
struct Rows {
    /// Where the index stands in v1's order.
    position: Position,
    /// The index, relative to the wiki's root.
    path: RelativePath,
    /// Whether the text read holds a merge conflict marker.
    conflicted: bool,
    /// The notices v1 emits before it prunes a row: the index's creation,
    /// then each entry whose name the naming policy refuses.
    head: Vec<Notice>,
    /// Each row the index holds whose target the folder does not list, in
    /// the index's order.
    pruned: Vec<Link>,
    /// The texts of the index a later step reads ([`Kept::admit`]) and the
    /// notices v1 emits after the pruned rows', each row added and each
    /// desc overwritten, or the failure v1 raises after it prunes the rows.
    rest: Result<(Option<Kept>, Vec<Notice>), PlanError>,
}

/// Plans every file of the wiki the listing is of that `tree`, a walk of
/// it, reaches, as v1's `_plan` does, under the stamp `now`.
///
/// The folders are judged again first ([`judge`]), then stage A plans every
/// page ([`stage_pages`](crate::plan::stage_pages)) and the block of every
/// index ([`stage_index_blocks`]), stage B builds the rows of every index
/// ([`stage_index_rows`]), and [`finish`] makes the plan. `titles_required`
/// is the titles policy, `settings` gives the naming policy, and `listed`
/// names the files whose texts a later step reads.
///
/// The walk may start from any folder. A managed read refuses a link on
/// the path between that folder and the root.
///
/// # Errors
///
/// Returns the failure v1 raises first: a page's, in the walk's order,
/// before an index's, deepest folder first, and within one index at v1's
/// step. Each is described at [`PlanError`]. The notices of the fence,
/// which a pruned row's target may ask git for, stay in the [`Run`].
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
        listed,
        None,
        context,
    )
}

/// Plans every file as [`plan`] does, with `root_text` read as the text of
/// the root index, which is not written yet: `init` plans a new wiki before
/// its first write, and writes the root index that text before it writes
/// the plan. No file is listed.
///
/// # Errors
///
/// Returns the failure [`plan`] returns.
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
        &Listed::default(),
        Some(root_text),
        context,
    )
}

/// Plans every file as [`plan`] does, with `root_text`, where given, read
/// as the text of the root index.
#[expect(
    clippy::too_many_arguments,
    reason = "both planners share this pass, but only one supplies an unwritten root index"
)]
fn planned(
    listing: &mut Listing<'_>,
    settings: &Settings,
    tree: Tree,
    now: String,
    titles_required: bool,
    listed: &Listed,
    root_text: Option<&str>,
    context: Context<'_>,
) -> Run<Plan, PlanError> {
    let root = listing.root().to_path_buf();
    let tree = judge(&root, tree);
    let staged = crate::plan::stage_pages(&root, &tree, &now, titles_required, listed, context)
        .and_then(|pages| {
            let drafts = stage_blocks(&root, &tree, &now, titles_required, root_text, context)?;
            let indexes = stage_index_rows(
                &root, &tree, &pages, drafts, &now, settings, listed, context,
            )?;
            Ok((pages, indexes))
        });
    match staged {
        Ok((pages, indexes)) => finish(listing, now, pages, indexes, context),
        Err(error) => Run {
            result: Err(error),
            notices: Vec::new(),
        },
    }
}

/// Returns the walked folders of `tree` below `root`, a resolved path, that
/// still stand, as v1 judges each before it plans from it.
///
/// A folder that is now a link, or no folder, is dropped with every folder
/// below it, and so are its pages. A folder is dropped from the folders its
/// parent lists too where it is dropped, or where the walk listed it and
/// found it gone before it could list it in turn, as v1's listing of the
/// parent then holds none of it. Whether a folder can be read is not judged:
/// one that cannot fails at the read of its index.
pub fn judge(root: &Path, tree: Tree) -> Tree {
    let mut dropped: HashSet<RelativePath> = HashSet::new();
    let mut folders: Vec<Folder> = Vec::with_capacity(tree.folders.len());
    for folder in tree.folders {
        let path = absolute(root, &folder.path);
        let plain = !is_link(&path) && is_dir(&path);
        let parent = parent(&folder.path);
        if !plain || parent.is_some_and(|parent| dropped.contains(&parent)) {
            dropped.insert(folder.path);
            continue;
        }
        folders.push(folder);
    }
    let kept: HashSet<RelativePath> = folders.iter().map(|folder| folder.path.clone()).collect();
    for folder in &mut folders {
        folder.folders.retain(|child| kept.contains(child));
    }
    Tree {
        folders,
        excluded: tree.excluded,
    }
}

/// Runs stage A for indexes: reads the index of every folder of `tree`, the
/// judged walk of the wiki at `root`, and settles its block, on the ambient
/// pool, under the stamp `now`.
///
/// The answers come deepest folder first, the n-th standing at
/// `Position::Index(n)`. An index is read once, and is absent where it is
/// not there. A folder path that cannot be written in an index leaves its
/// index untouched, with a name warning. An index whose block is no mapping,
/// a mapping no writer can reach, or a block its repair would break is
/// kept as it is written, with a
/// `frontmatter_malformed` notice; one that has no closed block is kept,
/// with an `index_truncated` notice. Any other is repaired as a page's is,
/// or gains a fresh block where it is absent, and the placeholder title is
/// seeded where `titles_required` asks.
///
/// Each answer is the draft of its index, or the failure v1 raises as it
/// reads the index, names it or repairs its block, which stage B hands on
/// at the index's place.
///
/// # Errors
///
/// Returns [`Interrupted`] where `context` asks the run to stop.
pub fn stage_index_blocks(
    root: &Path,
    tree: &Tree,
    now: &str,
    titles_required: bool,
    context: Context<'_>,
) -> Result<Vec<Result<IndexDraft, PlanError>>, Interrupted> {
    stage_blocks(root, tree, now, titles_required, None, context)
}

/// Runs stage A for indexes as [`stage_index_blocks`] does, with
/// `root_text`, where given, read as the text of the root index.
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
        let held = root_text.filter(|_| folder.path.is_root());
        Ok(draft_index(
            root,
            &folder.path,
            Position::Index(number),
            now,
            titles_required,
            held,
        ))
    })
}

/// Runs stage B for indexes: builds the rows of every index of `tree`, the
/// judged walk of the wiki at `root`, and renders it, on the ambient pool,
/// from `drafts`, stage A's answers for the indexes, and `pages`, stage
/// A's for the pages.
///
/// A folder's rows are the link of its parent, of each folder in it and of
/// each file in it, as the walk lists them, less the pages stage A found
/// gone. A row the index holds keeps its desc and its target as written
/// where its target matches an entry unambiguously; any other row
/// is added, and a row whose target is not listed is pruned. A label takes
/// the category its file's block gives, and a row its file's desc where
/// that is authored and differs from the row's but for its white space.
/// What an index reads of another file is the fields stage A read of it,
/// where v1 has planned the file before the index, and otherwise the
/// file's text on the disk, as v1 reads it. Each worker drops an unchanged
/// rendering. Once every worker has finished reading child fields, the
/// pass moves the sources a later step reads out of their drafts.
///
/// # Errors
///
/// Returns [`Interrupted`] where `context` asks the run to stop.
#[expect(
    clippy::too_many_arguments,
    reason = "stage B borrows page records but consumes the drafts to release their texts"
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

/// Runs stage B for indexes as [`stage_index_rows`] does, and runs `check`
/// on each folder whose index its worker plans, while the index's texts and
/// the fields of the plan's files are in hand: what `lint` checks of a
/// folder and its index.
///
/// `pages` is stage A's answer for the pages: each page's fields, read
/// from it as the plan of its index needs them, `None` for a page found
/// gone. The check sees an [`IndexView`] of the folder, and runs where the
/// plan of the index does not fail; its answer is handed on beside the
/// index's record, `None` where it did not run.
///
/// # Errors
///
/// Returns [`Interrupted`] where `context` asks the run to stop.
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
    let mut gone: HashSet<&RelativePath> = HashSet::new();
    for (path, stage) in page::pages(tree).into_iter().zip(pages) {
        match stage {
            Some(stage) => {
                children.insert(path, stage.staged.position, &stage.fields);
            }
            None => {
                gone.insert(path);
            }
        }
    }
    for draft in drafts.iter().flatten() {
        children.insert(&draft.path, draft.position, &draft.fields);
    }
    let items = tree.folders.par_iter().rev().zip(&drafts);
    let built = parallel::map(items, context, |(folder, draft)| {
        Ok::<_, Interrupted>(draft.as_ref().ok().map(|draft| {
            // List the folder as the walk did, less the pages gone since.
            let files: Vec<&RelativePath> = folder
                .files
                .iter()
                .filter(|file| !gone.contains(file))
                .collect();
            let stems: Vec<bool> = files
                .iter()
                .map(|file| name::links_by_stem(root, file))
                .collect();
            let (parsed, delimiter) = read_rows(draft, folder, &files, &stems, &children);
            let Built { head, pruned, rest } = index_rows(
                root, folder, draft, &parsed, delimiter, &files, &stems, &children, now, settings,
            )?;
            let checked = rest.as_ref().ok().map(|(planned, _)| {
                let index = draft.source.text.as_deref().map(|text| CheckedFile {
                    kind: FileKind::Index,
                    path: &draft.path,
                    text,
                    crlf: draft.source.crlf,
                    block: draft.block.as_ref(),
                    planned,
                    refusal: draft.refusal(),
                });
                check(&IndexView {
                    folder,
                    files: &files,
                    stems: &stems,
                    index,
                    parsed: &parsed,
                    delimiter,
                    children: &children,
                })
            });
            let retain = if matches!(delimiter, IndexDelimiter::Ambiguous(_)) {
                Retain::Nothing
            } else {
                retain
            };
            let rest = rest.map(|(planned, tail)| {
                let replacement = match retain {
                    Retain::ForUpdate(_) => draft.source.replacement(planned),
                    Retain::Nothing => None,
                };
                (replacement, tail)
            });
            Ok::<_, PlanError>((Built { head, pruned, rest }, checked, retain))
        }))
    })?;
    Ok(drafts
        .into_iter()
        .zip(built)
        .map(|(draft, built)| {
            let mut checked = None;
            let outcome = draft.and_then(|draft| {
                let built =
                    built.expect("stage B should build the rows of every index stage A drafted");
                let (Built { head, pruned, rest }, found, retain) = built?;
                checked = found;
                let rest = rest.map(|(replacement, tail)| {
                    let kept = match (retain, draft.body) {
                        (Retain::Nothing, _) | (_, Body::Kept(_)) => None,
                        (Retain::ForUpdate(listed), Body::Planned(_)) => Kept::from_replacement(
                            draft.source,
                            replacement,
                            listed.holds(&draft.path),
                        ),
                    };
                    (kept, tail)
                });
                Ok(Box::new(Rows {
                    position: draft.position,
                    path: draft.path,
                    conflicted: draft.conflicted,
                    head,
                    pruned,
                    rest,
                }))
            });
            (IndexStage { outcome }, checked)
        })
        .collect())
}

/// Makes the plan stamped `now` from what the stages found, as the pass
/// after them: the pages, then each index deepest folder first, asking for
/// each row an index prunes, in turn, whether a link, an exclude pattern or
/// the fence of `listing` takes out its target, which a notice then names
/// before the row's own.
///
/// # Errors
///
/// Returns the failure of the first index in v1's order whose plan failed,
/// with a failure to ask about a pruned row's target at its row. The
/// notices of the fence stay in the [`Run`].
pub fn finish(
    listing: &mut Listing<'_>,
    now: String,
    pages: Vec<Option<PageStage>>,
    indexes: Vec<IndexStage>,
    context: Context<'_>,
) -> Run<Plan, PlanError> {
    let mut notices = Vec::new();
    let mut files: Vec<Staged> = pages
        .into_iter()
        .flatten()
        .map(|page| page.staged)
        .collect();
    let mut result = Ok(());
    for index in indexes {
        match finish_index(listing, index, context, &mut notices) {
            Ok(staged) => files.push(staged),
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }
    Run {
        result: result.map(|()| Plan::new(now, files)),
        notices,
    }
}

/// Returns the record of one index stage B built, its pruned rows' causes
/// asked of `listing`, whose fence's notices are pushed onto `notices`.
fn finish_index(
    listing: &mut Listing<'_>,
    index: IndexStage,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Staged, PlanError> {
    let Rows {
        position,
        path,
        conflicted,
        head,
        pruned,
        rest,
    } = *index.outcome?;
    let mut emitted = head;
    let index = path.as_str().to_owned();
    for Link { target, label, .. } in pruned {
        match link::skip_cause(listing, &target, context, notices)? {
            Some(SkipCause::Link) => emitted.push(Notice::SymlinkSkip {
                path: index.clone(),
                target: target.clone(),
                label: label.clone(),
            }),
            Some(SkipCause::Pattern(pattern)) => emitted.push(Notice::ExcludeSkip {
                path: index.clone(),
                target: target.clone(),
                label: label.clone(),
                pattern,
            }),
            Some(SkipCause::Gitignore) => emitted.push(Notice::GitignoreSkip {
                path: index.clone(),
                target: target.clone(),
                label: label.clone(),
            }),
            None => {}
        }
        emitted.push(Notice::LinkPrune {
            path: index.clone(),
            target,
            label,
        });
    }
    let (kept, tail) = rest?;
    emitted.extend(tail);
    Ok(Staged {
        position,
        path,
        conflicted,
        kept,
        notices: emitted,
    })
}

/// Reads the index of `folder` below `root`, or takes `held` as its text
/// where it is not written yet, and settles its block, as the steps of v1's
/// `_plan_index` before its listing do.
fn draft_index(
    root: &Path,
    folder: &RelativePath,
    position: Position,
    now: &str,
    titles_required: bool,
    held: Option<&str>,
) -> Result<IndexDraft, PlanError> {
    // Read the index once, and name it; an index not written yet is held.
    let path = index_of(folder);
    let source = match held {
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
    // NOTE: The root's name is read from the block of its index as read,
    // where v1 reads the index again: a run reads each file once.
    let name = if folder.is_root() {
        name::root_name_from(root, block.as_ref()).map_err(|error| match error {
            name::ReadRootNameError::Field(ReadFieldError::NoKeyLine(key)) => {
                PlanError::Index(PlanPageError::NoKeyLine { key })
            }
            error => PlanError::RootName(error),
        })?
    } else {
        name::entry_name(root, folder)
    };
    let conflicted = source.text.as_deref().is_some_and(conflict::is_conflicted);
    // The folder is part of every child target, including when the sweep
    // starts below an invalid ancestor. A root's own name is a heading only.
    if folder.as_str().contains(LINK_DELIMITERS) || name.contains(['\r', '\n']) {
        let notice = Notice::NameSkip {
            path: path.as_str().to_owned(),
            reason: "cannot render the folder path in an index".to_owned(),
        };
        return Ok(kept(position, path, source, conflicted, block, now, notice));
    }
    // Keep a block no writer can edit as it is written, repair any other,
    // and build one where the index is absent.
    let (read, frontmatter, restamped) = match source.text {
        Some(_) => {
            let Some(read) = block else {
                let notice = Notice::IndexTruncated {
                    path: path.as_str().to_owned(),
                };
                return Ok(kept(position, path, source, conflicted, None, now, notice));
            };
            let reason = if read.is_nonmapping() {
                Some(NONMAPPING)
            } else if read.is_unaddressable() {
                Some(UNADDRESSABLE)
            } else {
                None
            };
            if let Some(reason) = reason {
                let notice = malformed(&path, reason);
                return Ok(kept(
                    position,
                    path,
                    source,
                    conflicted,
                    Some(read),
                    now,
                    notice,
                ));
            }
            let options = RepairOptions {
                title: true,
                category: true,
                order: true,
            };
            let repaired = read.repair(&name, now, options).map_err(index_error)?;
            let restamped = repaired.restamp_updated(now).map_err(index_error)?;
            if let Some(reason) =
                page::refuse_repair(&read, &repaired, &restamped).map_err(index_error)?
            {
                let notice = malformed(&path, reason);
                return Ok(kept(
                    position,
                    path,
                    source,
                    conflicted,
                    Some(read),
                    now,
                    notice,
                ));
            }
            (Some(read), repaired, Some(restamped))
        }
        None => {
            let fresh = wiki_format::build_frontmatter(&name, now, now, PLACEHOLDER_DESC);
            (None, fresh, None)
        }
    };
    // Seed the title, and read the heading and the fields the parent's index
    // reads from the block as a write leaves it.
    let (frontmatter, written) =
        settled(read.as_ref(), frontmatter, restamped, now, titles_required);
    let heading = written
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|written| {
            written
                .title()
                .map_err(|ReadFieldError::NoKeyLine(key)| PlanPageError::NoKeyLine { key })
        })
        .map(|title| if title.is_empty() { name } else { title });
    let fields = page::child_fields(
        frontmatter.as_str(),
        Some(&frontmatter),
        written.as_ref().ok(),
        now,
    );
    Ok(IndexDraft {
        position,
        path,
        source,
        conflicted,
        fields,
        block: read,
        body: Body::Planned(Box::new(Drafted {
            frontmatter,
            heading,
        })),
    })
}

/// Returns the block `frontmatter` with the placeholder title seeded where
/// `titles_required` asks, and that block as a write leaves it, given
/// `read`, the block as read where the index has one, and `restamped`, the
/// block with its stamp written where the caller has written it, or the
/// error v1 raises as it writes the stamp.
fn settled(
    read: Option<&Frontmatter>,
    frontmatter: Frontmatter,
    restamped: Option<Frontmatter>,
    now: &str,
    titles_required: bool,
) -> (Frontmatter, Result<Frontmatter, PlanPageError>) {
    // The placeholder lands under the first name, and a write orders the
    // block, so the plan orders it too.
    let (frontmatter, restamped) = if titles_required {
        let seeded = page::reused(read, frontmatter.seed_title_placeholder())
            .order()
            .strip_blank_lines();
        if seeded == frontmatter {
            (frontmatter, restamped)
        } else {
            (seeded, None)
        }
    } else {
        (frontmatter, restamped)
    };
    let restamped = match restamped {
        Some(restamped) => Ok(restamped),
        None => frontmatter
            .restamp_updated(now)
            .map_err(PlanPageError::from),
    };
    let written = restamped.map(|restamped| page::as_written(&frontmatter, restamped));
    (frontmatter, written)
}

/// Returns the draft of an index kept as it is written, whose block as read
/// is `block`, with `notice`.
fn kept(
    position: Position,
    path: RelativePath,
    source: Source,
    conflicted: bool,
    block: Option<Frontmatter>,
    now: &str,
    notice: Notice,
) -> IndexDraft {
    let text = source.text.as_deref().unwrap_or_default();
    // The writer skips this index, so aliases of `updated` keep the stored stamp.
    let fields = page::child_fields(text, block.as_ref(), block.as_ref(), now);
    IndexDraft {
        position,
        path,
        source,
        conflicted,
        fields,
        block,
        body: Body::Kept(notice),
    }
}

/// Returns the notice of an index whose block is kept as it is written,
/// for `reason`.
fn malformed(path: &RelativePath, reason: &str) -> Notice {
    Notice::FrontmatterMalformed {
        path: path.as_str().to_owned(),
        reason: reason.to_owned(),
    }
}

/// Returns the failure of a writer of an index's block, where v1 raises
/// `IndexError`.
fn index_error(error: RepairError) -> PlanError {
    PlanError::Index(PlanPageError::from(error))
}

/// Reads the rows against the child descriptions stage A found. Only
/// an index with an unescaped break among its rows needs the lookup.
fn read_rows(
    draft: &IndexDraft,
    folder: &Folder,
    files: &[&RelativePath],
    stems: &[bool],
    children: &Children<'_>,
) -> (Index, IndexDelimiter) {
    let text = draft.source.text.as_deref().unwrap_or_default();
    let desc = |path: &RelativePath| {
        children
            .seen_from(draft.position, path)
            .and_then(|fields| fields.desc.as_ref().ok()?.as_deref())
            .unwrap_or_default()
    };
    let folders = folder
        .folders
        .iter()
        .map(|child| (folder_target(child), desc(&index_of(child))));
    let files = files
        .iter()
        .zip(stems)
        .map(|(path, &stem)| (file_target(path, stem), desc(path)));
    marker::parse_index(text, folders.chain(files), |&desc| desc.to_owned())
}

/// What stage B makes of one index, as [`Rows`] holds it, with `T` in the
/// place of the texts a later step reads: the planned text, as it is built,
/// and then what is kept of it.
struct Built<T> {
    /// The notices v1 emits before it prunes a row.
    head: Vec<Notice>,
    /// Each row the index holds whose target the folder does not list.
    pruned: Vec<Link>,
    /// `T` and the notices v1 emits after the pruned rows', or the failure
    /// v1 raises after it prunes the rows.
    rest: Result<(T, Vec<Notice>), PlanError>,
}

/// Builds the rows of the index of `folder` below `root` from `draft`, and
/// renders it, as the steps of v1's `_plan_index` from its listing on do.
/// `files` are the files of the folder the plan lists, and `stems` says
/// whether each is linked by its stem.
///
/// # Errors
///
/// Returns the failure v1 raises before it prunes a row: the naming policy
/// fails on an entry's name, or a category cannot be read.
#[expect(
    clippy::too_many_arguments,
    reason = "workers borrow shared page fields and each folder's filtered listing separately"
)]
fn index_rows(
    root: &Path,
    folder: &Folder,
    draft: &IndexDraft,
    parsed: &Index,
    delimiter: IndexDelimiter,
    files: &[&RelativePath],
    stems: &[bool],
    children: &Children<'_>,
    now: &str,
    settings: &Settings,
) -> Result<Built<String>, PlanError> {
    let index = draft.path.as_str();
    let skipped = |notice| Built {
        head: vec![notice],
        pruned: Vec::new(),
        rest: Ok((draft.source.text.clone().unwrap_or_default(), Vec::new())),
    };
    let drafted = match &draft.body {
        Body::Kept(notice) => return Ok(skipped(notice.clone())),
        Body::Planned(drafted) => drafted,
    };
    if matches!(delimiter, IndexDelimiter::Ambiguous(_)) {
        return Ok(skipped(Notice::IndexAmbiguous {
            path: index.to_owned(),
        }));
    }
    let expected = expected_links(&folder.path, &folder.folders, files, stems);
    let mut head = Vec::new();
    if draft.source.text.is_none() {
        head.push(Notice::IndexCreate {
            path: index.to_owned(),
        });
    }
    // Drop the rows of the entries whose names the naming policy refuses.
    let mut invalid: HashSet<String> = HashSet::new();
    for child in &folder.folders {
        if let Some(violation) = settings.name_violation(PurePath::name_of(child.as_str()))? {
            head.push(Notice::NameSkip {
                path: child.as_str().to_owned(),
                reason: violation.to_string(),
            });
            invalid.insert(folder_target(child));
        }
    }
    for (file, &stem) in files.iter().zip(stems) {
        let linked = if stem {
            PurePath::stem_of(file.as_str())
        } else {
            PurePath::name_of(file.as_str())
        };
        if let Some(violation) = settings.name_violation(linked)? {
            // A page whose name would split the heading already warned
            // when its worker refused to edit it.
            if !linked.contains(['\r', '\n']) || PurePath::suffix_of(file.as_str()) != PAGE_SUFFIX {
                head.push(Notice::NameSkip {
                    path: file.as_str().to_owned(),
                    reason: violation.to_string(),
                });
            }
            invalid.insert(file_target(file, stem));
        }
    }
    let expected: Vec<(String, String)> = expected
        .into_iter()
        .filter(|(target, _)| !invalid.contains(target))
        .collect();
    let labels = child_labels(root, folder, files, stems, children, draft.position, now)?;
    let Merged {
        rows,
        aliases,
        pruned,
        added,
    } = merge_links(&parsed.links, &expected, &labels, files, stems);
    let mut links = sort_links(rows);
    let rest = (|| {
        let mut tail: Vec<Notice> = added
            .into_iter()
            .map(|Link { target, label, .. }| Notice::LinkAdd {
                path: index.to_owned(),
                target,
                label,
            })
            .collect();
        let overwritten = propagate(root, draft, &mut links, &aliases, children, now)?;
        // A short conflict can span several rows. Compare the descriptions
        // after escaping them together so a repeated check reports no change.
        wiki_format::escape_row_conflicts(
            Some(&drafted.frontmatter),
            &mut links,
            &parsed.user_content,
        );
        for (row, desc, relative) in overwritten {
            let link = &links[row];
            if link.desc != desc {
                tail.push(Notice::DescOverwrite {
                    path: index.to_owned(),
                    target: link.target.clone(),
                    label: link.label.clone(),
                    page: Some(relative.as_str().to_owned()),
                });
            }
        }
        let heading = drafted.heading.clone().map_err(PlanError::Index)?;
        let planned = wiki_format::render_index(
            &heading,
            &drafted.frontmatter,
            &links,
            &parsed.user_content,
            DELIMITER,
        );
        Ok((planned, tail))
    })();
    Ok(Built { head, pruned, rest })
}

/// Returns the rows a folder's listing gives, each as its target and its
/// label, as v1's `_build_expected_links` does: the parent's index, but for
/// the root's own, then each folder in it, then each file, a page by its
/// stem where `stems` says so and any other file by its name.
pub(crate) fn expected_links(
    folder: &RelativePath,
    folders: &[RelativePath],
    files: &[&RelativePath],
    stems: &[bool],
) -> Vec<(String, String)> {
    let mut expected = Vec::with_capacity(1 + folders.len() + files.len());
    if let Some(parent) = parent(folder) {
        expected.push((folder_target(&parent), PARENT.to_owned()));
    }
    for child in folders {
        let label = format!("{}/", PurePath::name_of(child.as_str()));
        expected.push((folder_target(child), label));
    }
    for (file, &stem) in files.iter().zip(stems) {
        let label = if stem {
            PurePath::stem_of(file.as_str())
        } else {
            PurePath::name_of(file.as_str())
        };
        expected.push((file_target(file, stem), label.to_owned()));
    }
    // A label is a name to read, composed as a name is; a target keeps the
    // bytes the file system finds the entry by.
    expected
        .into_iter()
        .map(|(target, label)| (target, unicode::nfc(&label).into_owned()))
        .collect()
}

/// Returns the label of each row whose file's block gives a category, by
/// its target, as v1's `_read_child_labels` does: the category in brackets
/// before the row's own label. The folders of `folder` are read first,
/// each by its index, then each page of `files`.
///
/// # Errors
///
/// Returns the failure of a file's read from the disk, and v1's
/// `IndexError` where a category cannot be read.
fn child_labels(
    root: &Path,
    folder: &Folder,
    files: &[&RelativePath],
    stems: &[bool],
    children: &Children<'_>,
    reader: Position,
    now: &str,
) -> Result<HashMap<String, String>, PlanError> {
    let mut labels = HashMap::new();
    for child in &folder.folders {
        let category = child_category(root, &index_of(child), children, reader, now)?;
        if !category.is_empty() {
            let name = PurePath::name_of(child.as_str());
            let label = format!("[{category}] {name}/");
            labels.insert(folder_target(child), unicode::nfc(&label).into_owned());
        }
    }
    for (file, &stem) in files.iter().zip(stems) {
        if PurePath::suffix_of(file.as_str()) != PAGE_SUFFIX {
            continue;
        }
        let category = child_category(root, file, children, reader, now)?;
        if !category.is_empty() {
            let linked = if stem {
                PurePath::stem_of(file.as_str())
            } else {
                PurePath::name_of(file.as_str())
            };
            let label = format!("[{category}] {linked}");
            labels.insert(file_target(file, stem), unicode::nfc(&label).into_owned());
        }
    }
    Ok(labels)
}

/// Copies authored page descriptions into the rows that name them, keeping
/// the row's wrapping when only whitespace differs. Returns the position,
/// original description and page of each row that may need a notice.
///
/// Placeholder descriptions need no notice.
///
/// # Errors
///
/// Returns the failure of a file's read from the disk, and v1's
/// `IndexError` where a desc cannot be read.
fn propagate(
    root: &Path,
    draft: &IndexDraft,
    links: &mut [Link],
    aliases: &HashMap<&str, &str>,
    children: &Children<'_>,
    now: &str,
) -> Result<Vec<(usize, String, RelativePath)>, PlanError> {
    let mut overwritten = Vec::new();
    let mut plain = HashMap::new();
    for (row, link) in links.iter_mut().enumerate() {
        if link.label == PARENT {
            continue;
        }
        // A row with no page behind it, or whose page resolves outside the
        // root, carries no desc to take.
        // A preserved spelling may name a different file on this volume.
        // Read the child by the spelling that the walk admitted.
        let target = aliases
            .get(link.target.as_str())
            .copied()
            .unwrap_or(&link.target);
        let Some(child) = name::target_page(root, target) else {
            continue;
        };
        if !resolves_inside(root, &child, &mut plain) {
            continue;
        }
        let relative = row_page(target, &child);
        let Some(fields) = child_read(root, &relative, children, draft.position, now)? else {
            continue;
        };
        let desc = fields
            .desc
            .as_ref()
            .map_err(|error| child_error(error.clone()))?;
        let Some(desc) = desc
            .as_deref()
            .filter(|desc| !desc.is_empty() && (*desc != PLACEHOLDER_DESC))
        else {
            continue;
        };
        // A reader keeps no white space at a line's end, so the desc is
        // compared without it, and a line that would read as the index's
        // own structure is escaped.
        let lines: Vec<&str> = text::strip(desc).split('\n').map(text::rstrip).collect();
        let desc = wiki_format::escape_desc(&lines.join("\n"), DELIMITER);
        // NOTE: Line breaks belong to a formatter: a row whose desc differs
        // only in its white space has converged, and keeps its own breaks.
        if text::split(&link.desc).eq(text::split(&desc)) {
            continue;
        }
        let previous = std::mem::replace(&mut link.desc, desc);
        if !previous.is_empty() && previous != PLACEHOLDER_DESC {
            overwritten.push((row, previous, relative));
        }
    }
    Ok(overwritten)
}

/// Returns the category of the block of `path` below `root` as the index at
/// `reader` reads it ([`child_read`]), empty where the file is gone.
///
/// # Errors
///
/// Returns the failure of the read from the disk, and v1's `IndexError`
/// where the category cannot be read.
fn child_category<'a>(
    root: &Path,
    path: &RelativePath,
    children: &'a Children<'a>,
    reader: Position,
    now: &str,
) -> Result<Cow<'a, str>, PlanError> {
    let Some(fields) = child_read(root, path, children, reader, now)? else {
        return Ok(Cow::Borrowed(""));
    };
    match fields {
        Cow::Borrowed(fields) => fields
            .category
            .as_deref()
            .map(Cow::Borrowed)
            .map_err(|error| child_error(error.clone())),
        Cow::Owned(fields) => fields.category.map(Cow::Owned).map_err(child_error),
    }
}

/// Returns the fields of the block of `path` below `root` as the index at
/// `reader` reads them: those stage A read, where v1 has planned the file
/// before that index, and else those of the file's text on the disk,
/// `None` where it is gone.
///
/// # Errors
///
/// Returns the failure of the read from the disk.
fn child_read<'a>(
    root: &Path,
    path: &RelativePath,
    children: &'a Children<'a>,
    reader: Position,
    now: &str,
) -> Result<Option<Cow<'a, ChildFields>>, PlanError> {
    if let Some(fields) = children.seen_from(reader, path) {
        return Ok(Some(Cow::Borrowed(fields)));
    }
    Ok(disk_fields(root, path, now)?.map(Cow::Owned))
}

/// Returns the fields of the block of `path` below `root` as its text on
/// the disk holds them, under the stamp `now`, `None` where it is gone.
///
/// # Errors
///
/// Returns the failure of the read.
pub(crate) fn disk_fields(
    root: &Path,
    path: &RelativePath,
    now: &str,
) -> Result<Option<ChildFields>, ReadError> {
    let Some(text) = read::current_text(root, path, None)? else {
        return Ok(None);
    };
    Ok(Some(page::child_fields(&text, None, None, now)))
}

/// Returns the page the row target `target` names, where `child` is the
/// file [`name::target_page`] finds for it: the target as written where it
/// holds its suffix, and else the target with the suffix a link drops,
/// which the name of the file found tells apart.
pub(crate) fn row_page(target: &str, child: &Path) -> RelativePath {
    let literal = child.file_name().map(|name| name.as_bytes())
        == Some(PurePath::new(target).name().as_bytes());
    let page = if literal {
        target.to_owned()
    } else {
        format!("{target}{PAGE_SUFFIX}")
    };
    RelativePath::new(page)
        .expect("a row's target should be a path the walk spells, in one normal form or another")
}

/// Returns the failure of the read of another file's field, where v1
/// raises `IndexError`.
fn child_error(error: ReadChildError) -> PlanError {
    let key = match error {
        ReadChildError::Stamp(RepairError::NoKeyLine(key))
        | ReadChildError::Field(ReadFieldError::NoKeyLine(key)) => key,
    };
    PlanError::Index(PlanPageError::NoKeyLine { key })
}

/// The rows of an index once [`merge_links`] has merged them.
struct Merged<'a> {
    /// The rows, in the order of the rows expected.
    rows: Vec<Link>,
    /// Targets kept under a different spelling, mapped to the listed one.
    aliases: HashMap<&'a str, &'a str>,
    /// The rows to prune, in the index's order.
    pruned: Vec<Link>,
    /// The rows added, in the order of the rows expected.
    added: Vec<Link>,
}

/// Returns `links` merged with the rows `expected` gives, each a target and
/// its label, as v1's `_merge_links` does: the rows, in the order of
/// `expected`, then the rows of `links` to prune, in their order, then the
/// rows added.
///
/// Match exact spellings first, then composed names where one row and one
/// entry remain. A matched row keeps its target as written and its desc,
/// the last row of a target winning, and takes the label `labels` gives its
/// target, or else its own. A new row takes the placeholder desc, or none
/// for the parent's. An unmatched row is pruned, but for a parent's.
fn merge_links<'a>(
    links: &'a [Link],
    expected: &'a [(String, String)],
    labels: &HashMap<String, String>,
    files: &[&RelativePath],
    stems: &[bool],
) -> Merged<'a> {
    let LinkMatches {
        matched,
        mut held,
        aliases,
    } = match_links(links, expected);
    // When an asset disappears, the page beside it takes over its stem.
    // Only a pair of old rows identifies that change. A lone "a.md" row
    // could have belonged to a page named "a.md.md".
    let mut pages = HashMap::new();
    if held.keys().any(|target| target.ends_with(PAGE_SUFFIX)) {
        // The two rows can spell the same name in different Unicode forms.
        // Match the full filenames independently, with the same alias rules.
        let names = files
            .iter()
            .zip(stems)
            .filter_map(|(file, &stem)| stem.then_some(file.as_str()));
        let full = match_targets(held.clone(), names.clone());
        for (name, page) in names.zip(full.matched) {
            if let Some(page) = page {
                let stem = name.strip_suffix(PAGE_SUFFIX).expect("a page has a suffix");
                pages.insert(stem, page.target.as_str());
            }
        }
    }
    let mut rows = Vec::with_capacity(expected.len());
    let mut added = Vec::new();
    for ((target, base), link) in expected.iter().zip(matched) {
        let label = labels.get(target).unwrap_or(base).clone();
        if let Some(link) = link {
            let desc = if let Some(&name) = pages.get(target.as_str())
                && let Some(page) = held.remove(name)
            {
                held.insert(&link.target, link);
                &page.desc
            } else {
                &link.desc
            };
            rows.push(Link {
                target: link.target.clone(),
                label,
                desc: desc.clone(),
            });
            continue;
        }
        let desc = if base == PARENT { "" } else { PLACEHOLDER_DESC };
        let link = Link {
            target: target.clone(),
            label,
            desc: desc.to_owned(),
        };
        if base != PARENT {
            added.push(link.clone());
        }
        rows.push(link);
    }
    let pruned = links
        .iter()
        .filter(|link| held.contains_key(link.target.as_str()) && (link.label != PARENT))
        .cloned()
        .collect();
    Merged {
        rows,
        aliases,
        pruned,
        added,
    }
}

/// How the rows of an index correspond to its folder's listing.
#[derive(Debug)]
pub(crate) struct LinkMatches<'a> {
    /// One existing row per expected target, in listing order.
    pub(crate) matched: Vec<Option<&'a Link>>,
    /// The remaining rows by target.
    pub(crate) held: HashMap<&'a str, &'a Link>,
    /// Targets kept under a different spelling, mapped to the listed one.
    pub(crate) aliases: HashMap<&'a str, &'a str>,
}

/// Matches the rows of an index for both the planner and lint. An exact
/// spelling always wins.
pub(crate) fn match_links<'a>(
    links: &'a [Link],
    expected: &'a [(String, String)],
) -> LinkMatches<'a> {
    let mut held = HashMap::with_capacity(links.len());
    for link in links {
        held.insert(link.target.as_str(), link);
    }
    match_targets(held, expected.iter().map(|(target, _)| target.as_str()))
}

/// Assign exact targets before considering unique Unicode aliases.
fn match_targets<'a>(
    mut held: HashMap<&'a str, &'a Link>,
    targets: impl Iterator<Item = &'a str> + Clone,
) -> LinkMatches<'a> {
    let mut matched: Vec<_> = targets.clone().map(|target| held.remove(target)).collect();
    let mut aliases = HashMap::new();
    // Distinct files can share a composed name. A row may supply its
    // description once, and only where its destination is unambiguous.
    if !held.is_empty() && matched.iter().any(Option::is_none) {
        let mut available = HashMap::new();
        for &target in held.keys() {
            available
                .entry(unicode::nfc(target))
                .and_modify(|entry| *entry = None)
                .or_insert(Some(target));
        }
        let mut missing = HashMap::new();
        for (slot, target) in matched.iter_mut().zip(targets) {
            if slot.is_none() {
                missing
                    .entry(unicode::nfc(target))
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some((slot, target)));
            }
        }
        for (name, slot) in missing {
            if let Some((slot, listed)) = slot
                && let Some(&Some(target)) = available.get(&name)
            {
                *slot = held.remove(target);
                aliases.insert(target, listed);
            }
        }
    }
    LinkMatches {
        matched,
        held,
        aliases,
    }
}

/// Returns `links` in v1's order of rows (`_sort_links`): the parent's row,
/// then each row whose label gives a category, by its category and then
/// its name, then the rest by their labels, comparing texts by their code
/// points.
pub(crate) fn sort_links(links: Vec<Link>) -> Vec<Link> {
    let mut parents = Vec::new();
    let mut categorized = Vec::new();
    let mut uncategorized = Vec::new();
    for link in links {
        if link.label == PARENT {
            parents.push(link);
        } else if map::parse_category(&link.label).0.is_empty() {
            uncategorized.push(link);
        } else {
            categorized.push(link);
        }
    }
    categorized.sort_by_cached_key(|link| {
        let (category, name) = map::parse_category(&link.label);
        (category.to_owned(), name.to_owned())
    });
    uncategorized.sort_by(|a, b| a.label.cmp(&b.label));
    parents
        .into_iter()
        .chain(categorized)
        .chain(uncategorized)
        .collect()
}

/// Returns whether `child`, a file below `root`, lies under the root once
/// its links are resolved, as v1's `resolve().is_relative_to(root)` asks.
/// `plain` holds, for each folder a file has been asked of, whether it
/// resolves to itself under the root.
fn resolves_inside(root: &Path, child: &Path, plain: &mut HashMap<PathBuf, bool>) -> bool {
    // NOTE: A file that is no link, in a folder that resolves to itself,
    // resolves to itself, so each folder of an index's rows is resolved
    // once. Any folder on the way may be a link: one above the walk's
    // scope, or one swapped in since the judge.
    if let Some(folder) = child.parent()
        && !is_link(child)
    {
        let resolved = plain.entry(folder.to_path_buf()).or_insert_with(|| {
            path::realpath(folder, root)
                .is_ok_and(|resolved| (resolved == folder) && name::inside_root(root, folder))
        });
        if *resolved {
            return true;
        }
    }
    path::realpath(child, root).is_ok_and(|resolved| name::inside_root(root, &resolved))
}

/// Returns the target a row links the folder `folder` by: its index less
/// the suffix.
fn folder_target(folder: &RelativePath) -> String {
    let stem = INDEX.strip_suffix(PAGE_SUFFIX).unwrap_or(INDEX);
    if folder.is_root() {
        stem.to_owned()
    } else {
        format!("{folder}/{stem}")
    }
}

/// Returns the target a row links the file `file` by: its stem where
/// `stem` says so, and else its whole name.
fn file_target(file: &RelativePath, stem: bool) -> String {
    if stem {
        name::link_target(file).expect("a file should be below the root")
    } else {
        file.as_str().to_owned()
    }
}

/// Returns the index of `folder`.
fn index_of(folder: &RelativePath) -> RelativePath {
    if folder.is_root() {
        RelativePath::walked(INDEX.to_owned())
    } else {
        RelativePath::walked(format!("{folder}/{INDEX}"))
    }
}

/// Returns the folder `path` is in, or `None` for the root.
fn parent(path: &RelativePath) -> Option<RelativePath> {
    if path.is_root() {
        return None;
    }
    Some(match path.as_str().rsplit_once('/') {
        Some((parent, _)) => RelativePath::walked(parent.to_owned()),
        None => RelativePath::root(),
    })
}

/// Returns `path` below `root`, or the root itself, with no separator after
/// it, which would have the file system follow a link the root is.
fn absolute(root: &Path, path: &RelativePath) -> PathBuf {
    if path.is_root() {
        root.to_path_buf()
    } else {
        root.join(path.as_str())
    }
}

/// Returns whether `path` is a link, as `os.path.islink` asks.
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
}

/// Returns whether `path` is a folder, a link to one followed, as
/// `os.path.isdir` asks.
fn is_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}
