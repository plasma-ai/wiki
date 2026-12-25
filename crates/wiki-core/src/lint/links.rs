//! Checks wikilinks in authored prose. Resolve targets from the wiki root
//! and consult the filesystem for case and normalization rules. A second
//! reading from the page's folder can suggest a correction.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;

use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::context::Context;
use crate::link;
use crate::link::FenceOwner;
use crate::link::LinkWikiError;
use crate::link::Links;
use crate::link::Noticed;
use crate::link::SharedFence;
use crate::link::SkipCause;
use crate::lint::Issue;
use crate::lint::IssueKind;
use crate::name;
use crate::notice::Notice;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::SETTINGS;
use crate::walk;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::PAGE_SUFFIX;
use crate::walk::PatternSource;
use crate::walk::WalkError;

/// A wikilink or embed, with an optional alias after `|`.
///
/// The closing `]]` is optional. An unfinished link can span lines.
pub static WIKILINK: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\[\[([^\]|]+)(?:\|([^\]]*))?", Flags::default())
        .expect("the gateway should compile the pattern of a wikilink")
});

/// Shared host and guest lookups and the policy for stale links.
#[derive(Debug)]
pub struct LinkCheck<'a> {
    links: &'a Links<'a>,
    patterns: PatternSource<'a>,
    fence: &'a SharedFence,
    strict: bool,
}

impl<'a> LinkCheck<'a> {
    /// Creates a checker with the host's exclude patterns and Git fence.
    ///
    /// With `strict` enabled, a stale link is an issue instead of a notice.
    pub fn new(
        links: &'a Links<'a>,
        patterns: PatternSource<'a>,
        fence: &'a SharedFence,
        strict: bool,
    ) -> Self {
        Self {
            links,
            patterns,
            fence,
            strict,
        }
    }

    /// Checks the page body or the authored prose of an index.
    ///
    /// Skips code, comments and `no-lint` regions. Reports each target once,
    /// with the first reported alias, and keeps earlier notices on failure.
    pub fn lint_stale_links(
        &self,
        path: &RelativePath,
        content: &str,
        context: Context<'_>,
    ) -> CheckedLinks {
        let root = self.links.root();
        let page = root.join(path.as_str());
        let mut file = FileLinks {
            wiki: self,
            path,
            folder: page.parent().unwrap_or(root),
            context,
            noticed: Noticed::default(),
        };
        CheckedLinks {
            result: file.check(content),
            noticed: file.noticed,
        }
    }

    pub(super) fn skip_cause(
        &self,
        target: &str,
        context: Context<'_>,
        noticed: &mut Noticed,
    ) -> Result<Option<SkipCause>, WalkError> {
        self.host(noticed, |listing, notices| {
            link::skip_cause(listing, target, context, notices)
        })
    }

    /// Records a failed Git fence probe for placement in file order.
    fn host<T>(
        &self,
        noticed: &mut Noticed,
        question: impl FnOnce(&mut Listing<'_>, &mut Vec<Notice>) -> Result<T, WalkError>,
    ) -> Result<T, WalkError> {
        self.fence.ask(
            self.links.root(),
            self.patterns,
            self.links.git(),
            noticed,
            question,
        )
    }
}

/// Paths and deferred notices shared by all links in one file.
struct FileLinks<'a> {
    wiki: &'a LinkCheck<'a>,
    path: &'a RelativePath,
    folder: &'a Path,
    context: Context<'a>,
    noticed: Noticed,
}

