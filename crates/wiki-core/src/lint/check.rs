//! Page and folder checks run by the planner's workers.
//!
//! Each worker records a failure alongside earlier findings. The ordered
//! [`pass`](crate::lint::pass) decides which failure ends the run.

use std::cell::LazyCell;
use std::collections::HashMap;
use std::path::Path;

use wiki_format::Frontmatter;
use wiki_format::IndexDelimiter;
use wiki_format::Link;
use wiki_pytext::path::PurePath;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::conflict;
use crate::context::Context;
use crate::filesystem::FileId;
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
use crate::notice;
use crate::notice::Notice;
use crate::plan;
use crate::plan::IndexView;
use crate::plan::PARENT_LABEL;
use crate::relative::RelativePath;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::settings::TimestampPolicy;
use crate::walk::PAGE_SUFFIX;

const FORMATTER_DAMAGE: &str =
    "likely formatter damage (keep generic markdown formatters off the wiki; see README)";

/// The policies and shared link checks for one lint run.
#[derive(Debug)]
pub struct Checks<'a> {
    root: &'a Path,
    settings: &'a Settings,
    titles_required: bool,
    timestamp: &'a TimestampPolicy,
    now: &'a str,
    links: &'a LinkCheck<'a>,
    context: Context<'a>,
}

impl<'a> Checks<'a> {
    /// Creates checks for a wiki at a resolved root.
    ///
    /// Use the same timestamp policy, title requirement and stamp `now` as
    /// the plan. A lookup outside the plan uses that stamp to read the page.
    pub fn new(
        root: &'a Path,
        settings: &'a Settings,
        titles_required: bool,
        timestamp: &'a TimestampPolicy,
        now: &'a str,
        links: &'a LinkCheck<'a>,
        context: Context<'a>,
    ) -> Self {
        Self {
            root,
            settings,
            titles_required,
            timestamp,
            now,
            links,
            context,
        }
    }

    /// Checks a planned page. An unsuppressed conflict ends the file check.
    pub fn page(&self, file: &CheckedFile<'_>) -> Findings {
        Findings::collect(|found| self.check_file(file, None, found))
    }

    /// Checks a folder and its index, keeping file name findings separate
    /// so each can precede the corresponding page in the report.
    pub fn folder(&self, view: &IndexView<'_>) -> FolderFindings {
        let folder = Findings::collect(|found| self.check_folder(view, found));
        let files = view
            .files
            .iter()
            .zip(view.stems)
            .map(|(file, &stem)| self.file_name(file, stem))
            .collect();
        FolderFindings { folder, files }
    }

    fn file_name(&self, file: &RelativePath, stem: bool) -> Findings {
        Findings::collect(|found| {
            let label = plan::file_label(file, stem);
            if let Some(violation) = self.settings.name_violation(label)? {
                let line = format!("{file}: Invalid page name: {violation}");
                let issue = Issue::new(IssueKind::InvalidPageName, file.as_str(), line)
                    .with("reason", violation.to_string());
                found.issues.push(issue);
            }
            Ok(())
        })
    }

    fn check_folder(&self, view: &IndexView<'_>, found: &mut Findings) -> Result<(), LintError> {
        let folder = &view.folder.path;
        let path = folder.as_str();
        if !folder.is_root() {
            if self.root.join(path).join(SETTINGS).is_file() {
                let line = format!(
                    "{path}/: Nested wiki root (declared by {SETTINGS}); update refuses to \
                     sweep across it"
                );
                found
                    .issues
                    .push(Issue::new(IssueKind::NestedWikiRoot, path, line));
            }
            if let Some(violation) = self.settings.name_violation(PurePath::name_of(path))? {
                let line = format!("{path}/: Invalid folder name: {violation}");
                let issue = Issue::new(IssueKind::InvalidFolderName, path, line)
                    .with("reason", violation.to_string());
                found.issues.push(issue);
            }
        }
        self.shadowed_pages(view, &mut found.issues);
        let Some(index) = &view.index else {
            let path = if folder.is_root() { "." } else { path };
            let line = format!("{path}/: Missing index");
            found
                .issues
                .push(Issue::new(IssueKind::MissingIndex, path, line));
            return Ok(());
        };
        self.check_file(index, Some(view), found)
    }

