//! Page edits and checks in walk order. Each worker plans one page from
//! its own text, then saves the fields the folder's index needs.

use std::borrow::Cow;
use std::fs;
use std::path::Path;

use rayon::iter::IndexedParallelIterator as _;
use rayon::iter::IntoParallelIterator as _;
use wiki_format::Frontmatter;
use wiki_format::ReadFieldError;
use wiki_format::RepairError;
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
use crate::plan::Retain;
use crate::plan::Staged;
use crate::plan::block;
use crate::plan::block::Repair;
use crate::read;
use crate::relative::RelativePath;
use crate::walk::Tree;

/// The proposed edit to one page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagePlan {
    /// The page before the writer refreshes `updated`.
    pub text: String,
    /// The adoption notice or the reason the page was left untouched.
    pub notices: Vec<Notice>,
    /// The fields its parent index will read.
    pub fields: ChildFields,
    /// The original frontmatter, if the page had a closed block.
    pub block: Option<Frontmatter>,
}

impl PagePlan {
    /// Pages use this reason to suppress writes, so an unsafe name counts
    /// too. Indexes decide whether to render separately and pass only
    /// frontmatter refusals to lint.
    fn refusal(&self) -> Option<&str> {
        self.notices.iter().find_map(|notice| match notice {
            Notice::FrontmatterMalformed { reason, .. } | Notice::NameSkip { reason, .. } => {
                Some(reason.as_str())
            }
            _ => None,
        })
    }
}

/// A failure to plan a page.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanPageError {
    /// A frontmatter field has no key line.
    #[error("list index out of range")]
    NoKeyLine {
        /// The key of the field.
        key: String,
    },
}

impl PlanPageError {
    pub(super) fn from_field(error: ReadFieldError) -> Self {
        let ReadFieldError::NoKeyLine(key) = error;
        Self::NoKeyLine { key }
    }
}

impl From<RepairError> for PlanPageError {
    fn from(error: RepairError) -> Self {
        let RepairError::NoKeyLine(key) = error;
        Self::NoKeyLine { key }
    }
}

/// A page's record and the fields its parent index will read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageStage {
    /// The page's record, including any texts needed after planning.
    pub staged: Staged,
    /// The fields for the page's row.
    pub fields: ChildFields,
}

/// Plans the frontmatter and first heading of a page.
///
/// `name` comes from the page's path. The planner repairs an existing block
/// in schema order, fills missing descriptions and timestamps, and removes
/// unset titles and categories. A bare page gains a block with a title from
/// its first heading, or a new heading from `name` if it had none. When
/// `titles_required` is set, a missing title gets a placeholder. The first
/// heading follows the resulting title, falling back to `name`.
///
/// An unsafe name, unclosed block or unsafe repair leaves the entire page
/// untouched with a warning naming `path`. The writer refreshes `updated`
/// only if it rewrites the text.
///
/// # Errors
///
/// Returns [`PlanPageError::NoKeyLine`] if a frontmatter reader or writer
/// encounters a field whose first line has no colon.
pub fn plan_page(
    path: &RelativePath,
    name: &str,
    text: &str,
    now: &str,
    titles_required: bool,
) -> Result<PagePlan, PlanPageError> {
    let (block, content) = wiki_format::parse_page(text);
    // A second heading line would become authored content on the next run.
    if name.contains(['\r', '\n']) {
        let notice = Notice::NameSkip {
            path: path.as_str().to_owned(),
            reason: "would split the heading across lines".to_owned(),
        };
        return Ok(skipped(text, block, now, notice));
    }

    let (plan, content, notices) = match &block {
        Some(read) => match block::repair(read, name, now, titles_required)? {
            Repair::Ready(plan) => (plan, Cow::Borrowed(content), Vec::new()),
            Repair::Refused(reason) => {
                let notice = block::malformed(path, reason);
                return Ok(skipped(text, block, now, notice));
            }
        },
        // An unclosed block parses as bare text. Adopting it would move
        // the author's frontmatter into the body.
        None if has_opening_fence(text) => {
            let notice = block::malformed(path, notice::UNCLOSED);
            return Ok(skipped(text, block, now, notice));
        }
        None => {
            let (body, title) = adopt(text, name);
            let plan = block::fresh(name, title.as_deref(), now, titles_required);
            let notice = Notice::PageAdopt {
                path: path.as_str().to_owned(),
                title,
            };
            (plan, Cow::Owned(body), vec![notice])
        }
    };
    let written = plan.written?;
    let title = written.title().map_err(PlanPageError::from_field)?;
    let heading = if title.is_empty() { name } else { &title };
    let content = wiki_format::replace_heading(&content, heading);
    let text = wiki_format::render_page(&plan.frontmatter, &content);
    let fields = block::child_fields(&text, Some(&plan.frontmatter), Some(&written), now);
    Ok(PagePlan {
        text,
        notices,
        fields,
        block,
    })
}

