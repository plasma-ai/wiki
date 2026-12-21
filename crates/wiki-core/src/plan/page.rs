//! The plan of a page, v1's `_plan_page`, and stage A for pages: every page
//! of the walk read once and planned on the ambient pool.
//!
//! A page's plan reads no other file: its text, its name, the stamp of the
//! run and whether the wiki requires titles are all it turns on. So each
//! page is planned whole by the worker that reads it, which also scans its
//! text for merge conflict markers, and only what a later step reads
//! outlives the worker: its [`Staged`] record, with the texts
//! [`Kept::admit`] keeps, and the [`ChildFields`] its folder's index reads.

use std::fs;
use std::path::Path;

use rayon::iter::IndexedParallelIterator as _;
use rayon::iter::IntoParallelIterator as _;
use wiki_format::Frontmatter;
use wiki_format::ReadFieldError;
use wiki_format::RepairError;
use wiki_format::RepairOptions;
use wiki_pytext::path::PurePath;
use wiki_pytext::text;

use crate::conflict;
use crate::context::Context;
use crate::lint::CheckedFile;
use crate::lint::FileKind;
use crate::name;
use crate::notice;
use crate::notice::Notice;
use crate::parallel;
use crate::plan::ChildFields;
use crate::plan::Kept;
use crate::plan::Listed;
use crate::plan::PlanError;
use crate::plan::Position;
use crate::plan::ReadChildError;
use crate::plan::Retain;
use crate::plan::Source;
use crate::plan::Staged;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::walk::Tree;

/// The reason a planner keeps a block that is valid YAML but no mapping of
/// keys to values as it is written, v1's `_NONMAPPING`.
pub(crate) const NONMAPPING: &str = "not a key: value mapping";

/// The reason a planner keeps a mapping whose keys no writer can reach as it
/// is written, v1's `_UNADDRESSABLE`.
pub(crate) const UNADDRESSABLE: &str = "keys are not column-0 key: value lines";

/// The reason a planner keeps a block whose repair would break it as it is
/// written, v1's `_UNREPAIRABLE`.
pub(crate) const UNREPAIRABLE: &str = "its repair would break the YAML";

/// The reason a stamp cannot safely supply a heading or index row.
pub(crate) const STAMP_ALIAS: &str = "a display field aliases updated";

/// The suffix of a page, the one file a plan reads of those the walk keeps.
const PAGE_SUFFIX: &str = ".md";

/// The text a page's planned frontmatter seeds a new description with.
const PLACEHOLDER_DESC: &str = "...";

/// What the plan of one page found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagePlan {
    /// The text a write gives the page, its `updated` stamp the one it was
    /// read with.
    pub text: String,
    /// The notices of the plan, in the order v1 emits them: the page's
    /// adoption, or why its block is kept as it is written.
    pub notices: Vec<Notice>,
    /// What the index of the page's folder reads of its planned block.
    pub fields: ChildFields,
    /// The block of the text read, or `None` for a page with no closed
    /// block.
    pub block: Option<Frontmatter>,
}

/// The failure of [`plan_page`], where v1's `_plan_page` raises.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanPageError {
    /// A frontmatter field has no key line.
    #[error("list index out of range")]
    NoKeyLine {
        /// The key of the field.
        key: String,
    },
}

impl From<RepairError> for PlanPageError {
    fn from(error: RepairError) -> Self {
        let RepairError::NoKeyLine(key) = error;
        Self::NoKeyLine { key }
    }
}

/// What stage A hands on of one page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageStage {
    /// The page's record, with the texts a later step reads.
    pub staged: Staged,
    /// What the index of the page's folder reads of its planned block.
    pub fields: ChildFields,
}