    /// Folders take precedence over pages of the same name in a lookup.
    fn shadowed_pages(&self, view: &IndexView<'_>, issues: &mut Vec<Issue>) {
        if view.files.is_empty() {
            return;
        }
        // If the volume accepts another spelling, compare the folders
        // reached by the listed page stems. Comparing page identities
        // would count excluded hard links to a listed page.
        let aliases = LazyCell::new(|| {
            let mut pages = HashMap::new();
            for file in view.files {
                if let Some(stem) = file.as_str().strip_suffix(PAGE_SUFFIX)
                    && let Some(folder) = FileId::folder(&self.root.join(stem))
                {
                    pages.insert(folder, file.as_str());
                }
            }
            pages
        });
        for child in &view.folder.folders {
            let page = format!("{child}{PAGE_SUFFIX}");
            let page = if view
                .files
                .binary_search_by(|file| file.as_str().cmp(&page))
                .is_ok()
            {
                page.as_str()
            } else {
                if !self.root.join(&page).is_file() {
                    continue;
                }
                let Some(id) = FileId::folder(&self.root.join(child.as_str())) else {
                    continue;
                };
                let Some(&page) = aliases.get(&id) else {
                    continue;
                };
                page
            };
            let name = PurePath::name_of(child.as_str());
            let line = format!("{page}: Shadowed by folder {name}/");
            issues.push(Issue::new(IssueKind::ShadowedPage, page, line).with("folder", name));
        }
    }

    fn check_file(
        &self,
        file: &CheckedFile<'_>,
        index: Option<&IndexView<'_>>,
        found: &mut Findings,
    ) -> Result<(), LintError> {
        let path = file.path.as_str();
        let masked = wiki_format::mask_code(file.text);
        if file.crlf {
            found.noticed.push(Notice::CrlfNotice {
                path: path.to_owned(),
            });
        }
        let (suppressed, regions) = file::lint_regions(file.path, &masked, file.text);
        found.issues.extend(regions);
        let visible = |lines: Vec<usize>| lines.into_iter().any(|line| !suppressed.contains(&line));
        if visible(conflict::conflict_marker_lines(file.text)) {
            let line = format!("{path}: Merge conflict markers");
            found
                .issues
                .push(Issue::new(IssueKind::ConflictMarkers, path, line));
            return Ok(());
        }
        // A merge hint can survive manual resolution of the conflict.
        if index.is_some() && visible(conflict::merge_hint_lines(file.text)) {
            let line = format!("{path}: Leftover merge repair hint; delete the hint comment line");
            found
                .issues
                .push(Issue::new(IssueKind::MergeHint, path, line));
        }
        found.issues.extend(file::diff(file));
        if let Some(view) = index {
            found.issues.extend(missing_delimiter(view, file));
        }
        if visible(wiki_format::escaped_wikilink_lines(&masked)) {
            let line = format!("{path}: Escaped wikilinks: {FORMATTER_DAMAGE}");
            found
                .issues
                .push(Issue::new(IssueKind::EscapedWikilinks, path, line));
        }

        if let Some(block) = file.block {
            found.issues.extend(file::lint_unrepairable(file));
            let fields = file::lint_block(file, self.titles_required, self.timestamp);
            for notice in fields.notices {
                found.noticed.push(notice);
            }
            found.issues.extend(fields.result?);
            // The root has no parent to check its name.
            if index.is_some_and(|view| view.folder.path.is_root()) {
                found.issues.extend(self.wiki_name(path, block)?);
            }
        } else {
            found.issues.push(missing_block(file, index.is_some()));
        }

        let content = if let Some(view) = index {
            self.rows(view, file.path, found)?;
            view.parsed.user_content.as_str()
        } else {
            wiki_format::split_page(file.text).1
        };
        found
            .issues
            .extend(file::lint_wrap_mangles(file, &masked, &suppressed));
        let links = self
            .links
            .lint_stale_links(file.path, content, self.context);
        found.noticed.append(links.noticed);
        found.issues.extend(links.result?);
        if index.is_some() && text::strip(content).is_empty() {
            found.noticed.push(Notice::ContentEmpty {
                path: path.to_owned(),
            });
        }
        if let Some(notice) = file::lint_content_controls(file, &suppressed) {
            found.noticed.push(notice);
        }
        Ok(())
    }

    fn wiki_name(&self, path: &str, block: &Frontmatter) -> Result<Option<Issue>, LintError> {
        let name = block.name().map_err(CheckFileError::from)?;
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return Ok(None);
        };
        let Some(violation) = self.settings.name_violation(&name)? else {
            return Ok(None);
        };
        let line = format!(
            "{path}: Invalid wiki name {}: {violation}",
            repr::py_repr(&name)
        );
        let issue = Issue::new(IssueKind::InvalidWikiName, path, line)
            .with("name", name)
            .with("reason", violation.to_string());
        Ok(Some(issue))
    }

    fn rows(
        &self,
        view: &IndexView<'_>,
        path: &RelativePath,
        found: &mut Findings,
    ) -> Result<(), LintError> {
        let folder = view.folder;
        let targets = plan::expected_targets(&folder.path, &folder.folders, view.files, view.stems);
        let rows = plan::match_links(&view.parsed.links, targets.iter().map(String::as_str));
        for row in &view.parsed.links {
            if row.label == PARENT_LABEL {
                continue;
            }
            let target = row.target.as_str();
            if rows.held.contains_key(target) {
                let cause = self
                    .links
                    .skip_cause(target, self.context, &mut found.noticed)?;
                found.issues.push(unlisted_row(path.as_str(), row, cause));
                continue;
            }
            // The page owns its description when update copies it into the
            // row. Only an independently authored row needs a period check.
            let listed = rows.aliases.get(target).copied().unwrap_or(target);
            if !self.has_child_desc(view, listed)? {
                found
                    .issues
                    .extend(file::lint_link_desc(path, target, &row.label, &row.desc));
            }
        }
        Ok(())
    }

    /// Lint sees the whole plan, including later indexes. Only a target
    /// absent from the plan under its listed spelling needs a disk read.
    fn has_child_desc(&self, view: &IndexView<'_>, target: &str) -> Result<bool, LintError> {
        let Some(child) = name::target_page(self.root, target) else {
            return Ok(false);
        };
        let page = plan::row_page(target, &child);
        let disk;
        let fields = if let Some(fields) = view.children.get(&page) {
            fields
        } else {
            disk = plan::disk_fields(self.root, &page, self.now)?;
            let Some(fields) = &disk else {
                return Ok(false);
            };
            fields
        };
        let desc = fields
            .planned_desc
            .as_ref()
            .map_err(|error| CheckFileError::from(error.clone()))?;
        Ok(desc.as_deref().is_some_and(wiki_format::is_authored))
    }
}

