//! Index rows resolved against the names in a folder's listing.
//!
//! Only listed paths may be opened, even when a row's target has the same
//! Unicode normalization as a listed name.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::sync::LazyLock;

use wiki_format::IndexDelimiter;
use wiki_format::Link;
use wiki_pytext::path::PurePath;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

use crate::map::MapOptions;
use crate::marker;
use crate::name;
use crate::plan;
use crate::plan::PARENT_LABEL;
use crate::read;
use crate::relative::RelativePath;
use crate::walk;
use crate::walk::Folder;
use crate::walk::PAGE_SUFFIX;

/// A category in brackets, a space and the row's name.
pub static CATEGORY_LABEL: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"^\[([^\]]+)\] (.+)$", Flags::default())
        .expect("the gateway should compile the label of a category")
});

/// An index without its parent row.
#[derive(Debug)]
pub(super) struct Parsed {
    pub(super) warning: Option<IndexDelimiter>,
    pub(super) rows: Vec<Row>,
}

pub(super) fn parse(root: &Path, folder: &str, text: &str, entries: Option<&Folder>) -> Parsed {
    let mut targets = Targets::new(root, folder, entries);
    let files = targets
        .files
        .iter()
        .map(|(target, path)| (target.to_string(), path.to_string()));
    let folders = targets
        .children
        .values()
        .map(|path| (plan::folder_target(path), walk::index_path(path)));
    let (index, delimiter) = marker::parse_index(text, folders.chain(files), |path| {
        // Only a listed page can corroborate a disputed break. A child
        // we cannot read supplies no description.
        if !walk::is_page(path) {
            return String::new();
        }
        let Ok(page) = read::read_text(root, &RelativePath::walked(path.clone())) else {
            return String::new();
        };
        let Some(block) = wiki_format::parse_page(&page).0 else {
            return String::new();
        };
        block.desc().ok().flatten().unwrap_or_default().into_owned()
    });
    let warning = entries
        .is_some_and(|entries| {
            let has_children = !entries.folders.is_empty() || !entries.files.is_empty();
            marker::index_missing_marker(delimiter, has_children)
        })
        .then_some(delimiter);
    targets.resolve_aliases(&index.links);
    let rows = index
        .links
        .into_iter()
        .filter(|link| link.label != PARENT_LABEL)
        .map(|link| targets.row(root, link))
        .collect();
    Parsed { warning, rows }
}

/// Boxed strings keep each row compact. The category borrows from the label.
#[derive(Debug)]
pub(super) struct Row {
    pub(super) label: Box<str>,
    /// Bytes between the brackets, or zero for an uncategorized label.
    category_len: usize,
    pub(super) desc: Box<str>,
    pub(super) target: Target,
}

impl Row {
    /// The same filters apply when finding matching descendants and when
    /// deciding whether to display a row itself.
    pub(super) fn matches(&self, options: &MapOptions) -> bool {
        if let Target::File { page, .. } = &self.target
            && options
                .markdown
                .is_some_and(|markdown| markdown != page.is_some())
        {
            return false;
        }
        let category = if self.category_len == 0 {
            ""
        } else {
            &self.label[1..1 + self.category_len]
        };
        match options.category.as_deref() {
            None => true,
            Some([]) => category.is_empty(),
            Some(categories) => categories
                .iter()
                .any(|wanted| wanted.as_bytes() == category.as_bytes()),
        }
    }

