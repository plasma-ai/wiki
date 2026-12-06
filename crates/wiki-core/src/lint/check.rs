//! The checks `lint` runs inside the stages of the plan, each while the text
//! it reads is in hand: a page's in the stage that plans the page, and a
//! folder's with its index's in the stage that builds the index's rows, as
//! v1's `Wiki.lint` makes them in its loop over the folders.
//!
//! A check returns its [`Findings`]: the issues and what it noticed, each in
//! v1's order, and the failure that ended it, where one did. The pass that
//! follows the plan takes the findings of every file in v1's order, so a
//! failure ends the run at the first file v1 would fail at, and a fence git
//! cannot draw is noticed where v1 first asks it.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::collections::HashSet;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use wiki_format::Link;
use wiki_pytext::path::PurePath;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::conflict;
use crate::context::Context;
use crate::link::Noticed;
use crate::link::SkipCause;
use crate::lint::CheckFileError;
use crate::lint::CheckedFile;
use crate::lint::Issue;
use crate::lint::IssueKind;
use crate::lint::LinkCheck;
use crate::lint::LintError;
use crate::lint::file;
use crate::marker;
use crate::marker::DELIMITER;
use crate::name;
use crate::notice::Notice;
use crate::plan;
use crate::plan::IndexView;
use crate::read;
use crate::relative::RelativePath;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::settings::TimestampPolicy;
use crate::walk::Folder;

/// The label of the row that links a folder's parent, which no row check
/// judges.
const PARENT: &str = "..";

/// The desc a new file is seeded with, which is no authored desc.
const PLACEHOLDER_DESC: &str = "...";

/// The words of the issue of a formatter's damage, which name the remedy.
const FORMATTER_DAMAGE: &str =
    "likely formatter damage (keep generic markdown formatters off the wiki; see README)";

/// What the checks of a run share: the wiki, its settings, the policies the
/// checks of a block read, the check of the links and the run.
#[derive(Debug)]
pub struct Checks<'a> {
    /// The wiki's root, resolved.
    root: &'a Path,
    /// The wiki's settings, whose naming policy judges a name.
    settings: &'a Settings,
    /// Whether the wiki requires titles.
    titles_required: bool,
    /// The timestamp policy, which reads a stamp.
    timestamp: &'a TimestampPolicy,
    /// The check of the links of a file's prose.
    links: &'a LinkCheck<'a>,
    /// The run.
    context: Context<'a>,
}

/// What the check of a page, a file's name, or a folder and its index found.
#[derive(Debug, Default)]
pub struct Findings {
    /// The issues, in v1's order.
    pub issues: Vec<Issue>,
    /// What the check noticed, in v1's order, for the pass to place.
    pub noticed: Noticed,
    /// The failure that ended the check, where one did, which ends the run.
    pub failure: Option<LintError>,
}

/// What the check of one folder found: its own findings with its index's,
/// and the finding on each file's name.
#[derive(Debug)]
pub struct FolderFindings {
    /// The findings on the folder and its index.
    pub folder: Findings,
    /// The finding on the name of each file of the folder's listing, in its
    /// order.
    pub files: Vec<Findings>,
}

impl<'a> Checks<'a> {
    /// Returns the checks of the wiki at `root`, a resolved path, with its
    /// settings `settings`, whether it requires titles, its timestamp
    /// policy, the check of its links and the run `context`.
    pub fn new(
        root: &'a Path,
        settings: &'a Settings,
        titles_required: bool,
        timestamp: &'a TimestampPolicy,
        links: &'a LinkCheck<'a>,
        context: Context<'a>,
    ) -> Self {
        Self {
            root,
            settings,
            titles_required,
            timestamp,
            links,
            context,
        }
    }

    /// Checks the page `file` as v1's loop over a folder's pages does once
    /// it has read the page: its line ends, its regions and conflict markers,
    /// the diff `update` would make, its escaped wikilinks, its block, its
    /// hand-wrap mangles, the links of its prose and the control characters
    /// of its content.
    ///
    /// A conflict marker outside a `no-lint` region ends the check, as v1
    /// passes the rest by.
    pub fn page(&self, file: &CheckedFile<'_>) -> Findings {
        let mut found = Findings::default();
        if let Err(failure) = self.checked_page(file, &mut found) {
            found.failure = Some(failure);
        }
        found
    }

