//! The checks `lint` makes of the wikilinks of a file's prose, as v1's
//! `_lint_stale_links` makes them: a link that names nothing, a folder, a
//! target inside the wiki through an absolute path or a `.` or `..` part, or
//! a target outside every link folder.
//!
//! Every target is read from the wiki's root by its text, and its verdict
//! is the file system's answer to v1's questions (`exists`, `is_file`,
//! `is_dir`), asked as the link is checked, so it follows the volume's rules
//! of case and normal form, as v1's does. A target is reported once a file,
//! with the display text of its first link, and code, comments and the
//! `no-lint` regions of the prose are passed over.
//!
//! The files of a run are checked on several threads, each by itself: a
//! check reads no other file's text, and asks the file system, the wiki's
//! fence and the guest wikis of `links.external`, which the run shares. A
//! check returns what it noticed as a [`Noticed`], which the run's pass
//! places in its order of files (`lint::pass`), so a fence's notice lands
//! where v1 emits it; [`CheckedLinks::place`] places the check of one file.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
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
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::PatternSource;
use crate::walk::WalkError;

/// A wikilink of prose, an embed among them: `[[`, its target up to a `]`
/// or a `|`, and the display text after a `|` up to a `]`. The link needs no
/// closing `]]`, so an unclosed one runs on across lines.
pub static WIKILINK: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\[\[([^\]|]+)(?:\|([^\]]*))?", Flags::default())
        .expect("the gateway should compile the pattern of a wikilink")
});

/// The index of a folder as a link names it, by its stem.
const INDEX_STEM: &str = "_index";

/// The suffix of a page.
const PAGE_SUFFIX: &str = ".md";

/// The words of the issue of a link whose `.` or `..` part lands inside the
/// wiki, v1's `_RELATIVE_LINK_TEXT`.
const RELATIVE_LINK_TEXT: &str = "points inside the wiki through './' or '../'";

/// What the checks of the links of a run share: the wiki with its link
/// folders and the guests there, its exclude patterns, its fence and the
/// policy of `lint.strict`.
#[derive(Debug)]
pub struct LinkCheck<'a> {
    /// The wiki's link folders and the guests there.
    links: &'a Links<'a>,
    /// The wiki's exclude patterns.
    patterns: PatternSource<'a>,
    /// The wiki's fence.
    fence: &'a SharedFence,
    /// Whether a stale link is an issue, as `lint.strict` sets it, or a
    /// notice.
    strict: bool,
}

/// What the check of one file's links found: its issues, or the failure of
/// the question that ended it, and what it noticed, for the pass to place.
#[derive(Debug)]
#[must_use]
pub struct CheckedLinks {
    /// The issues, in v1's order, or the failure that ended the check.
    pub result: Result<Vec<Issue>, LinkWikiError>,
    /// What the check noticed before it ended.
    pub noticed: Noticed,
}

/// One link of prose, as v1 reads it from the text of the link.
#[derive(Debug)]
struct Wikilink<'t> {
    /// The target as written, less the backslash a table's escaped pipe
    /// leaves at its end; a file reports each once.
    target: &'t str,
    /// The display text as a fix rewrites it: `|` and the text, behind the
    /// table's backslash where the target held one, or empty.
    alias: String,
    /// The target less its anchor and the spaces and tabs at either end.
    page_target: &'t str,
    /// The anchor, `#` and the heading or block, or empty.
    anchor: &'t str,
}

impl<'a> LinkCheck<'a> {
    /// Returns the check of the links of the wiki `links` reads, with its
    /// exclude patterns `patterns`, its fence `fence` and `strict` as
    /// `lint.strict` sets it.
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

    /// Checks the wikilinks of `content`, the prose of the file `path`, as
    /// v1's `_lint_stale_links` does: the body of a page, or the text below
    /// an index's delimiter.
    ///
    /// The issues are the hard ones and, under `lint.strict`, the stale
    /// links; otherwise each stale link is a `link_stale` notice. Each is in
    /// the order of its link, and a check that fails keeps what it noticed.
    pub fn lint_stale_links(
        &self,
        path: &RelativePath,
        content: &str,
        context: Context<'_>,
    ) -> CheckedLinks {
        let mut noticed = Noticed::default();
        let result = self.check(path, content, context, &mut noticed);
        CheckedLinks { result, noticed }
    }