impl FileLinks<'_> {
    fn check(&mut self, content: &str) -> Result<Vec<Issue>, LinkWikiError> {
        let links = self.wiki.links;
        let root = links.root();
        let path = self.path.as_str();
        let mut issues = Vec::new();
        let mut reported = HashSet::new();
        let (stripped, suppressed) = link_prose(content);
        let prose = unsuppressed(&stripped, &suppressed);
        for found in prose.flat_map(|span| WIKILINK.finditer(span)) {
            let written = found.get(1).expect("a wikilink should have a target");
            let (target, page_target, anchor) = wikilink_parts(written);
            // Check each occurrence, including guest settings and fence
            // lookups. Only diagnostics and their suggested fixes are unique.
            let Some(problem) = self.problem(page_target)? else {
                continue;
            };
            if !reported.insert(target) {
                continue;
            }
            // Keep the escaped pipe in a table so pasting the fix preserves the cell.
            let escape = if written.ends_with('\\') { "\\" } else { "" };
            let alias = found
                .get(2)
                .map_or_else(String::new, |display| format!("{escape}|{display}"));
            let link = Wikilink {
                target,
                anchor,
                alias,
            };
            let issue = match problem {
                Problem::Inside(kind, joined) => {
                    let mut canonical = self.root_form(&joined)?;
                    if canonical.is_none() && matches!(kind, Inside::Relative) {
                        canonical = self.page_relative_form(page_target)?;
                    }
                    inside_link(kind, path, &link, canonical.as_deref())
                }
                Problem::PageRelative(canonical) => {
                    inside_link(Inside::Relative, path, &link, Some(&canonical))
                }
                Problem::Directory(index) => directory_link(path, &link, &index),
                Problem::Outside(joined) => {
                    let entry = link::outside_entry(root, &joined);
                    let mirror = link::joined(self.folder, page_target);
                    let canonical = if mirror.as_os_str() == root.as_os_str() {
                        None
                    } else if name::inside_root(root, &mirror) {
                        self.root_form(&mirror)?
                    } else {
                        links.external_spelling(&mirror, self.context, &mut self.noticed)?
                    };
                    outside_link(path, &link, entry, canonical)
                }
                Problem::Stale(joined) => {
                    let canonical = match joined {
                        Some(joined) => self.stale_fix(page_target, &joined)?,
                        None => None,
                    };
                    let canonical = canonical.filter(|canonical| canonical != page_target);
                    self.report_stale(&mut issues, &link, canonical.as_deref());
                    continue;
                }
            };
            issues.push(issue);
        }
        Ok(issues)
    }

    /// Tries a page by stem, then an indexed folder, then the literal path.
    /// External folders apply the same precedence under their own wiki rules.
    fn problem(&mut self, target: &str) -> Result<Option<Problem>, LinkWikiError> {
        if target.is_empty() {
            // An anchor alone stays on this page.
            return Ok(None);
        }
        if target.contains('[') {
            // A malformed link cannot name a file. Never join it to the root.
            return Ok(Some(Problem::Stale(None)));
        }
        let links = self.wiki.links;
        let root = links.root();
        let absolute = target.starts_with('/');
        let joined = link::joined(root, target);
        let page = || link::joined(root, &format!("{target}{PAGE_SUFFIX}"));
        if name::inside_root(root, &joined) {
            if absolute {
                return Ok(Some(Problem::Inside(Inside::Absolute, joined)));
            }
            if has_dot_segment(target) {
                return Ok(Some(Problem::Inside(Inside::Relative, joined)));
            }
            if page().is_file() {
                return Ok(None);
            }
            if joined.join(INDEX).is_file() {
                let folder = spelled(root, &joined);
                if self.wiki.host(&mut self.noticed, |listing, notices| {
                    listing.is_indexed_dir(folder.as_bytes(), self.context, notices)
                })? {
                    let index = format!("{folder}/{}", walk::index_stem());
                    return Ok(Some(Problem::Directory(index)));
                }
            }
            return Ok((!joined.exists()).then_some(Problem::Stale(Some(joined))));
        }
        if absolute {
            return Ok(Some(Problem::Stale(Some(joined))));
        }
        let Some(external) = links.external_folder(&joined) else {
            return Ok(Some(Problem::Outside(joined)));
        };
        // A missing external checkout has one warning for the entire run.
        if !external.joined.is_dir() || links.external_page(&page()) {
            return Ok(None);
        }
        if let Some(index) =
            links.external_index_target(&joined, self.context, &mut self.noticed)?
        {
            return Ok(Some(Problem::Directory(index)));
        }
        if joined.exists() {
            return Ok(None);
        }
        // A live external target takes precedence over a page-relative match.
        if let Some(canonical) = self.page_relative_form(target)? {
            return Ok(Some(Problem::PageRelative(canonical)));
        }
        Ok(Some(Problem::Stale(Some(joined))))
    }

    fn stale_fix(&mut self, target: &str, joined: &Path) -> Result<Option<String>, LinkWikiError> {
        let links = self.wiki.links;
        let absolute = target.starts_with('/');
        if !absolute && !has_dot_segment(target) {
            return Ok(self.page_relative_form(target)?);
        }
        let canonical = links.external_spelling(joined, self.context, &mut self.noticed)?;
        if absolute || canonical.is_some() {
            return Ok(canonical);
        }
        let mirror = link::joined(self.folder, target);
        links.external_spelling(&mirror, self.context, &mut self.noticed)
    }

    fn root_form(&mut self, joined: &Path) -> Result<Option<String>, WalkError> {
        self.wiki.host(&mut self.noticed, |listing, notices| {
            link::root_relative_form(listing, joined, self.context, notices)
        })
    }

    fn page_relative_form(&mut self, target: &str) -> Result<Option<String>, WalkError> {
        self.wiki.host(&mut self.noticed, |listing, notices| {
            link::canonical_link_target(listing, self.path, target, self.context, notices)
        })
    }

    /// Strict mode promotes the notice while preserving its text and fields.
    fn report_stale(
        &mut self,
        issues: &mut Vec<Issue>,
        link: &Wikilink<'_>,
        canonical: Option<&str>,
    ) {
        let path = self.path.as_str();
        let target = format!("{}{}", link.target, link.alias);
        let canonical =
            canonical.map(|canonical| format!("{canonical}{}{}", link.anchor, link.alias));
        let notice = Notice::LinkStale {
            path: path.to_owned(),
            target: target.clone(),
            canonical: canonical.clone(),
        };
        if self.wiki.strict {
            let mut issue =
                Issue::new(IssueKind::LinkStale, path, notice.description()).with("target", target);
            if let Some(canonical) = canonical {
                issue = issue.with("canonical", canonical);
            }
            issues.push(issue);
        } else {
            self.noticed.push(notice);
        }
    }
}