/// Plans the page `path`, whose name is `name`, from `text`, the text read
/// of it, under the stamp `now`, as v1's `_plan_page` does.
///
/// A page whose name would split its heading over several lines is kept
/// as it is written, with a name warning. A page whose block never closes
/// is kept too, as is one whose block is no mapping, a mapping whose keys
/// no writer can reach, or a block its repair would break. Each draws a
/// `frontmatter_malformed` notice that gives v1's reason. A page with a
/// block has its block repaired: the name is written from the path, a
/// missing or blank `desc`, `created` and `updated` are filled with the
/// placeholder and `now`, an unset `title` and `category` go, and the fields
/// take the schema's order. A page with no block is adopted: it gains a
/// fresh block, without the byte order marks that open it, which seeds
/// `title` from its first heading, or a heading of its name where it has
/// none, and a `page_adopt` notice. Where `titles_required` asks, a missing
/// `title` is seeded as the placeholder. The first heading then reads the
/// title, as the block a write leaves reads it, or else the name. The text
/// keeps the stamp it was read with: the writer stamps a page it rewrites.
///
/// `name` is the page's name as v1's `_path_to_name` gives it, and `path`
/// names the page in a notice. Every field the plan reads or writes has a
/// key of the schema, so no pattern is built for a key the page holds.
///
/// # Errors
///
/// Returns [`PlanPageError::NoKeyLine`] where a writer or a reader of the
/// block meets a field whose first line holds no colon, as v1 raises
/// `IndexError` and ends the command.
pub fn plan_page(
    path: &RelativePath,
    name: &str,
    text: &str,
    now: &str,
    titles_required: bool,
) -> Result<PagePlan, PlanPageError> {
    let (read, content) = wiki_format::parse_page(text);
    // Only the first line of a heading can be replaced. A second line
    // would become part of the authored body on the next read.
    if name.contains(['\r', '\n']) {
        return Ok(PagePlan {
            text: text.to_owned(),
            notices: vec![Notice::NameSkip {
                path: path.as_str().to_owned(),
                reason: "would split the heading across lines".to_owned(),
            }],
            fields: child_fields(text, read.as_ref(), read.as_ref(), now),
            block: read,
        });
    }
    // A block that never closes parses as none: the page is kept, and the
    // fields the author wrote are not demoted to its body.
    let first_line = text.split('\n').next().unwrap_or_default();
    let first_line = text::lstrip_chars(first_line, "\u{feff}");
    let Some(read) = read else {
        if text::strip(first_line) == "---" {
            return kept(path, text, None, now, notice::UNCLOSED);
        }
        return adopted(path, name, text, now, titles_required);
    };
    // A block with no key line a writer can edit is kept as it is written.
    if read.is_nonmapping() {
        return kept(path, text, Some(read), now, NONMAPPING);
    }
    if read.is_unaddressable() {
        return kept(path, text, Some(read), now, UNADDRESSABLE);
    }
    let options = RepairOptions {
        title: true,
        category: true,
        order: true,
    };
    let repaired = read.repair(name, now, options)?;
    let restamped = repaired.restamp_updated(now)?;
    if let Some(reason) = refuse_repair(&read, &repaired, &restamped)? {
        return kept(path, text, Some(read), now, reason);
    }
    let planned = finished(
        name,
        content,
        Some(&read),
        repaired,
        Some(restamped),
        now,
        titles_required,
    )?;
    Ok(PagePlan {
        block: Some(read),
        ..planned
    })
}

/// Refuses a repair that breaks the block or makes the proposed stamp
/// change its own heading or parent row on every run. Aliases in custom
/// fields can still follow the stamp.
pub(super) fn refuse_repair(
    read: &Frontmatter,
    repaired: &Frontmatter,
    restamped: &Frontmatter,
) -> Result<Option<&'static str>, RepairError> {
    if wiki_format::repair_breaks_frontmatter(read, restamped)? {
        return Ok(Some(UNREPAIRABLE));
    }
    if read.block().aliased
        && ["title", "desc", "category"]
            .iter()
            .any(|key| repaired.block().field(key) != restamped.block().field(key))
    {
        return Ok(Some(STAMP_ALIAS));
    }
    Ok(None)
}