fn skipped(text: &str, block: Option<Frontmatter>, now: &str, notice: Notice) -> PagePlan {
    let fields = block::child_fields(text, block.as_ref(), block.as_ref(), now);
    PagePlan {
        text: text.to_owned(),
        notices: vec![notice],
        fields,
        block,
    }
}

/// Distinguishes an unclosed block from a bare page when parsing found none.
pub(crate) fn has_opening_fence(text: &str) -> bool {
    let first = text.split('\n').next().unwrap_or_default();
    wiki_format::is_opening_fence(first)
}

/// Prepares a bare page's body and a title from any nonblank, authored heading.
fn adopt(text: &str, name: &str) -> (String, Option<String>) {
    // Leading byte order marks would hide the heading and end up in the body.
    let content = format!("\n{}", text::lstrip_chars(text, "\u{feff}"));
    let Some(heading) = wiki_format::find_heading(&content) else {
        return (format!("\n# {name}\n{content}"), None);
    };
    let title = text::strip(heading.title);
    let title = (!title.is_empty()).then(|| title.to_owned());
    (content, title)
}

/// Plans the Markdown pages of a checked walk in parallel.
///
/// Call [`crate::plan::judge`] first to discard folders replaced by links.
/// Each result occupies its page's position in walk order. A page that
/// disappeared or is no longer a regular file at the initial check gets
/// `None`. Each worker reads the page once for planning, line endings and
/// conflict markers. It retains text for updates according to [`Kept::admit`].
///
/// # Errors
///
/// Returns the first failure in walk order. [`PlanError::Read`] covers
/// unreadable files and invalid UTF-8, [`PlanError::Page`] covers failures
/// of [`plan_page`], and [`PlanError::Interrupted`] indicates cancellation.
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

/// Runs lint's check while the worker can still borrow both versions.
pub(crate) fn stage_checked_pages<T: Send>(
    root: &Path,
    tree: &Tree,
    now: &str,
    titles_required: bool,
    retain: Retain<'_>,
    check: &(impl Fn(&CheckedFile<'_>) -> T + Sync),
    context: Context<'_>,
) -> Result<Vec<Option<(PageStage, T)>>, PlanError> {
    let pages = tree.markdown_pages().into_par_iter().enumerate();
    parallel::map(pages, context, |(number, path)| {
        let file = root.join(path.as_str());
        if !fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file()) {
            return Ok(None);
        }
        let source = read::read_source(root, path)?;
        let Some(text) = source.text.as_deref() else {
            return Ok(None);
        };
        let conflicted = conflict::is_conflicted(text);
        let name = name::entry_name(root, path);
        let plan = plan_page(path, &name, text, now, titles_required)?;
        let refusal = plan.refusal();
        let checked = check(&CheckedFile {
            kind: FileKind::Page,
            path,
            text,
            crlf: source.crlf,
            block: plan.block.as_ref(),
            planned: &plan.text,
            refusal,
        });
        let kept = match retain {
            Retain::ForUpdate(listed) if refusal.is_none() => {
                Kept::admit(source, plan.text, listed.holds(path))
            }
            Retain::ForUpdate(_) | Retain::Nothing => None,
        };
        let staged = Staged {
            position: Position::Page(number),
            path: path.clone(),
            conflicted,
            kept,
            notices: plan.notices,
        };
        let stage = PageStage {
            staged,
            fields: plan.fields,
        };
        Ok(Some((stage, checked)))
    })
}
