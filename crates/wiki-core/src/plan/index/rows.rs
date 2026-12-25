//! Planning an index against its folder listing and the visible child fields.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::HashSet;
use std::mem;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_format::Index;
use wiki_format::IndexDelimiter;
use wiki_format::Link;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::text;

use crate::marker;
use crate::marker::DELIMITER;
use crate::name;
use crate::notice::Notice;
use crate::plan::ChildFields;
use crate::plan::Children;
use crate::plan::Kept;
use crate::plan::PlanError;
use crate::plan::PlanPageError;
use crate::plan::Position;
use crate::plan::ReadChildError;
use crate::plan::Retain;
use crate::plan::Staged;
use crate::plan::block;
use crate::plan::index::Header;
use crate::plan::index::IndexAction;
use crate::plan::index::IndexFile;
use crate::plan::index::IndexView;
use crate::plan::index::PARENT_LABEL;
use crate::plan::index::Rows;
use crate::plan::index::is_link;
use crate::plan::index::links;
use crate::plan::index::links::Child;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::settings::Settings;
use crate::walk;
use crate::walk::Folder;
use crate::walk::PAGE_SUFFIX;

/// One worker's view of a folder. Parsing, planning and lint must agree on
/// which pages still exist and which can be linked by stem.
pub(super) struct RowPlanner<'a> {
    root: &'a Path,
    folder: &'a Folder,
    files: Vec<&'a RelativePath>,
    stems: Vec<bool>,
    children: &'a Children<'a>,
    reader: Position,
    now: &'a str,
}

impl<'a> RowPlanner<'a> {
    pub(super) fn new(
        root: &'a Path,
        folder: &'a Folder,
        gone: &HashSet<&RelativePath>,
        children: &'a Children<'a>,
        reader: Position,
        now: &'a str,
    ) -> Self {
        let files: Vec<_> = folder
            .files
            .iter()
            .filter(|file| !gone.contains(file))
            .collect();
        let stems = files
            .iter()
            .map(|file| name::links_by_stem(root, file))
            .collect();
        Self {
            root,
            folder,
            files,
            stems,
            children,
            reader,
            now,
        }
    }

    /// Checks even a skipped index against its original text. Only a
    /// successful rendering can enter the write plan, including CRLF fixes.
    pub(super) fn stage<T>(
        &self,
        file: IndexFile,
        action: IndexAction,
        settings: &Settings,
        retain: Retain<'_>,
        check: &impl Fn(&IndexView<'_>) -> T,
    ) -> Result<(Rows, Option<T>), PlanError> {
        let text = file.source.text.as_deref().unwrap_or_default();
        let (parsed, delimiter) = self.parse(text);
        let mut notices = Vec::new();
        let mut pruned = Vec::new();
        let mut refusal = None;
        let rendered = match action {
            IndexAction::Skip(notice) => {
                notices.push(notice);
                Ok(None)
            }
            IndexAction::RefuseRepair(reason) => {
                refusal = Some(reason);
                notices.push(block::malformed(&file.path, reason));
                Ok(None)
            }
            IndexAction::Render(_) if matches!(delimiter, IndexDelimiter::Ambiguous(_)) => {
                notices.push(Notice::IndexAmbiguous {
                    path: file.path.as_str().to_owned(),
                });
                Ok(None)
            }
            IndexAction::Render(header) => {
                let path = file.path.as_str();
                if file.source.text.is_none() {
                    notices.push(Notice::IndexCreate {
                        path: path.to_owned(),
                    });
                }
                let expected = self.expected(settings, &mut notices)?;
                let labels = self.category_labels()?;
                let mut merged =
                    links::merge(&parsed.links, &expected, &labels, &self.files, &self.stems);
                pruned = mem::take(&mut merged.pruned);
                self.render(path, *header, &parsed.user_content, merged)
                    .map(Some)
            }
        };
        let checked = rendered.as_ref().ok().map(|rendered| {
            let planned = rendered.as_ref().map(|rendered| rendered.text.as_str());
            check(&IndexView {
                folder: self.folder,
                files: &self.files,
                stems: &self.stems,
                index: file.checked(planned, refusal),
                parsed: &parsed,
                delimiter,
                children: self.children,
            })
        });
        let mut staged = Staged {
            position: file.position,
            path: file.path,
            conflicted: file.conflicted,
            kept: None,
            notices,
        };
        let after_pruning = rendered.map(|rendered| {
            let Some(rendered) = rendered else {
                return Vec::new();
            };
            if let Retain::ForUpdate(listed) = retain {
                staged.kept = Kept::admit(file.source, rendered.text, listed.holds(&staged.path));
            }
            rendered.notices
        });
        Ok((
            Rows {
                file: staged,
                pruned,
                after_pruning,
            },
            checked,
        ))
    }

    /// Only a disputed break needs the descriptions. A missing or unreadable
    /// field cannot confirm that a line belongs to a row.
    fn parse(&self, text: &str) -> (Index, IndexDelimiter) {
        let desc = |path: &RelativePath| {
            self.children
                .seen_from(self.reader, path)
                .and_then(|fields| fields.desc.as_ref().ok()?.as_deref())
                .unwrap_or_default()
        };
        let listed = self
            .listed()
            .map(|child| (child.target(), desc(&child.field_path())));
        marker::parse_index(text, listed, |&desc| desc.to_owned())
    }

    fn listed(&self) -> impl Iterator<Item = Child<'_>> {
        links::children(&self.folder.folders, &self.files, &self.stems)
    }