    /// Returns the issues of the links of `content`, the prose of the file
    /// `path`, and keeps what the check notices on `noticed`.
    ///
    /// # Errors
    ///
    /// Returns the failure of a question whose answer a link's verdict
    /// needs: a guest wiki whose settings fail, or a fence git cannot run
    /// for.
    fn check(
        &self,
        path: &RelativePath,
        content: &str,
        context: Context<'_>,
        noticed: &mut Noticed,
    ) -> Result<Vec<Issue>, LinkWikiError> {
        let root = self.links.root();
        let page = root.join(path.as_str());
        let folder = page.parent().unwrap_or(root);
        let relpath = path.as_str();
        let mut issues = Vec::new();
        // NOTE: A target carries no line, so a repeat of it is reported
        // once, with the display text of the first.
        let mut reported = HashSet::new();
        let (stripped, suppressed) = link_prose(content);
        let prose = unsuppressed(&stripped, &suppressed);
        for found in prose.flat_map(|span| WIKILINK.finditer(span)) {
            let written = found.get(1).expect("a wikilink should have a target");
            let link = Wikilink::read(written, found.get(2));
            let Wikilink {
                target,
                page_target,
                ..
            } = &link;
            // A same-page anchor is never stale.
            if page_target.is_empty() {
                continue;
            }
            // A `[` is junk no name holds: never live, never joined.
            if page_target.contains('[') {
                if reported.insert(*target) {
                    self.report_stale(&mut issues, noticed, relpath, &link, None);
                }
                continue;
            }
            let absolute = page_target.starts_with('/');
            let prefixed = !absolute
                && page_target
                    .split('/')
                    .any(|part| (part == ".") || (part == ".."));
            let joined = link::joined(root, page_target);
            let page_form = link::joined(root, &format!("{page_target}{PAGE_SUFFIX}"));
            if name::inside_root(root, &joined) {
                // An absolute path spells one machine's layout.
                if absolute {
                    if !reported.insert(*target) {
                        continue;
                    }
                    let canonical = self.host(noticed, |listing, notices| {
                        link::root_relative_form(listing, &joined, context, notices)
                    })?;
                    issues.push(inside_link(
                        Inside::Absolute,
                        relpath,
                        &link,
                        canonical.as_deref(),
                    ));
                    continue;
                }
                // A prefixed target lands inside the wiki: the fix is the
                // form from the root, or else the target read from the
                // page's folder, as an Obsidian habit spells it.
                if prefixed {
                    if !reported.insert(*target) {
                        continue;
                    }
                    let mut canonical = self.host(noticed, |listing, notices| {
                        link::root_relative_form(listing, &joined, context, notices)
                    })?;
                    if canonical.is_none() {
                        canonical = self.host(noticed, |listing, notices| {
                            link::canonical_link_target(
                                listing,
                                path,
                                page_target,
                                context,
                                notices,
                            )
                        })?;
                    }
                    issues.push(inside_link(
                        Inside::Relative,
                        relpath,
                        &link,
                        canonical.as_deref(),
                    ));
                    continue;
                }
                // NOTE: v1 asks about the target joined by `pathlib`, which
                // for a target with no `.` or `..` part is the normal form,
                // so the page form and the joined target answer for it.
                if is_file(&page_form) {
                    continue;
                }
                // A link to a folder the walk indexes names the folder, not
                // the index a follow would need.
                let index = joined.join(INDEX);
                if is_file(&index)
                    && self.host(noticed, |listing, notices| {
                        listing.is_indexed_dir(spelled(root, &joined).as_bytes(), context, notices)
                    })?
                {
                    if !reported.insert(*target) {
                        continue;
                    }
                    let index_target = format!("{}/{INDEX_STEM}", spelled(root, &joined));
                    issues.push(directory_link(relpath, &link, &index_target));
                    continue;
                }
                if exists(&joined) {
                    continue;
                }
            } else if !absolute {
                match self.links.external_folder(&joined) {
                    // A target under no link folder is an issue whatever is
                    // on disk; the probes word its fixes.
                    None => {
                        if !reported.insert(*target) {
                            continue;
                        }
                        let entry = link::outside_entry(root, &joined);
                        let mirror = link::joined(folder, page_target);
                        let canonical = if mirror.as_os_str() == root.as_os_str() {
                            None
                        } else if name::inside_root(root, &mirror) {
                            self.host(noticed, |listing, notices| {
                                link::root_relative_form(listing, &mirror, context, notices)
                            })?
                        } else {
                            self.links.external_spelling(&mirror, context, noticed)?
                        };
                        issues.push(outside_link(relpath, &link, entry, canonical));
                        continue;
                    }
                    Some(external) if is_dir(&external.joined) => {
                        // The page named by a stem must itself be under a listed folder.
                        if self.links.external_page(&page_form) {
                            continue;
                        }
                        // A folder the wiki enclosing it indexes is the
                        // directory link there too.
                        if let Some(index_target) = self
                            .links
                            .external_index_target(&joined, context, noticed)?
                        {
                            if !reported.insert(*target) {
                                continue;
                            }
                            issues.push(directory_link(relpath, &link, &index_target));
                            continue;
                        }
                        if exists(&joined) {
                            continue;
                        }
                        // A miss that names something in the wiki from the
                        // page's folder is the target the author meant.
                        let canonical = self.host(noticed, |listing, notices| {
                            link::canonical_link_target(
                                listing,
                                path,
                                page_target,
                                context,
                                notices,
                            )
                        })?;
                        if let Some(canonical) = canonical {
                            if !reported.insert(*target) {
                                continue;
                            }
                            issues.push(inside_link(
                                Inside::Relative,
                                relpath,
                                &link,
                                Some(&canonical),
                            ));
                            continue;
                        }
                    }
                    // The run-level note names a folder absent from this
                    // machine once.
                    Some(_) => continue,
                }
            }
            if !reported.insert(*target) {
                continue;
            }
            // Name the fix where a reading resolves: the page's folder is the
            // second reading of a prefixed target.
            let canonical = if absolute {
                self.links.external_spelling(&joined, context, noticed)?
            } else if prefixed {
                match self.links.external_spelling(&joined, context, noticed)? {
                    Some(canonical) => Some(canonical),
                    None => {
                        let mirror = link::joined(folder, page_target);
                        self.links.external_spelling(&mirror, context, noticed)?
                    }
                }
            } else {
                self.host(noticed, |listing, notices| {
                    link::canonical_link_target(listing, path, page_target, context, notices)
                })?
            };
            let canonical = canonical.filter(|canonical| canonical != page_target);
            self.report_stale(&mut issues, noticed, relpath, &link, canonical.as_deref());
        }
        Ok(issues)
    }