    /// Checks the folder `view` gives and its index, as v1's loop over the
    /// folders does: a nested wiki root, the folder's name, each page a
    /// folder of its name shadows, the index, and then the name of each file
    /// of the folder.
    pub fn folder(&self, view: &IndexView<'_>) -> FolderFindings {
        let mut folder = Findings::default();
        if let Err(failure) = self.checked_folder(view, &mut folder) {
            folder.failure = Some(failure);
        }
        let files = view
            .files
            .iter()
            .zip(view.stems)
            .map(|(file, &stem)| {
                let mut found = Findings::default();
                match self.page_name(file, stem) {
                    Ok(issue) => found.issues.extend(issue),
                    Err(failure) => found.failure = Some(failure),
                }
                found
            })
            .collect();
        FolderFindings { folder, files }
    }

    /// Checks the page `file` as [`Self::page`] does, and keeps what it
    /// finds on `found`.
    fn checked_page(&self, file: &CheckedFile<'_>, found: &mut Findings) -> Result<(), LintError> {
        let path = file.path.as_str();
        let masked = wiki_format::mask_code(file.text);
        if file.crlf {
            found.noticed.push(Notice::CrlfNotice {
                path: path.to_owned(),
            });
        }
        let (suppressed, regions) = file::lint_regions(file.path, &masked);
        found.issues.extend(regions);
        if any_unsuppressed(&conflict::conflict_marker_lines(file.text), &suppressed) {
            found.issues.push(conflict_markers(path));
            return Ok(());
        }
        found.issues.extend(file::diff(file));
        if any_unsuppressed(&wiki_format::escaped_wikilink_lines(&masked), &suppressed) {
            found.issues.push(escaped_wikilinks(path));
        }
        // A block that never closes is kept as it is written; any other page
        // with no block is adopted.
        let (_, content) = wiki_format::parse_page(file.text);
        let first_line = file.text.split('\n').next().unwrap_or_default();
        let first_line = text::lstrip_chars(first_line, "\u{feff}");
        match file.block {
            None if text::strip(first_line) == "---" => {
                let line = format!("{path}: Malformed frontmatter (no closing ---)");
                found
                    .issues
                    .push(Issue::new(IssueKind::MalformedFrontmatter, path, line));
            }
            Some(_) => found.issues.extend(file::lint_unrepairable(file)),
            None => {
                let line = format!("{path}: Bare page (no frontmatter); update will adopt it");
                found
                    .issues
                    .push(Issue::new(IssueKind::BarePage, path, line));
            }
        }
        self.block(file, found)?;
        found
            .issues
            .extend(file::lint_wrap_mangles(file, &masked, &suppressed));
        self.prose_links(file.path, content, found)?;
        if let Some(notice) = file::lint_content_controls(file, &suppressed) {
            found.noticed.push(notice);
        }
        Ok(())
    }

    /// Checks the folder `view` gives and its index, as [`Self::folder`]
    /// does but for the names of its files, and keeps what it finds on
    /// `found`.
    fn checked_folder(&self, view: &IndexView<'_>, found: &mut Findings) -> Result<(), LintError> {
        let folder = &view.folder.path;
        let spelled = spelled_folder(folder);
        // A nested declared root marks a wiki of its own, which `update`
        // refuses to sweep across.
        if !folder.is_root() {
            if is_file(&self.root.join(folder.as_str()).join(SETTINGS)) {
                let line = format!(
                    "{spelled}/: Nested wiki root (declared by {SETTINGS}); update refuses to \
                     sweep across it"
                );
                found
                    .issues
                    .push(Issue::new(IssueKind::NestedWikiRoot, spelled, line));
            }
            let spelling = PurePath::new(folder.as_str());
            if let Some(violation) = self.settings.name_violation(spelling.name())? {
                let line = format!("{spelled}/: Invalid folder name: {violation}");
                let issue = Issue::new(IssueKind::InvalidFolderName, spelled, line)
                    .with("reason", violation.to_string());
                found.issues.push(issue);
            }
        }
        // A folder hides the page of its name, which a read of the name
        // finds second.
        for child in &view.folder.folders {
            let page = format!("{child}.md");
            if is_file(&self.root.join(&page)) {
                let spelling = PurePath::new(child.as_str());
                let name = spelling.name();
                let line = format!("{page}: Shadowed by folder {name}/");
                let issue = Issue::new(IssueKind::ShadowedPage, page, line).with("folder", name);
                found.issues.push(issue);
            }
        }
        match &view.index {
            Some(index) => self.index(view, index, found),
            None => {
                let line = format!("{spelled}/: Missing index");
                found
                    .issues
                    .push(Issue::new(IssueKind::MissingIndex, spelled, line));
                Ok(())
            }
        }
    }