    /// Repeated rows retain their labels but expand the subtree only once.
    pub(super) fn child_to_visit(&self) -> Option<&Child> {
        match &self.target {
            Target::Folder(Some(child)) if child.first => Some(child),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(super) enum Target {
    /// A folder label without a listed child is broken.
    Folder(Option<Child>),
    /// A broken link can still identify a Markdown page for filtering.
    File {
        page: Option<Box<str>>,
        broken: bool,
    },
}

#[derive(Debug)]
pub(super) struct Child {
    pub(super) path: Box<str>,
    pub(super) has_index: bool,
    first: bool,
}

/// Returns the category and name in a label such as `[store] db/`. An
/// uncategorized label has an empty category and keeps its full name.
pub(crate) fn parse_category(label: &str) -> (&str, &str) {
    match CATEGORY_LABEL.match_start(label) {
        Some(matched) => (
            matched
                .get(1)
                .expect("the label's category should be its first group"),
            matched
                .get(2)
                .expect("the label's name should be its second group"),
        ),
        None => ("", label),
    }
}

/// File targets and child folder names resolve to their listed spellings.
#[derive(Default)]
struct Targets<'a> {
    files: HashMap<Cow<'a, str>, Cow<'a, str>>,
    children: HashMap<Cow<'a, str>, &'a str>,
    seen: HashSet<&'a str>,
}

impl<'a> Targets<'a> {
    fn new(root: &Path, folder: &str, entries: Option<&'a Folder>) -> Self {
        let mut targets = Self {
            files: HashMap::with_capacity(entries.map_or(1, |entries| 1 + entries.files.len())),
            ..Self::default()
        };
        if !folder.is_empty() {
            let parent = PurePath::parent_of(folder);
            let parent = if parent == "." { "" } else { parent };
            targets.files.insert(
                Cow::Owned(plan::folder_target(parent)),
                Cow::Owned(walk::index_path(parent)),
            );
        }
        let Some(entries) = entries else {
            return targets;
        };
        targets.children.reserve(entries.folders.len());
        for child in &entries.folders {
            let path = child.as_str();
            targets.children.insert(Cow::Borrowed(path), path);
        }
        for file in &entries.files {
            let path = file.as_str();
            let target = if name::links_by_stem(root, file) {
                path.strip_suffix(PAGE_SUFFIX)
                    .expect("only Markdown files should link by stem")
            } else {
                path
            };
            targets
                .files
                .insert(Cow::Borrowed(target), Cow::Borrowed(path));
        }
        targets
    }

    /// Reserve all exact matches before accepting a different spelling, as
    /// update does. Only missing targets with possible Unicode aliases need
    /// the planner's second pass.
    fn resolve_aliases(&mut self, links: &[Link]) {
        let unicode = self
            .files
            .keys()
            .chain(self.children.keys())
            .any(|key| !key.is_ascii());
        if !links.iter().any(|link| {
            (unicode || !link.target.is_ascii())
                && !self.files.contains_key(link.target.as_str())
                && self.child(&link.target).is_none()
        }) {
            return;
        }
        let targets: Vec<_> = self
            .files
            .keys()
            .map(ToString::to_string)
            .chain(self.children.keys().map(|path| plan::folder_target(path)))
            .collect();
        let matches = plan::match_links(links, targets.iter().map(String::as_str));
        for (alias, listed) in matches.aliases {
            if let Some(file) = self.files.get(listed) {
                self.files
                    .insert(Cow::Owned(alias.to_owned()), file.clone());
            } else if let Some(child) = self.child(listed)
                && let Some(path) = child_path(alias)
            {
                self.children.insert(Cow::Owned(path.to_owned()), child);
            }
        }
    }

    fn child(&self, target: &str) -> Option<&'a str> {
        self.children.get(child_path(target)?).copied()
    }

    fn row(&mut self, root: &Path, link: Link) -> Row {
        let (category, name) = parse_category(&link.label);
        let category_len = category.len();
        let target = if name.ends_with('/') {
            Target::Folder(self.child(&link.target).map(|path| Child {
                path: path.into(),
                has_index: root.join(walk::index_path(path)).is_file(),
                first: self.seen.insert(path),
            }))
        } else {
            self.file(root, &link.target)
        };
        Row {
            label: link.label.into_boxed_str(),
            category_len,
            desc: link.desc.into_boxed_str(),
            target,
        }
    }

    fn file(&self, root: &Path, target: &str) -> Target {
        let index = self.child(target).map(walk::index_path);
        let linked = self
            .files
            .get(target)
            .map(AsRef::as_ref)
            .or(index.as_deref());
        let file = linked
            .or_else(|| {
                // An explicit .md link can outlive a stem collision. The
                // listed file still gives the broken row its type.
                let stem = target.strip_suffix(PAGE_SUFFIX)?;
                let path = self.files.get(stem)?.as_ref();
                (path == target).then_some(path)
            })
            // A file can disappear after the counts walk listed it.
            .filter(|path| fs::symlink_metadata(root.join(path)).is_ok_and(|meta| meta.is_file()));
        Target::File {
            page: file.filter(|path| walk::is_page(path)).map(Box::from),
            broken: index.is_none() && (linked.is_none() || file.is_none()),
        }
    }
}

fn child_path(target: &str) -> Option<&str> {
    target.strip_suffix(walk::index_stem())?.strip_suffix('/')
}
