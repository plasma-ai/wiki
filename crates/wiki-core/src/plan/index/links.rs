//! Matching and ordering the rows of a folder's index.

use std::borrow::Cow;
use std::collections::HashMap;

use wiki_format::Link;
use wiki_pytext::path::PurePath;
use wiki_pytext::unicode;

use crate::map;
use crate::marker;
use crate::name;
use crate::plan::index::PARENT_LABEL;
use crate::plan::index::index_of;
use crate::relative::RelativePath;
use crate::walk;
use crate::walk::PAGE_SUFFIX;

/// Every target the listing supplies, including those with invalid names
/// that lint diagnoses separately.
pub(crate) fn expected_targets(
    folder: &RelativePath,
    folders: &[RelativePath],
    files: &[&RelativePath],
    stems: &[bool],
) -> Vec<String> {
    let mut expected = Vec::with_capacity(1 + folders.len() + files.len());
    expected.extend(folder.parent().map(folder_target));
    expected.extend(children(folders, files, stems).map(Child::target));
    expected
}

/// A listed child. Parent rows have no child fields or name checks.
#[derive(Clone, Copy)]
pub(super) enum Child<'a> {
    Folder(&'a RelativePath),
    File {
        path: &'a RelativePath,
        by_stem: bool,
    },
}

impl<'a> Child<'a> {
    pub(super) fn path(self) -> &'a RelativePath {
        match self {
            Self::Folder(path) | Self::File { path, .. } => path,
        }
    }

    pub(super) fn name(self) -> &'a str {
        match self {
            Self::Folder(path) => PurePath::name_of(path.as_str()),
            Self::File { path, by_stem } => file_label(path, by_stem),
        }
    }

    /// A folder contributes the fields of its index.
    pub(super) fn field_path(self) -> Cow<'a, RelativePath> {
        match self {
            Self::Folder(path) => Cow::Owned(index_of(path)),
            Self::File { path, .. } => Cow::Borrowed(path),
        }
    }

    /// Composes the display label only. A target keeps the spelling used
    /// by the file system, even if another name has the same composed form.
    pub(super) fn label(self, category: &str) -> String {
        let mut label = if category.is_empty() {
            self.name().to_owned()
        } else {
            format!("[{category}] {}", self.name())
        };
        if matches!(self, Self::Folder(_)) {
            label.push('/');
        }
        match unicode::nfc(&label) {
            Cow::Borrowed(_) => label,
            Cow::Owned(composed) => composed,
        }
    }

    pub(super) fn target(self) -> String {
        match self {
            Self::Folder(path) => folder_target(path.as_str()),
            Self::File {
                path,
                by_stem: true,
            } => name::page_stem(path)
                .expect("only pages link by stem")
                .to_owned(),
            Self::File {
                path,
                by_stem: false,
            } => path.as_str().to_owned(),
        }
    }
}

pub(super) fn children<'a>(
    folders: &'a [RelativePath],
    files: &'a [&'a RelativePath],
    stems: &'a [bool],
) -> impl Iterator<Item = Child<'a>> {
    let folders = folders.iter().map(Child::Folder);
    let files = files
        .iter()
        .zip(stems)
        .map(|(&path, &by_stem)| Child::File { path, by_stem });
    folders.chain(files)
}

/// Returns the folder's index target without its page suffix.
pub(crate) fn folder_target(folder: &str) -> String {
    let stem = walk::index_stem();
    if folder.is_empty() {
        stem.to_owned()
    } else {
        format!("{folder}/{stem}")
    }
}

pub(crate) fn file_label(file: &RelativePath, stem: bool) -> &str {
    if stem {
        PurePath::stem_of(file.as_str())
    } else {
        PurePath::name_of(file.as_str())
    }
}

/// How the existing rows correspond to a folder's listing.
#[derive(Debug)]
pub(crate) struct LinkMatches<'a> {
    /// One existing row per expected target, in listing order.
    matched: Vec<Option<&'a Link>>,
    /// Unmatched rows by target.
    pub(crate) held: HashMap<&'a str, &'a Link>,
    /// Targets kept under a different spelling, mapped to the listed one.
    pub(crate) aliases: HashMap<&'a str, &'a str>,
}