/// Results and deferred notices for one file's links.
#[derive(Debug)]
#[must_use]
pub struct CheckedLinks {
    /// The issues in link order or the error that ended the check.
    pub result: Result<Vec<Issue>, LinkWikiError>,
    /// Notices emitted before the check ended.
    pub noticed: Noticed,
}

impl CheckedLinks {
    /// Collects notices in file order using one `placed` set per run.
    ///
    /// The first use of each unavailable Git fence emits its warning and
    /// adds the owner to `placed`. The run retains any [`LinkWikiError`].
    pub fn place(self, placed: &mut HashSet<FenceOwner>) -> Run<Vec<Issue>, LinkWikiError> {
        Run {
            result: self.result,
            notices: self.noticed.place(placed),
        }
    }
}

/// A target requiring a diagnostic, before computing suggestions.
enum Problem {
    Inside(Inside, PathBuf),
    /// A missing external target that resolves from the page's folder.
    PageRelative(String),
    Directory(String),
    Outside(PathBuf),
    /// Malformed targets have no path to probe for a correction.
    Stale(Option<PathBuf>),
}

#[derive(Clone, Copy)]
enum Inside {
    Absolute,
    Relative,
}

struct Wikilink<'a> {
    target: &'a str,
    anchor: &'a str,
    alias: String,
}

fn has_dot_segment(target: &str) -> bool {
    target.split('/').any(|part| matches!(part, "." | ".."))
}

/// Returns the lines to scan for wikilinks and the lines to pass over.
/// Mask code first since region directives are themselves comments.
pub(crate) fn link_prose(content: &str) -> (Cow<'_, str>, BTreeSet<usize>) {
    let mut prose = wiki_format::mask_code(content);
    let suppressed = wiki_format::no_lint_lines(&prose, content);
    if let Cow::Owned(masked) = wiki_format::mask_comments(&prose) {
        prose = Cow::Owned(masked);
    }
    if let Cow::Owned(masked) = wiki_format::mask_indented_code(&prose) {
        prose = Cow::Owned(masked);
    }
    (prose, suppressed)
}

