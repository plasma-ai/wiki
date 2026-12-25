//! Lint orchestration and ordered collection of parallel checks.
//!
//! Planning errors take precedence over all file checks. Once the plan
//! succeeds, [`pass`] visits each folder before its children, reversing the
//! order in which the planner builds indexes.

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::text;

use crate::child::RunChildError;
use crate::clock;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::git;
use crate::link;
use crate::link::FenceOwner;
use crate::link::LinkWikiError;
use crate::link::Links;
use crate::link::SharedFence;
use crate::lint::CheckFileError;
use crate::lint::Checks;
use crate::lint::Findings;
use crate::lint::FolderFindings;
use crate::lint::Issue;
use crate::lint::LinkCheck;
use crate::merge_driver;
use crate::merge_driver::MergeDriverError;
use crate::name;
use crate::name::RefuseNestedWikiError;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::plan;
use crate::plan::IndexDraft;
use crate::plan::IndexStage;
use crate::plan::PageStage;
use crate::plan::PlanError;
use crate::plan::Retain;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::root::Places;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
use crate::settings::ValidateNameError;
use crate::sweep;
use crate::sweep::Asked;
use crate::sweep::SweepError;
use crate::timing::Stage;
use crate::walk;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::PatternSource;
use crate::walk::Tree;
use crate::walk::WalkError;

/// An ordinary page name for testing Git's merge attributes at the root.
const PAGE_PROBE: &str = "page.md";