/// Issues, notices and any failure from one check, in report order.
#[derive(Debug, Default)]
pub struct Findings {
    /// Issues found before the check ended.
    pub issues: Vec<Issue>,
    /// Notices waiting for [`pass`](crate::lint::pass) to place them.
    pub noticed: Noticed,
    /// The error that ended the check, if any.
    pub failure: Option<LintError>,
}

impl Findings {
    fn collect(check: impl FnOnce(&mut Self) -> Result<(), LintError>) -> Self {
        let mut found = Self::default();
        found.failure = check(&mut found).err();
        found
    }
}

/// Findings for one folder and the names in its listing.
#[derive(Debug)]
pub struct FolderFindings {
    /// Findings for the folder and its index.
    pub folder: Findings,
    /// One name check per surviving file, in listing order.
    pub files: Vec<Findings>,
}

fn missing_delimiter(view: &IndexView<'_>, file: &CheckedFile<'_>) -> Option<Issue> {
    let has_children = !view.folder.folders.is_empty() || !view.files.is_empty();
    if !marker::index_missing_marker(view.delimiter, has_children) {
        return None;
    }
    let path = file.path.as_str();
    let line = if matches!(view.delimiter, IndexDelimiter::Ambiguous(_)) {
        Notice::IndexAmbiguous {
            path: path.to_owned(),
        }
        .description()
    } else if marker::index_mangled_marker(file.text) {
        format!(
            "{path}: Index missing {DELIMITER} delimiter with a thematic break in its \
             place: {FORMATTER_DAMAGE}"
        )
    } else {
        format!("{path}: Index missing {DELIMITER} delimiter")
    };
    Some(Issue::new(IssueKind::MissingDelimiter, path, line))
}

fn missing_block(file: &CheckedFile<'_>, index: bool) -> Issue {
    let path = file.path.as_str();
    let (kind, line) = if index {
        (
            IssueKind::TruncatedIndex,
            format!(
                "{path}: Empty or truncated index (no frontmatter); restore it from git or \
                 delete it to rebuild"
            ),
        )
    } else if plan::has_opening_fence(file.text) {
        (
            IssueKind::MalformedFrontmatter,
            format!("{path}: Malformed frontmatter ({})", notice::UNCLOSED),
        )
    } else {
        (
            IssueKind::BarePage,
            format!("{path}: Bare page (no frontmatter); update will adopt it"),
        )
    };
    Issue::new(kind, path, line)
}

fn unlisted_row(path: &str, row: &Link, cause: Option<SkipCause>) -> Issue {
    let target = row.target.as_str();
    let label = row.label.as_str();
    let link = format!("[[{target}|{label}]]");
    let (kind, line) = match &cause {
        Some(SkipCause::Link) => (
            IssueKind::SymlinkLinkTarget,
            format!("{path}: Link {link} targets a symlink; symlinked files are not indexed"),
        ),
        Some(SkipCause::Pattern(pattern)) => (
            IssueKind::ExcludedLinkTarget,
            format!(
                "{path}: Link {link} targets an excluded path; excluded paths are not indexed \
                 (exclude.patterns: {})",
                repr::py_repr(pattern)
            ),
        ),
        Some(SkipCause::Gitignore) => (
            IssueKind::GitignoredLinkTarget,
            format!(
                "{path}: Link {link} targets a gitignored path; gitignored paths are not indexed"
            ),
        ),
        None => (IssueKind::BrokenLink, format!("{path}: Broken link {link}")),
    };
    let issue = Issue::new(kind, path, line)
        .with("target", target)
        .with("label", label);
    if let Some(SkipCause::Pattern(pattern)) = cause {
        issue.with("pattern", pattern)
    } else {
        issue
    }
}