    /// Checks the original name before composing the label for display.
    fn expected(
        &self,
        settings: &Settings,
        notices: &mut Vec<Notice>,
    ) -> Result<Vec<(String, String)>, PlanError> {
        let mut expected = Vec::with_capacity(1 + self.folder.folders.len() + self.files.len());
        if let Some(parent) = self.folder.path.parent() {
            expected.push((links::folder_target(parent), PARENT_LABEL.to_owned()));
        }
        let mut invalid = HashSet::new();
        for child in self.listed() {
            let name = child.name();
            let target = child.target();
            if let Some(violation) = settings.name_violation(name)? {
                // The page planner already warned about a split heading.
                let warned = name.contains(['\r', '\n'])
                    && matches!(child, Child::File { path, .. } if walk::is_page(path.as_str()));
                if !warned {
                    notices.push(Notice::NameSkip {
                        path: child.path().as_str().to_owned(),
                        reason: violation.to_string(),
                    });
                }
                invalid.insert(target);
                continue;
            }
            expected.push((target, child.label("")));
        }
        // A rejected target cannot re-enter through another entry.
        expected.retain(|(target, _)| !invalid.contains(target));
        Ok(expected)
    }

    /// Category reads follow name checks and include even rejected entries.
    fn category_labels(&self) -> Result<HashMap<String, String>, PlanError> {
        let mut labels = HashMap::new();
        for child in self.listed() {
            if let Child::File { path, .. } = child
                && !walk::is_page(path.as_str())
            {
                continue;
            }
            let Some(fields) = self.visible_fields(&child.field_path())? else {
                continue;
            };
            let category = fields.category.as_deref().map_err(child_error)?;
            if !category.is_empty() {
                labels.insert(child.target(), child.label(category));
            }
        }
        Ok(labels)
    }