/// A failure of [`lint`].
#[derive(Debug, thiserror::Error)]
pub enum LintError {
    /// Settings are invalid or an external link folder aliases the wiki.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The requested scope cannot be resolved.
    #[error(transparent)]
    Scope(ResolveNameError),
    /// The scope lies inside a nested wiki.
    #[error(transparent)]
    Nested(#[from] RefuseNestedWikiError),
    /// The layout, tracked settings or untrackable rows failed a sweep check.
    #[error(transparent)]
    Sweep(SweepError),
    /// Git could not run a merge driver probe.
    #[error(transparent)]
    Git(RunChildError),
    /// A Git attributes file is a FIFO or the probe for it failed.
    #[error(transparent)]
    Attributes(MergeDriverError),
    /// The walk failed or could not classify a skipped target.
    #[error(transparent)]
    Walk(WalkError),
    /// The plan fails.
    #[error(transparent)]
    Plan(PlanError),
    /// A frontmatter field lacks a key line.
    #[error(transparent)]
    File(#[from] CheckFileError),
    /// Checking a link failed.
    #[error(transparent)]
    Links(LinkWikiError),
    /// The naming policy cannot judge a name.
    #[error(transparent)]
    Name(#[from] ValidateNameError),
    /// An index row's page cannot be read.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(LintError, ResolveNameError, Scope);
from_interruptible!(LintError, SweepError, Sweep);
from_interruptible!(LintError, RunChildError, Git);
from_interruptible!(LintError, MergeDriverError, Attributes);
from_interruptible!(LintError, WalkError, Walk);
from_interruptible!(LintError, PlanError, Plan);
from_interruptible!(LintError, LinkWikiError, Links);

/// Checks a folder without writing to the wiki.
///
/// An empty `name` checks the whole wiki. External wikis use `places` for
/// root discovery and `tzpath` for time zone data. A `pinned` Unix timestamp
/// in seconds replaces the wall clock.
///
/// Unknown settings keys precede all file issues on success. If a later
/// check fails after validation, the keys appear in the settings warnings.
///
/// # Errors
///
/// Returns the first [`LintError`] from settings validation, scope resolution,
/// sweep checks, Git probes, the walk or planning. If those succeed, [`pass`]
/// returns the first check failure in walk order. Earlier notices stay in the
/// [`Run`].
///
/// # Panics
///
/// Panics if `pinned` falls outside the range of [`clock::now`].
pub fn lint(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    places: Places<'_>,
    tzpath: &[PathBuf],
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Vec<Issue>, LintError> {
    Run::collect(|notices| {
        settings.validate().map_err(LintError::Settings)?;
        let root = listing.root().to_path_buf();
        let folders = settings.links().map_err(LintError::Settings)?;
        let links = Links::new(&root, folders, places, tzpath, listing.git());
        match check_scope(listing, settings, name, &links, pinned, context, notices) {
            Ok(mut issues) => {
                let (unknown, warnings) = settings.lint_warnings().map_err(LintError::Settings)?;
                notices.splice(..0, warnings);
                issues.splice(..0, unknown);
                Ok(issues)
            }
            Err(error) => {
                notices.splice(..0, settings.warnings().map_err(LintError::Settings)?);
                Err(error)
            }
        }
    })
}

fn check_scope(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    links: &Links<'_>,
    pinned: Option<i64>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<Issue>, LintError> {
    let root = links.root();
    let git = links.git();
    link::refuse_aliased_link_folders(root, links.folders()).map_err(LintError::Settings)?;
    let scope = if name.is_empty() {
        RelativePath::root()
    } else {
        name::resolve_folder(listing, name, context).into_result(notices)?
    };
    name::refuse_enclosing_wiki(root, &scope)?;
    sweep::refuse_legacy_layout(root)?;
    sweep::refuse_lost_settings(git, root, Asked::NotYet, context)?;
    warn_merge_wiring(listing, context, notices)?;

    // A repository needs the walk before the untrackable-row check. Elsewhere
    // the walk follows the link folder warnings and the clock read.
    let mut walk = |notices: &mut Vec<Notice>| {
        context
            .time(|| Stage::Walk, || listing.walk(&scope, context))
            .into_result(notices)
    };
    let walked = if git::in_repository(git, root) {
        let tree = walk(notices)?;
        sweep::untrackable_rows(git, root, &tree, context, notices)?;
        Some(tree)
    } else {
        None
    };
    notices.extend(link::missing_link_folders(links.folders()));
    let policy = settings.timestamp().map_err(LintError::Settings)?;
    let titles_required = settings.titles_required().map_err(LintError::Settings)?;
    let strict = settings.lint_strict().map_err(LintError::Settings)?;
    let now = clock::utc_now(policy, pinned);
    let tree = match walked {
        Some(tree) => tree,
        None => walk(notices)?,
    };

    let tree = plan::judge(root, tree);
    let fence = SharedFence::of(listing);
    let link_check = LinkCheck::new(links, PatternSource::Settings(settings), &fence, strict);
    let checks = Checks::new(
        root,
        settings,
        titles_required,
        policy,
        &now,
        &link_check,
        context,
    );
    let (pages, page_findings, indexes, folder_findings) = context.time(
        || Stage::Read,
        || {
            let (pages, page_findings) =
                check_pages(root, &tree, &now, titles_required, &checks, context)?;
            let drafts = plan::stage_index_blocks(root, &tree, &now, titles_required, context)?;
            let (indexes, folder_findings) = check_folders(
                root, &tree, &pages, drafts, &now, settings, &checks, context,
            )?;
            Ok::<_, LintError>((pages, page_findings, indexes, folder_findings))
        },
    )?;

    // Only the planner's Git fence warning belongs to lint. If the planner
    // reported it, suppress the copy from the first file to query the fence.
    let finished = plan::finish(listing, now, pages, indexes, context);
    let mut placed = HashSet::new();
    if finished.notices.contains(&Notice::GitFenceUnavailable) {
        placed.insert(FenceOwner::Host);
    }
    finished.into_result(notices)?;
    context.time(
        || Stage::Rules,
        || pass(&tree, page_findings, folder_findings, &mut placed, notices),
    )
}

type CheckedPages = (Vec<Option<PageStage>>, Vec<Option<Findings>>);
type CheckedFolders = (Vec<IndexStage>, Vec<Option<FolderFindings>>);

/// Plans and checks each page of the judged tree in walk order.
///
/// Both lists contain `None` for a page that disappeared after the walk.
/// Indexes need each surviving page's fields, so the worker keeps those
/// and releases the page text after the check.
///
/// # Errors
///
/// Returns [`LintError::Plan`] for the first page whose plan fails, or
/// [`LintError::Interrupted`] if the run stops.
pub fn check_pages(
    root: &Path,
    tree: &Tree,
    now: &str,
    titles_required: bool,
    checks: &Checks<'_>,
    context: Context<'_>,
) -> Result<CheckedPages, LintError> {
    let staged = plan::stage_checked_pages(
        root,
        tree,
        now,
        titles_required,
        Retain::Nothing,
        &|file| checks.page(file),
        context,
    )?;
    Ok(staged.into_iter().map(Option::unzip).unzip())
}

/// Builds index rows and checks each folder and its index, deepest first.
///
/// `pages` comes from [`check_pages`] and `drafts` from
/// [`plan::stage_index_blocks`]. An index planning failure stays with its
/// record for [`plan::finish`] to report in order.
///
/// # Errors
///
/// Returns [`LintError::Interrupted`] if the run stops.
#[expect(
    clippy::too_many_arguments,
    reason = "each is an input of the stage: the walk, stage A's records and the indexes' blocks, \
        the stamp, the naming policy, the checks and the run"
)]
pub fn check_folders(
    root: &Path,
    tree: &Tree,
    pages: &[Option<PageStage>],
    drafts: Vec<Result<IndexDraft, PlanError>>,
    now: &str,
    settings: &Settings,
    checks: &Checks<'_>,
    context: Context<'_>,
) -> Result<CheckedFolders, LintError> {
    let staged = plan::stage_checked_index_rows(
        root,
        tree,
        pages,
        drafts,
        now,
        settings,
        Retain::Nothing,
        &|view| checks.folder(view),
        context,
    )?;
    Ok(staged.into_iter().unzip())
}

/// Collects the findings of a successful plan in walk order.
///
/// Each folder and its index come first, followed by each file's name and
/// any page findings. Pass the lists from [`check_pages`] and [`check_folders`]
/// in their original orders. Each unavailable Git fence is reported at its
/// first use unless already in `placed`.
///
/// # Errors
///
/// Returns the first check failure in that order. Earlier notices remain
/// in `notices` and reported fences in `placed`.
///
/// # Panics
///
/// Panics if the findings omit a folder, a page slot or a listed file name.
pub fn pass(
    tree: &Tree,
    page_findings: Vec<Option<Findings>>,
    mut folder_findings: Vec<Option<FolderFindings>>,
    placed: &mut HashSet<FenceOwner>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<Issue>, LintError> {
    let mut issues = Vec::new();
    let mut take = |found: Findings| {
        notices.extend(found.noticed.place(placed));
        issues.extend(found.issues);
        found.failure.map_or(Ok(()), Err)
    };
    let mut pages = page_findings.into_iter();
    for folder in &tree.folders {
        let found = folder_findings
            .pop()
            .flatten()
            .expect("a successful plan should have checked every folder");
        take(found.folder)?;
        let mut names = found.files.into_iter();
        for file in &folder.files {
            let page = if walk::is_page(file.as_str()) {
                // A vanished page still has a page slot but no name check.
                let Some(page) = pages.next().expect("every page should have a slot") else {
                    continue;
                };
                Some(page)
            } else {
                None
            };
            take(
                names
                    .next()
                    .expect("every listed file should have a name check"),
            )?;
            if let Some(page) = page {
                take(page)?;
            }
        }
    }
    Ok(issues)
}

/// Warns about a missing driver or page mapping only when indexes opt in.
///
/// An ignored wiki needs no page mapping. Asking whether Git ignores it
/// can itself emit the first fence warning.
fn warn_merge_wiring(
    listing: &mut Listing<'_>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(), LintError> {
    let root = listing.root();
    let git = listing.git();
    // An attributes file that is a FIFO would hold check-attr until a
    // writer came.
    merge_driver::refuse_irregular_attributes(git, root, context)?;
    let args = [
        "--no-optional-locks",
        "check-attr",
        "merge",
        "--",
        INDEX,
        PAGE_PROBE,
    ];
    let Some(attributes) = git.read(root, &args, context)? else {
        return Ok(());
    };
    // git answers one `<path>: merge: <value>` line for each path.
    let attributes = String::from_utf8_lossy(&attributes);
    let lines: Vec<&str> = text::splitlines(&attributes).collect();
    let mapped = |path: &str| lines.contains(&format!("{path}: merge: wiki").as_str());
    if !mapped(INDEX) {
        return Ok(());
    }
    let driver = git.read(root, &["config", "--get", "merge.wiki.driver"], context)?;
    if driver.is_none_or(|driver| driver.is_empty()) {
        notices.push(Notice::MergeDriverUnconfigured);
    }
    if !mapped(PAGE_PROBE) && !listing.ignores_wiki(context, notices)? {
        notices.push(Notice::PageMergeUnmapped);
    }
    Ok(())
}