/// Runs stage A for pages: reads and plans every page of `tree`, the walk of
/// the wiki at `root`, a resolved path, on the ambient pool, and returns
/// what each hands on in the walk's order.
///
/// `tree` is the walk after its folders are judged again, as v1 judges
/// them before its page pass: the stage judges a page, not the folders
/// above it, so a folder a link has taken the place of since the walk
/// would lead its reads outside the root.
///
/// A page is a file of the walk whose suffix is `.md`. The n-th of them
/// stands at `Position::Page(n)`, and its answer is the n-th: `None` for a
/// page that is gone since the walk, or that a link or something other than
/// a plain file now stands for, as v1 judges a page again before it reads
/// it. Each page is read once: its text and whether its bytes hold a
/// carriage return come from the one read, its plan and the scan for merge
/// conflict markers are made from that text, and the texts a later step
/// reads are kept ([`Kept::admit`], with whether `listed` holds the page).
/// Each page's notices are kept with its record, for the pass after the
/// stages to emit in v1's order.
///
/// # Errors
///
/// Returns the error of the first page in the walk's order whose read or
/// plan failed: [`PlanError::Read`] for bytes that are not UTF-8 or a file
/// that cannot be read, [`PlanError::Page`] where v1's plan raises, and
/// [`PlanError::Interrupted`] where `context` asks the run to stop.
pub fn stage_pages(
    root: &Path,
    tree: &Tree,
    now: &str,
    titles_required: bool,
    listed: &Listed,
    context: Context<'_>,
) -> Result<Vec<Option<PageStage>>, PlanError> {
    let staged = stage_checked_pages(
        root,
        tree,
        now,
        titles_required,
        Retain::ForUpdate(listed),
        &|_| (),
        context,
    )?;
    Ok(staged
        .into_iter()
        .map(|stage| stage.map(|(stage, ())| stage))
        .collect())
}