    /// Returns why the walk takes out the target `target` of an index row,
    /// as [`link::skip_cause`] asks the wiki's listing, through the fence the
    /// run shares, and keeps on `noticed` that it asked a fence git could not
    /// draw.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`link::skip_cause`].
    pub(crate) fn skip_cause(
        &self,
        target: &str,
        context: Context<'_>,
        noticed: &mut Noticed,
    ) -> Result<Option<SkipCause>, WalkError> {
        self.host(noticed, |listing, notices| {
            link::skip_cause(listing, target, context, notices)
        })
    }

    /// Returns the answer of `question`, asked of a listing of the wiki that
    /// shares its fence, and keeps on `noticed` that it asked a fence git
    /// could not draw.
    ///
    /// # Errors
    ///
    /// Returns the error of `question`.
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

    /// Reports `link` of the file `path` as stale, with the target `canonical`
    /// to use, where there is one, as v1's `_report_stale_link` does: a
    /// `link_stale` notice, or under `lint.strict` an issue of that kind with
    /// the notice's line and fields.
    fn report_stale(
        &self,
        issues: &mut Vec<Issue>,
        noticed: &mut Noticed,
        path: &str,
        link: &Wikilink<'_>,
        canonical: Option<&str>,
    ) {
        let target = format!("{}{}", link.target, link.alias);
        let canonical =
            canonical.map(|canonical| format!("{canonical}{}{}", link.anchor, link.alias));
        let notice = Notice::LinkStale {
            path: path.to_owned(),
            target: target.clone(),
            canonical: canonical.clone(),
        };
        if self.strict {
            let mut issue =
                Issue::new(IssueKind::LinkStale, path, notice.description()).with("target", target);
            if let Some(canonical) = canonical {
                issue = issue.with("canonical", canonical);
            }
            issues.push(issue);
        } else {
            noticed.push(notice);
        }
    }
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

impl<'t> Wikilink<'t> {
    /// Returns the link whose target is written as `written` and whose
    /// display text is `display`, where it has one.
    fn read(written: &'t str, display: Option<&str>) -> Self {
        let (target, page_target, anchor) = wikilink_parts(written);
        // NOTE: The display text rides into a fix, so the fix stays one to
        // paste, and a table's escaped pipe stays escaped, or the paste
        // splits the cell.
        let escape = if written.ends_with('\\') { "\\" } else { "" };
        let alias = display.map_or_else(String::new, |display| format!("{escape}|{display}"));
        Self {
            target,
            alias,
            page_target,
            anchor,
        }
    }
}

impl CheckedLinks {
    /// Returns the check's run, in the run's order of files: its issues or
    /// its failure, and its notices, with `git_fence_unavailable` where it
    /// first asked a fence git could not draw that `placed` does not hold,
    /// which then holds it.
    ///
    /// # Errors
    ///
    /// The run keeps the link check's failure, a [`LinkWikiError`].
    pub fn place(self, placed: &mut HashSet<FenceOwner>) -> Run<Vec<Issue>, LinkWikiError> {
        Run {
            result: self.result,
            notices: self.noticed.place(placed),
        }
    }
}

/// How a link that lands inside the wiki spells its target, which names
/// the kind of its issue.
#[derive(Debug, Clone, Copy)]
enum Inside {
    /// Through an absolute path, an `absolute_link` issue.
    Absolute,
    /// From the page's folder, a `relative_link` issue.
    Relative,
}

/// Returns the issue of `link` of the file `path`, which lands inside the
/// wiki as `inside` says, with the target `canonical` to use from the root,
/// where there is one.
fn inside_link(inside: Inside, path: &str, link: &Wikilink<'_>, canonical: Option<&str>) -> Issue {
    let Wikilink {
        target,
        alias,
        anchor,
        ..
    } = link;
    let (kind, words) = match inside {
        Inside::Absolute => (
            IssueKind::AbsoluteLink,
            "points inside the wiki through an absolute path",
        ),
        Inside::Relative => (IssueKind::RelativeLink, RELATIVE_LINK_TEXT),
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

/// Returns the `directory_link` issue of `link` of the file `path`, whose
/// fix is the index `index_target`, spelled from the root.
fn directory_link(path: &str, link: &Wikilink<'_>, index_target: &str) -> Issue {
    let Wikilink {
        target,
        alias,
        anchor,
        ..
    } = link;
    let line = format!(
        "{path}: Link [[{target}{alias}]] targets a folder, not a page (use \
         [[{index_target}{anchor}{alias}]])"
    );
    Issue::new(IssueKind::DirectoryLink, path, line)
        .with("target", *target)
        .with("canonical", format!("{index_target}{anchor}"))
}

/// Returns the `outside_link` issue of `link` of the file `path`, with the
/// link folder `entry` that would admit it and the target `canonical` to
/// use, where there are ones.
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
        ..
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

/// Returns `path`, a normalized path inside the wiki's root `root`, spelled
/// from the root as text.
///
/// # Panics
///
/// Panics if the spelling is not UTF-8: it is a link's text.
fn spelled<'p>(root: &Path, path: &'p Path) -> &'p str {
    let spelling: &OsStr = name::relpath(root, path);
    spelling
        .to_str()
        .expect("a target spelled past the root should be a link's text")
}

/// Returns whether anything is at `path`, a link to it followed, as
/// `os.path.exists` asks.
fn exists(path: &Path) -> bool {
    fs::metadata(path).is_ok()
}

/// Returns whether `path` is a folder, a link to one followed, as
/// `os.path.isdir` asks.
fn is_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Returns whether `path` is a regular file, a link to one followed, as
/// `os.path.isfile` asks.
fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}