/// Returns the target without a table's pipe escape, its page and its anchor.
pub(crate) fn wikilink_parts(written: &str) -> (&str, &str, &str) {
    let target = text::rstrip_chars(written, "\\");
    let trimmed = text::strip_chars(target, " \t");
    let (page, anchor) = trimmed.split_at(trimmed.find('#').unwrap_or(trimmed.len()));
    (target, page, anchor)
}

/// Returns the runs of prose between `no-lint` regions. A wikilink can span
/// lines, so an unfinished example must end before the next run is scanned.
fn unsuppressed<'t>(text: &'t str, suppressed: &BTreeSet<usize>) -> impl Iterator<Item = &'t str> {
    let mut runs = Vec::new();
    let mut start = 0;
    if !suppressed.is_empty() {
        let mut at = 0;
        for (number, line) in (1..).zip(text.split_inclusive('\n')) {
            if suppressed.contains(&number) {
                if start < at {
                    runs.push(&text[start..at]);
                }
                start = at + line.len();
            }
            at += line.len();
        }
    }
    runs.into_iter().chain([&text[start..]])
}

fn inside_link(inside: Inside, path: &str, link: &Wikilink<'_>, canonical: Option<&str>) -> Issue {
    let Wikilink {
        target,
        alias,
        anchor,
    } = link;
    let (kind, words) = match inside {
        Inside::Absolute => (
            IssueKind::AbsoluteLink,
            "points inside the wiki through an absolute path",
        ),
        Inside::Relative => (
            IssueKind::RelativeLink,
            "points inside the wiki through './' or '../'",
        ),
    };
    let fix = canonical.map_or_else(String::new, |canonical| {
        format!(" (use [[{canonical}{anchor}{alias}]])")
    });
    let line = format!("{path}: Link [[{target}{alias}]] {words}{fix}");
    let issue = Issue::new(kind, path, line).with("target", *target);
    match canonical {
        Some(canonical) => issue.with("canonical", format!("{canonical}{anchor}")),
        None => issue,
    }
}

fn directory_link(path: &str, link: &Wikilink<'_>, index_target: &str) -> Issue {
    let Wikilink {
        target,
        alias,
        anchor,
    } = link;
    let line = format!(
        "{path}: Link [[{target}{alias}]] targets a folder, not a page (use \
         [[{index_target}{anchor}{alias}]])"
    );
    Issue::new(IssueKind::DirectoryLink, path, line)
        .with("target", *target)
        .with("canonical", format!("{index_target}{anchor}"))
}

fn outside_link(
    path: &str,
    link: &Wikilink<'_>,
    entry: Option<String>,
    canonical: Option<String>,
) -> Issue {
    let Wikilink {
        target,
        alias,
        anchor,
    } = link;
    let mut fixes = Vec::new();
    if let Some(entry) = &entry {
        fixes.push(format!(
            "add {} to links.external in {SETTINGS} to allow it",
            repr::py_repr(entry)
        ));
    }
    if let Some(canonical) = &canonical {
        fixes.push(format!("use [[{canonical}{anchor}{alias}]]"));
    }
    let fix = if fixes.is_empty() {
        String::new()
    } else {
        format!(" ({})", fixes.join(", or "))
    };
    let line =
        format!("{path}: Link [[{target}{alias}]] points outside every links.external folder{fix}");
    let mut issue = Issue::new(IssueKind::OutsideLink, path, line).with("target", *target);
    if let Some(entry) = entry {
        issue = issue.with("folder", entry);
    }
    if let Some(canonical) = canonical {
        issue = issue.with("canonical", format!("{canonical}{anchor}"));
    }
    issue
}

/// The portion after the root comes from the link text, even when
/// the root itself has non-UTF-8 path components.
fn spelled<'p>(root: &Path, path: &'p Path) -> &'p str {
    name::relpath(root, path)
        .to_str()
        .expect("the folder should be spelled by the link text")
}