    /// Checks the index `file` of the folder `view` gives, as v1's loop does
    /// once it has read the index, and keeps what it finds on `found`.
    ///
    /// A conflict marker outside a `no-lint` region passes the rest of the
    /// index's checks by, as v1 does.
    fn index(
        &self,
        view: &IndexView<'_>,
        file: &CheckedFile<'_>,
        found: &mut Findings,
    ) -> Result<(), LintError> {
        let path = file.path.as_str();
        let masked = wiki_format::mask_code(file.text);
        if file.crlf {
            found.noticed.push(Notice::CrlfNotice {
                path: path.to_owned(),
            });
        }
        let (suppressed, regions) = file::lint_regions(file.path, &masked);
        found.issues.extend(regions);
        if any_unsuppressed(&conflict::conflict_marker_lines(file.text), &suppressed) {
            found.issues.push(conflict_markers(path));
            return Ok(());
        }
        // The hint the merge driver left for a hand resolution outlives its
        // markers.
        if any_unsuppressed(&conflict::merge_hint_lines(file.text), &suppressed) {
            let line = format!("{path}: Leftover merge repair hint; delete the hint comment line");
            found
                .issues
                .push(Issue::new(IssueKind::MergeHint, path, line));
        }
        found.issues.extend(file::diff(file));
        if marker::index_missing_marker(file.text, &listed_folder(view)) {
            let line = if marker::index_mangled_marker(file.text) {
                format!(
                    "{path}: Index missing {DELIMITER} delimiter with a thematic break in its \
                     place: {FORMATTER_DAMAGE}"
                )
            } else {
                format!("{path}: Index missing {DELIMITER} delimiter")
            };
            found
                .issues
                .push(Issue::new(IssueKind::MissingDelimiter, path, line));
        }
        if any_unsuppressed(&wiki_format::escaped_wikilink_lines(&masked), &suppressed) {
            found.issues.push(escaped_wikilinks(path));
        }
        // An index with no closed block is emptied or truncated, which
        // `update` keeps as it is.
        let parsed = wiki_format::parse_index(file.text, DELIMITER);
        match file.block {
            None => {
                let line = format!(
                    "{path}: Empty or truncated index (no frontmatter); restore it from git or \
                     delete it to rebuild"
                );
                found
                    .issues
                    .push(Issue::new(IssueKind::TruncatedIndex, path, line));
            }
            Some(_) => found.issues.extend(file::lint_unrepairable(file)),
        }
        self.block(file, found)?;
        // The root's name has no folder above it whose check judges it.
        if view.folder.path.is_root() {
            let name = file
                .block
                .map(|block| block.name().map_err(CheckFileError::from))
                .transpose()?
                .flatten();
            if let Some(name) = name.filter(|name| !name.is_empty())
                && let Some(violation) = self.settings.name_violation(&name)?
            {
                let line = format!(
                    "{path}: Invalid wiki name {}: {violation}",
                    repr::py_repr(&name)
                );
                let issue = Issue::new(IssueKind::InvalidWikiName, path, line)
                    .with("name", name)
                    .with("reason", violation.to_string());
                found.issues.push(issue);
            }
        }
        self.rows(view, file, &parsed.links, found)?;
        found
            .issues
            .extend(file::lint_wrap_mangles(file, &masked, &suppressed));
        self.prose_links(file.path, &parsed.user_content, found)?;
        if text::strip(&parsed.user_content).is_empty() {
            found.noticed.push(Notice::ContentEmpty {
                path: path.to_owned(),
            });
        }
        if let Some(notice) = file::lint_content_controls(file, &suppressed) {
            found.noticed.push(notice);
        }
        Ok(())
    }