    /// Only earlier files are visible as planned. A later or unplanned
    /// child contributes its current on-disk fields.
    fn visible_fields(
        &self,
        path: &RelativePath,
    ) -> Result<Option<Cow<'a, ChildFields>>, PlanError> {
        if let Some(fields) = self.children.seen_from(self.reader, path) {
            return Ok(Some(Cow::Borrowed(fields)));
        }
        Ok(disk_fields(self.root, path, self.now)?.map(Cow::Owned))
    }

    fn render(
        &self,
        path: &str,
        header: Header,
        user_content: &str,
        merged: links::Merged<'_>,
    ) -> Result<Rendered, PlanError> {
        let mut rows = links::sort_links(merged.rows);
        let mut notices: Vec<_> = merged
            .added
            .into_iter()
            .map(|Link { target, label, .. }| Notice::LinkAdd {
                path: path.to_owned(),
                target,
                label,
            })
            .collect();
        let overwritten = self.propagate(&mut rows, &merged.aliases)?;
        // A short conflict can span rows. Compare descriptions only after
        // escaping the whole group so another run reports no change.
        wiki_format::escape_row_conflicts(Some(&header.frontmatter), &mut rows, user_content);
        for Overwrite {
            row,
            previous,
            page,
        } in overwritten
        {
            let link = &rows[row];
            if link.desc != previous {
                notices.push(Notice::DescOverwrite {
                    path: path.to_owned(),
                    target: link.target.clone(),
                    label: link.label.clone(),
                    page: Some(page.as_str().to_owned()),
                });
            }
        }
        let heading = header.heading.map_err(PlanError::Index)?;
        let text = wiki_format::render_index(
            &heading,
            &header.frontmatter,
            &rows,
            user_content,
            DELIMITER,
        );
        Ok(Rendered { text, notices })
    }

    /// Copies authored child descriptions into rows, preserving existing
    /// wrapping when only whitespace differs.
    fn propagate(
        &self,
        rows: &mut [Link],
        aliases: &HashMap<&str, &str>,
    ) -> Result<Vec<Overwrite>, PlanError> {
        let mut overwritten = Vec::new();
        let mut plain = HashMap::new();
        for (row, link) in rows.iter_mut().enumerate() {
            if link.label == PARENT_LABEL {
                continue;
            }
            // A preserved spelling can name a different file on this volume.
            // Only open the spelling admitted by the walk.
            let target = aliases
                .get(link.target.as_str())
                .copied()
                .unwrap_or(&link.target);
            let Some(child) = name::target_page(self.root, target) else {
                continue;
            };
            if !resolves_inside(self.root, &child, &mut plain) {
                continue;
            }
            let page = row_page(target, &child);
            let Some(fields) = self.visible_fields(&page)? else {
                continue;
            };
            let desc = fields.desc.as_ref().map_err(child_error)?;
            let Some(desc) = desc
                .as_deref()
                .filter(|desc| wiki_format::is_authored(desc))
            else {
                continue;
            };
            // The reader strips trailing whitespace on each line. Escape
            // lines that would otherwise be read as index structure.
            let lines: Vec<&str> = text::strip(desc).split('\n').map(text::rstrip).collect();
            let desc = wiki_format::escape_desc(&lines.join("\n"), DELIMITER);
            if text::split(&link.desc).eq(text::split(&desc)) {
                continue;
            }
            let previous = mem::replace(&mut link.desc, desc);
            if wiki_format::is_authored(&previous) {
                overwritten.push(Overwrite {
                    row,
                    previous,
                    page,
                });
            }
        }
        Ok(overwritten)
    }
}

struct Rendered {
    text: String,
    notices: Vec<Notice>,
}

struct Overwrite {
    row: usize,
    previous: String,
    page: RelativePath,
}

/// Reads a child's fields when the plan has no visible entry for its path.
pub(crate) fn disk_fields(
    root: &Path,
    path: &RelativePath,
    now: &str,
) -> Result<Option<ChildFields>, ReadError> {
    let Some(text) = read::current_text(root, path, None)? else {
        return Ok(None);
    };
    Ok(Some(block::child_fields(&text, None, None, now)))
}

/// Restores a page's omitted suffix only when [`name::target_page`] did.
/// A target ending in `.md` can refer to either `a.md` or `a.md.md`.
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

fn child_error(error: &ReadChildError) -> PlanError {
    match error {
        ReadChildError::Stamp(error) => PlanError::Index(error.clone().into()),
        ReadChildError::Field(error) => PlanError::Index(PlanPageError::from_field(error.clone())),
    }
}

/// A regular file in a directory that resolves to itself needs no second
/// resolution. Cache this per folder, but check links individually. A link
/// can appear above the walk's scope or replace a folder after the recheck.
fn resolves_inside(root: &Path, child: &Path, plain: &mut HashMap<PathBuf, bool>) -> bool {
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