/// Runs stage A for pages as [`stage_pages`] does, and runs `check` on each
/// page its worker plans, while the page's texts are in hand: what `lint`
/// checks of a page's own text.
///
/// The check sees the page as the plan read it ([`CheckedFile`]): its text,
/// whether its bytes hold a carriage return, the block the planner read,
/// the planned text and the reason the planner keeps the block as it is
/// written, where it does. Its answer is handed on with the page's record.
///
/// # Errors
///
/// Returns the errors of [`stage_pages`].
pub(crate) fn stage_checked_pages<T: Send>(
    root: &Path,
    tree: &Tree,
    now: &str,
    titles_required: bool,
    retain: Retain<'_>,
    check: &(impl Fn(&CheckedFile<'_>) -> T + Sync),
    context: Context<'_>,
) -> Result<Vec<Option<(PageStage, T)>>, PlanError> {
    let pages = pages(tree).into_par_iter().enumerate();
    parallel::map(pages, context, |(number, path)| {
        stage_page(
            root,
            path,
            Position::Page(number),
            now,
            titles_required,
            retain,
            check,
        )
    })
}

/// Returns the pages of `tree`, the files whose suffix is `.md`, folder by
/// folder in the walk's order: the n-th stands at `Position::Page(n)`.
pub(super) fn pages(tree: &Tree) -> Vec<&RelativePath> {
    tree.folders
        .iter()
        .flat_map(|folder| &folder.files)
        .filter(|file| PurePath::suffix_of(file.as_str()) == PAGE_SUFFIX)
        .collect()
}

/// Reads and plans the page `path` below `root`, which stands at
/// `position`, and runs `check` on it, or returns `None` for a page that is
/// gone since the walk.
fn stage_page<T>(
    root: &Path,
    path: &RelativePath,
    position: Position,
    now: &str,
    titles_required: bool,
    retain: Retain<'_>,
    check: &impl Fn(&CheckedFile<'_>) -> T,
) -> Result<Option<(PageStage, T)>, PlanError> {
    let Some((text, crlf)) = read_page(root, path)? else {
        return Ok(None);
    };
    let conflicted = conflict::is_conflicted(&text);
    let name = name::entry_name(root, path);
    let PagePlan {
        text: planned,
        notices,
        fields,
        block,
    } = plan_page(path, &name, &text, now, titles_required)?;
    let refusal = notices.iter().find_map(|notice| match notice {
        Notice::FrontmatterMalformed { reason, .. } | Notice::NameSkip { reason, .. } => {
            Some(reason.as_str())
        }
        _ => None,
    });
    let checked = check(&CheckedFile {
        kind: FileKind::Page,
        path,
        text: &text,
        crlf,
        block: block.as_ref(),
        planned: &planned,
        refusal,
    });
    let source = Source {
        text: Some(text),
        crlf,
    };
    let kept = if let Retain::ForUpdate(listed) = retain
        && refusal.is_none()
    {
        Kept::admit(source, planned, listed.holds(path))
    } else {
        None
    };
    let stage = PageStage {
        staged: Staged {
            position,
            path: path.clone(),
            conflicted,
            kept,
            notices,
        },
        fields,
    };
    Ok(Some((stage, checked)))
}

/// Reads the page `path` below `root` once, as v1's page pass reads it:
/// its text, and whether its bytes hold a carriage return. Returns `None`
/// for a page that is gone.
///
/// The page is judged again first, as v1 judges it: a link, or anything
/// other than a plain file, is passed by, and so is a file that is gone
/// when it is read.
///
/// # Errors
///
/// Returns [`ReadError::Decode`] for bytes that are not UTF-8,
/// [`ReadError::NotFile`] for a file that is no longer regular when it is
/// opened, and [`ReadError::Os`] for a file there that cannot be read.
fn read_page(root: &Path, path: &RelativePath) -> Result<Option<(String, bool)>, ReadError> {
    let file = root.join(path.as_str());
    if !fs::symlink_metadata(&file).is_ok_and(|meta| meta.file_type().is_file()) {
        return Ok(None);
    }
    let Source { text, crlf } = read::read_source(root, path)?;
    Ok(text.map(|text| (text, crlf)))
}

/// Returns the plan of a page kept as it is written, with the notice that
/// gives `reason`.
fn kept(
    path: &RelativePath,
    text: &str,
    block: Option<Frontmatter>,
    now: &str,
    reason: &str,
) -> Result<PagePlan, PlanPageError> {
    // The writer skips this page, so aliases of `updated` keep the stored stamp.
    let fields = child_fields(text, block.as_ref(), block.as_ref(), now);
    Ok(PagePlan {
        text: text.to_owned(),
        notices: vec![Notice::FrontmatterMalformed {
            path: path.as_str().to_owned(),
            reason: reason.to_owned(),
        }],
        fields,
        block,
    })
}

/// Returns the plan of a page with no block, which gains a fresh one.
fn adopted(
    path: &RelativePath,
    name: &str,
    text: &str,
    now: &str,
    titles_required: bool,
) -> Result<PagePlan, PlanPageError> {
    let mut frontmatter = wiki_format::build_frontmatter(name, now, now, PLACEHOLDER_DESC);
    // A byte order mark would hide the first heading from the seed below,
    // and would land inside the page under the fresh block.
    let mut content = format!("\n{}", text::lstrip_chars(text, "\u{feff}"));
    let heading = wiki_format::find_heading(&content);
    let mut title = None;
    match heading {
        Some(heading) if !text::strip(heading.title).is_empty() => {
            let authored = text::strip(heading.title).to_owned();
            frontmatter = frontmatter.seed_title(&authored);
            title = Some(authored);
        }
        Some(_) => {}
        // The heading the page gains is not authored, so it seeds no title.
        None => content = format!("\n# {name}\n{content}"),
    }
    let planned = finished(
        name,
        &content,
        None,
        frontmatter,
        None,
        now,
        titles_required,
    )?;
    Ok(PagePlan {
        notices: vec![Notice::PageAdopt {
            path: path.as_str().to_owned(),
            title,
        }],
        ..planned
    })
}

/// Returns the plan of a page whose block `frontmatter` is planned and whose
/// content is `content`: the placeholder title seeded where `titles_required`
/// asks, and the first heading written from the title or the name.
///
/// `read` is the block as read, where the page has one, and `restamped` is
/// `frontmatter` with its `updated` stamp written as `now`, where the caller
/// has written it.
///
/// # Errors
///
/// Returns [`PlanPageError::NoKeyLine`] where the restamp or the read of the
/// title meets a field whose first line holds no colon.
fn finished(
    name: &str,
    content: &str,
    read: Option<&Frontmatter>,
    mut frontmatter: Frontmatter,
    mut restamped: Option<Frontmatter>,
    now: &str,
    titles_required: bool,
) -> Result<PagePlan, PlanPageError> {
    // The placeholder lands under the first name, and a write orders the
    // block, so the plan orders it too.
    if titles_required {
        let seeded = reused(read, frontmatter.seed_title_placeholder())
            .order()
            .strip_blank_lines();
        if seeded != frontmatter {
            restamped = None;
            frontmatter = seeded;
        }
    }
    // An authored title wins the heading over the name, read from the block
    // as a write leaves it.
    let restamped = match restamped {
        Some(restamped) => restamped,
        None => frontmatter.restamp_updated(now)?,
    };
    let written = as_written(&frontmatter, restamped);
    let title = written
        .title()
        .map_err(|ReadFieldError::NoKeyLine(key)| PlanPageError::NoKeyLine { key })?;
    let heading = if title.is_empty() { name } else { &title };
    let content = wiki_format::replace_heading(content, heading);
    let text = wiki_format::render_page(&frontmatter, &content);
    let fields = child_fields(&text, Some(&frontmatter), Some(&written), now);
    Ok(PagePlan {
        text,
        notices: Vec::new(),
        fields,
        block: None,
    })
}

/// Returns `seeded`, or `read` where that is the same text: a repair drops
/// an unset title, which the seed of the placeholder writes back, and the
/// block as read is composed already.
pub(super) fn reused(read: Option<&Frontmatter>, seeded: Frontmatter) -> Frontmatter {
    match read {
        Some(read) if *read == seeded => read.clone(),
        _ => seeded,
    }
}

/// Returns the block `frontmatter` as a write leaves it, given `restamped`,
/// the block with its `updated` stamp written: `restamped` where the strict
/// reader accepts it, and else the block as it is written, which a write
/// leaves so too. v1's `_as_written`.
pub(super) fn as_written(frontmatter: &Frontmatter, restamped: Frontmatter) -> Frontmatter {
    if restamped.issues().is_empty() {
        restamped
    } else {
        frontmatter.clone()
    }
}

/// Returns what the index of a file's folder reads of the block of the
/// file's planned text `text`, a page's or an index's, as v1's
/// `_read_child_labels`, its desc propagation and `lint` read it.
///
/// `planned` is the block the plan wrote, and `written` that block as a
/// write leaves it, where the plan read it. Both are passed on, and nothing
/// is composed again, where the block cut from `text` is the planned one,
/// as it is but where a repair wrote a fence inside the block.
pub(super) fn child_fields(
    text: &str,
    planned: Option<&Frontmatter>,
    written: Option<&Frontmatter>,
    now: &str,
) -> ChildFields {
    let (cut, _) = wiki_format::split_page(text);
    // A text with no block reads no category and no desc, as written or as
    // it stands.
    let Some((cut, _)) = cut else {
        return ChildFields {
            category: Ok(String::new()),
            desc: Ok(None),
            planned_desc: Ok(None),
        };
    };
    let (block, written) = match planned {
        Some(planned) if planned.as_str() == cut => (planned.clone(), written.cloned()),
        _ => (Frontmatter::new(cut), None),
    };
    let written = match written {
        Some(written) => Ok(written),
        None => block
            .restamp_updated(now)
            .map(|restamped| as_written(&block, restamped)),
    };
    let written = written.map_err(ReadChildError::from);
    ChildFields {
        category: written.clone().and_then(|written| Ok(written.category()?)),
        desc: written.and_then(|written| Ok(written.desc()?.map(|desc| desc.into_owned()))),
        planned_desc: block.desc().map(|desc| desc.map(|desc| desc.into_owned())),
    }
}