    /// Runs the six checks of the block of `file`, and keeps what they find
    /// on `found`.
    ///
    /// # Errors
    ///
    /// Returns the failure of a reader of the block, whose notices before
    /// it are kept.
    fn block(&self, file: &CheckedFile<'_>, found: &mut Findings) -> Result<(), LintError> {
        let run = file::lint_block(file, self.titles_required, self.timestamp);
        for notice in run.notices {
            found.noticed.push(notice);
        }
        found.issues.extend(run.result?);
        Ok(())
    }

    /// Checks the rows `links` of the index `file` of the folder `view`
    /// gives, as v1 does: a row whose target the folder does not list is
    /// broken, or names the cause the walk takes its target out for, and a
    /// row whose page holds no authored desc is held to end in a period.
    /// The parent's row is never judged.
    fn rows(
        &self,
        view: &IndexView<'_>,
        file: &CheckedFile<'_>,
        links: &[Link],
        found: &mut Findings,
    ) -> Result<(), LintError> {
        let path = file.path.as_str();
        let folder = view.folder;
        let expected: HashSet<String> =
            plan::expected_links(&folder.path, &folder.folders, view.files, view.stems)
                .into_iter()
                .map(|(target, _)| unicode::nfc(&target).into_owned())
                .collect();
        for Link {
            target,
            label,
            desc,
        } in links
        {
            if label == PARENT {
                continue;
            }
            // A target the folder does not list is gone, or still on disk
            // and taken out of the walk, which the issue names.
            if !expected.contains(unicode::nfc(target).as_ref()) {
                let row = format!("[[{target}|{label}]]");
                let cause = self
                    .links
                    .skip_cause(target, self.context, &mut found.noticed)?;
                let (kind, words, pattern) = match cause {
                    Some(SkipCause::Link) => (
                        IssueKind::SymlinkLinkTarget,
                        "targets a symlink; symlinked files are not indexed".to_owned(),
                        None,
                    ),
                    Some(SkipCause::Pattern(pattern)) => (
                        IssueKind::ExcludedLinkTarget,
                        format!(
                            "targets an excluded path; excluded paths are not indexed \
                             (exclude.patterns: {})",
                            repr::py_repr(&pattern)
                        ),
                        Some(pattern),
                    ),
                    Some(SkipCause::Gitignore) => (
                        IssueKind::GitignoredLinkTarget,
                        "targets a gitignored path; gitignored paths are not indexed".to_owned(),
                        None,
                    ),
                    None => (IssueKind::BrokenLink, String::new(), None),
                };
                let line = if kind == IssueKind::BrokenLink {
                    format!("{path}: Broken link {row}")
                } else {
                    format!("{path}: Link {row} {words}")
                };
                let mut issue = Issue::new(kind, path, line)
                    .with("target", target.as_str())
                    .with("label", label.as_str());
                if let Some(pattern) = pattern {
                    issue = issue.with("pattern", pattern);
                }
                found.issues.push(issue);
                continue;
            }
            // The period is judged only of an authored desc: where the page
            // holds a real one, `update` writes it into the row, and the diff
            // shows any drift.
            let child_desc = self.child_desc(view, target)?;
            if !child_desc.is_some_and(|desc| !desc.is_empty() && (desc != PLACEHOLDER_DESC)) {
                found
                    .issues
                    .extend(file::lint_link_desc(file.path, target, label, desc));
            }
        }
        Ok(())
    }