/// Matches rows for planning, lint and map. The last row for a target wins.
pub(crate) fn match_links<'a>(
    links: &'a [Link],
    targets: impl Iterator<Item = &'a str> + Clone,
) -> LinkMatches<'a> {
    let mut held = HashMap::with_capacity(links.len());
    for link in links {
        held.insert(link.target.as_str(), link);
    }
    match_targets(held, targets)
}

/// Reserves exact matches before considering Unicode aliases. A description
/// can move only when one unmatched row and one missing target share a name.
fn match_targets<'a>(
    mut held: HashMap<&'a str, &'a Link>,
    targets: impl Iterator<Item = &'a str> + Clone,
) -> LinkMatches<'a> {
    let mut matched: Vec<_> = targets.clone().map(|target| held.remove(target)).collect();
    let mut aliases = HashMap::new();
    if !held.is_empty() && matched.iter().any(Option::is_none) {
        let available = marker::unique_aliases(held.keys().copied(), |&target| target);
        let missing = targets.zip(&mut matched).filter(|(_, slot)| slot.is_none());
        for (name, slot) in marker::unique_aliases(missing, |(target, _)| *target) {
            if let Some((listed, slot)) = slot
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

pub(super) struct Merged<'a> {
    pub(super) rows: Vec<Link>,
    pub(super) aliases: HashMap<&'a str, &'a str>,
    /// Prunes follow the original index. Additions follow the listing.
    pub(super) pruned: Vec<Link>,
    pub(super) added: Vec<Link>,
}

/// Keeps a matching row's original target and description, with the label
/// from the listing or the child's category. Parent rows get no notices.
pub(super) fn merge<'a>(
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
    } = match_links(links, expected.iter().map(|(target, _)| target.as_str()));
    let pages = displaced_pages(&held, files, stems);
    let mut rows = Vec::with_capacity(expected.len());
    let mut added = Vec::new();
    for ((target, base), link) in expected.iter().zip(matched) {
        let label = labels.get(target).unwrap_or(base).clone();
        if let Some(link) = link {
            let desc = if let Some(&name) = pages.get(target.as_str())
                && let Some(page) = held.remove(name)
            {
                // Prune the old asset row and give its stem to the page.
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
        let desc = if base == PARENT_LABEL {
            ""
        } else {
            wiki_format::PLACEHOLDER
        };
        let link = Link {
            target: target.clone(),
            label,
            desc: desc.to_owned(),
        };
        if base != PARENT_LABEL {
            added.push(link.clone());
        }
        rows.push(link);
    }
    let pruned = links
        .iter()
        .filter(|link| link.label != PARENT_LABEL && held.contains_key(link.target.as_str()))
        .cloned()
        .collect();
    Merged {
        rows,
        aliases,
        pruned,
        added,
    }
}

/// Finds pages now linked by stem that still have a full-name row.
///
/// When an asset disappears, the page beside it takes over its stem. Only
/// a pair of old rows confirms that change. A lone `a.md` row could have
/// belonged to `a.md.md`. Match full names independently because the two
/// rows can use different Unicode spellings.
fn displaced_pages<'a>(
    held: &HashMap<&'a str, &'a Link>,
    files: &[&'a RelativePath],
    stems: &[bool],
) -> HashMap<&'a str, &'a str> {
    let mut pages = HashMap::new();
    if held.keys().any(|target| target.ends_with(PAGE_SUFFIX)) {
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
    pages
}

/// Orders parent rows first, then categorized rows by category and name,
/// then other rows by label. Ties keep their input order.
pub(crate) fn sort_links(links: Vec<Link>) -> Vec<Link> {
    let mut parents = Vec::new();
    let mut categorized = Vec::new();
    let mut uncategorized = Vec::new();
    for link in links {
        if link.label == PARENT_LABEL {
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