    /// Returns the desc of the planned block of the page the row target
    /// `target` names, as v1 reads it: from the plan, where the plan holds
    /// the page under that spelling, and else from the disk. `None` where
    /// the target names no page, or its page holds no desc.
    ///
    /// # Errors
    ///
    /// Returns the failure of the page's read from the disk, and v1's
    /// `IndexError` where the desc cannot be read.
    fn child_desc(&self, view: &IndexView<'_>, target: &str) -> Result<Option<String>, LintError> {
        let Some(child) = name::target_page(self.root, target) else {
            return Ok(None);
        };
        // The page is the target as written where it holds its suffix, and
        // else the target with the suffix a link drops.
        let literal = child.file_name().map(|name| name.as_bytes())
            == Some(PurePath::new(target).name().as_bytes());
        let page = if literal {
            target.to_owned()
        } else {
            format!("{target}.md")
        };
        let relative = RelativePath::new(page).expect(
            "a listed row's target is a path the walk spells, in one normal form or another",
        );
        if let Some(fields) = view.children.get(&relative) {
            return Ok(fields.planned_desc.clone().map_err(CheckFileError::from)?);
        }
        let Some(text) = read::current_text(self.root, &relative, None)? else {
            return Ok(None);
        };
        let (block, _) = wiki_format::parse_page(&text);
        let desc = block
            .map(|block| {
                block
                    .desc()
                    .map(|desc| desc.map(Cow::into_owned))
                    .map_err(CheckFileError::from)
            })
            .transpose()?;
        Ok(desc.flatten())
    }

    /// Checks the links of `content`, the prose of the file `path`, and keeps
    /// what the check finds on `found`.
    ///
    /// # Errors
    ///
    /// Returns the failure of a question a link's verdict needs, whose
    /// notices before it are kept.
    fn prose_links(
        &self,
        path: &RelativePath,
        content: &str,
        found: &mut Findings,
    ) -> Result<(), LintError> {
        let checked = self.links.lint_stale_links(path, content, self.context);
        found.noticed.append(checked.noticed);
        found.issues.extend(checked.result?);
        Ok(())
    }

    /// Returns the issue of the name of the file `file`, linked by its stem
    /// where `stem` says so, that the naming policy refuses, as v1 judges
    /// every file of a folder, a page or not.
    ///
    /// # Errors
    ///
    /// Returns the failure of the naming policy.
    fn page_name(&self, file: &RelativePath, stem: bool) -> Result<Option<Issue>, LintError> {
        let path = file.as_str();
        let spelled = PurePath::new(path);
        let linked = if stem { spelled.stem() } else { spelled.name() };
        let Some(violation) = self.settings.name_violation(linked)? else {
            return Ok(None);
        };
        let line = format!("{path}: Invalid page name: {violation}");
        let issue = Issue::new(IssueKind::InvalidPageName, path, line)
            .with("reason", violation.to_string());
        Ok(Some(issue))
    }
}

/// Returns whether any of `lines`, each a line of a file from 1, is outside
/// `suppressed`, the lines the `no-lint` regions hold.
fn any_unsuppressed(lines: &[usize], suppressed: &BTreeSet<usize>) -> bool {
    lines.iter().any(|line| !suppressed.contains(line))
}

/// Returns the `conflict_markers` issue of the file `path`.
fn conflict_markers(path: &str) -> Issue {
    let line = format!("{path}: Merge conflict markers");
    Issue::new(IssueKind::ConflictMarkers, path, line)
}

/// Returns the `escaped_wikilinks` issue of the file `path`.
fn escaped_wikilinks(path: &str) -> Issue {
    let line = format!("{path}: Escaped wikilinks: {FORMATTER_DAMAGE}");
    Issue::new(IssueKind::EscapedWikilinks, path, line)
}

/// Returns `folder` as v1 spells a folder in an issue: its path below the
/// root, and `.` for the root.
fn spelled_folder(folder: &RelativePath) -> &str {
    if folder.is_root() {
        "."
    } else {
        folder.as_str()
    }
}

/// Returns the folder `view` gives as the plan lists it, less the pages
/// stage A found gone, as v1 lists the folder again.
fn listed_folder<'v>(view: &IndexView<'v>) -> Cow<'v, Folder> {
    if view.files.len() == view.folder.files.len() {
        return Cow::Borrowed(view.folder);
    }
    Cow::Owned(Folder {
        path: view.folder.path.clone(),
        index: view.folder.index,
        folders: view.folder.folders.clone(),
        files: view.files.iter().map(|&file| file.clone()).collect(),
    })
}

/// Returns whether `path` is a regular file, a link to one followed, as
/// `pathlib`'s `is_file` asks.
fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}
