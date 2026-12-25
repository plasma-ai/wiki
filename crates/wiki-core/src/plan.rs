//! The ordered edits and notices shared by `update`, `update --check` and `lint`.
//!
//! Each page and index can plan its own frontmatter independently. A second
//! parallel pass builds index rows from folder listings and [`ChildFields`].
//! An index may see only changes earlier in [`Position`] order. Lint sees
//! the entire plan.
//!
//! Workers return [`Staged`] records. [`Plan::new`] orders them and their
//! notices before any writes. Lint checks the texts in the workers, while
//! update keeps the versions it will need for writing and restamping.

use std::collections::HashMap;
use std::collections::HashSet;
use std::mem;

use wiki_format::ReadFieldError;
use wiki_format::RepairError;
use wiki_pytext::unicode;

use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::name::ReadRootNameError;
use crate::notice::Notice;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::settings::ValidateNameError;
use crate::walk::WalkError;

mod block;
mod index;
mod page;

pub(crate) use crate::plan::block::STAMP_ALIAS;
pub(crate) use crate::plan::block::UNADDRESSABLE;
pub(crate) use crate::plan::block::UNREPAIRABLE;
pub use crate::plan::index::IndexDraft;
pub use crate::plan::index::IndexStage;
pub use crate::plan::index::IndexView;
pub(crate) use crate::plan::index::PARENT_LABEL;
pub(crate) use crate::plan::index::disk_fields;
pub(crate) use crate::plan::index::expected_targets;
pub(crate) use crate::plan::index::file_label;
pub use crate::plan::index::finish;
pub(crate) use crate::plan::index::folder_target;
pub use crate::plan::index::judge;
pub(crate) use crate::plan::index::match_links;
pub use crate::plan::index::plan;
pub use crate::plan::index::plan_unwritten_root;
pub(crate) use crate::plan::index::row_page;
pub(crate) use crate::plan::index::sort_links;
pub(crate) use crate::plan::index::stage_checked_index_rows;
pub use crate::plan::index::stage_index_blocks;
pub use crate::plan::index::stage_index_rows;
pub use crate::plan::page::PagePlan;
pub use crate::plan::page::PageStage;
pub use crate::plan::page::PlanPageError;
pub(crate) use crate::plan::page::has_opening_fence;
pub use crate::plan::page::plan_page;
pub(crate) use crate::plan::page::stage_checked_pages;
pub use crate::plan::page::stage_pages;

/// The files, proposed edits and notices of one run.
#[derive(Debug)]
pub struct Plan {
    now: String,
    files: Vec<Planned>,
    notices: Vec<Notice>,
}

impl Plan {
    /// Orders the staged files and their notices under one timestamp.
    ///
    /// Files may arrive in any order. Each must have a unique [`Position`]
    /// so later edits can find it.
    ///
    /// # Panics
    ///
    /// Panics in debug builds if two files share a position.
    pub fn new(now: String, mut files: Vec<Staged>) -> Self {
        files.sort_by_key(|file| file.position);
        debug_assert!(
            files.is_sorted_by(|left, right| left.position < right.position),
            "each file of a plan should have a position of its own"
        );
        let mut notices = Vec::new();
        let files = files
            .into_iter()
            .map(|file| {
                notices.extend(file.notices);
                Planned {
                    position: file.position,
                    path: file.path,
                    conflicted: file.conflicted,
                    kept: file.kept,
                }
            })
            .collect();
        Self {
            now,
            files,
            notices,
        }
    }

    /// Returns the timestamp shared by planning and writing.
    pub fn now(&self) -> &str {
        &self.now
    }

    /// Returns every file read or proposed for creation, in plan order.
    pub fn files(&self) -> impl Iterator<Item = (Position, &RelativePath)> {
        self.files.iter().map(|file| (file.position, &file.path))
    }

    /// Returns the texts retained at `position`, if any.
    pub fn kept(&self, position: Position) -> Option<&Kept> {
        let index = self.find(position)?;
        self.files[index].kept.as_ref()
    }

    /// Returns the retained texts so a later step can revise the proposal.
    pub fn kept_mut(&mut self, position: Position) -> Option<&mut Kept> {
        let index = self.find(position)?;
        self.files[index].kept.as_mut()
    }

    /// Returns the files `update --check` reports, in write order.
    ///
    /// A lint plan retains no changes for writing.
    pub fn changes(&self) -> impl Iterator<Item = (&RelativePath, &Kept)> {
        self.files.iter().filter_map(|file| {
            let kept = file.kept.as_ref()?;
            kept.changes().then_some((&file.path, kept))
        })
    }

    /// Returns paths with conflict markers outside `no-lint` regions, in
    /// plan order. The writer sorts these by code point for its refusal.
    pub fn conflicted(&self) -> impl Iterator<Item = &RelativePath> {
        self.files
            .iter()
            .filter(|file| file.conflicted)
            .map(|file| &file.path)
    }

    /// Returns the ordered notices of the plan.
    pub fn notices(&self) -> &[Notice] {
        &self.notices
    }

    /// Moves the notices into the command result while retaining the files.
    pub(crate) fn take_notices(&mut self) -> Vec<Notice> {
        mem::take(&mut self.notices)
    }

    /// Appends a notice from a later step.
    pub fn emit(&mut self, notice: Notice) {
        self.notices.push(notice);
    }

    fn find(&self, position: Position) -> Option<usize> {
        self.files
            .binary_search_by_key(&position, |file| file.position)
            .ok()
    }
}

/// A staged file after its notices have moved into the plan.
#[derive(Debug)]
struct Planned {
    position: Position,
    path: RelativePath,
    conflicted: bool,
    kept: Option<Kept>,
}

/// The order in which files become visible to indexes, report notices and
/// receive writes. All pages precede all indexes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Position {
    /// A Markdown page in walk order, numbered from zero.
    Page(usize),
    /// An index in reverse folder order, numbered from zero. Children
    /// precede their parents.
    Index(usize),
}

/// A worker's result for one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    /// The file's position in plan order.
    pub position: Position,
    /// The path relative to the wiki root, as spelled by the walk.
    pub path: RelativePath,
    /// Whether the original contains a conflict marker outside `no-lint`.
    pub conflicted: bool,
    /// The texts needed after planning, if any.
    pub kept: Option<Kept>,
    /// The file's notices in emission order.
    pub notices: Vec<Notice>,
}

/// A file as read during planning or the check before writing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The text with line endings normalized to `\n`, or `None` for a
    /// missing file.
    pub text: Option<String>,
    /// Whether the original bytes contained a carriage return.
    pub crlf: bool,
}

/// Which texts to retain after the worker finishes.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Retain<'a> {
    /// Update needs changes and files listed by Git, even on a dry run.
    ForUpdate(&'a Listed),
    /// Lint takes the diff while the worker still holds both texts.
    Nothing,
}

/// The versions of one file needed after planning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    texts: Texts,
    crlf: bool,
}

impl Kept {
    /// Retains the texts needed to write a change or check a Git edit.
    ///
    /// A rewrite needs the original for the concurrent edit check and the
    /// proposal for writing. Normalizing line endings or checking a file
    /// listed by `git status` needs only the original. Other files retain
    /// nothing.
    pub fn admit(source: Source, planned: String, listed: bool) -> Option<Self> {
        let kept = Self {
            texts: Texts::new(source.text, planned),
            crlf: source.crlf,
        };
        (listed || kept.changes()).then_some(kept)
    }

    /// Returns the original text, or `None` for a new index.
    pub fn baseline(&self) -> Option<&str> {
        match &self.texts {
            Texts::Same(read) => Some(read),
            Texts::Rewritten { read, .. } => read.as_deref(),
        }
    }

    /// Returns the proposed text before the writer refreshes `updated`.
    pub fn text(&self) -> &str {
        match &self.texts {
            Texts::Same(read) => read,
            Texts::Rewritten { planned, .. } => planned,
        }
    }

    /// Returns whether the proposed text differs after normalizing line endings.
    pub fn is_rewritten(&self) -> bool {
        matches!(self.texts, Texts::Rewritten { .. })
    }

    /// Returns whether the original bytes contained a carriage return.
    pub fn crlf(&self) -> bool {
        self.crlf
    }

    /// Returns whether a write changes the text or its line endings.
    pub fn changes(&self) -> bool {
        self.is_rewritten() || self.crlf
    }

    /// Replaces the proposed text while preserving the original for the
    /// check before writing.
    pub fn stage(&mut self, text: String) {
        let read = match &mut self.texts {
            Texts::Same(read) => Some(mem::take(read)),
            Texts::Rewritten { read, .. } => read.take(),
        };
        self.texts = Texts::new(read, text);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Texts {
    Same(String),
    Rewritten {
        read: Option<String>,
        planned: String,
    },
}

impl Texts {
    fn new(read: Option<String>, planned: String) -> Self {
        match read {
            Some(read) if read == planned => Self::Same(read),
            read => Self::Rewritten { read, planned },
        }
    }
}

/// Paths reported by `git status` as changed from HEAD.
///
/// Git and the walk may spell the same name with different Unicode
/// compositions. NFC matching may retain extra files, which the edit
/// check disambiguates later.
#[derive(Debug, Clone, Default)]
pub struct Listed {
    names: HashSet<String>,
}

impl Listed {
    /// Collects Git's paths relative to the wiki root.
    pub fn new<'n>(names: impl IntoIterator<Item = &'n str>) -> Self {
        Self {
            names: names
                .into_iter()
                .map(|name| unicode::nfc(name).into_owned())
                .collect(),
        }
    }

    /// Returns whether Git lists `file` under an equivalent spelling.
    pub fn holds(&self, file: &RelativePath) -> bool {
        self.names.contains(unicode::nfc(file.as_str()).as_ref())
    }
}

/// The fields a child contributes to an index row.
///
/// Each field carries its own error. A failed read matters only if an
/// index or lint check actually consults that field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildFields {
    /// The category for the row label after stamping.
    pub category: Result<String, ReadChildError>,
    /// The description for the row after stamping.
    pub desc: Result<Option<String>, ReadChildError>,
    /// The proposed description before stamping. Lint uses this to
    /// distinguish an authored description from a placeholder.
    pub planned_desc: Result<Option<String>, ReadFieldError>,
}

/// A failure to read the value a child would contribute after writing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadChildError {
    /// The block could not be stamped.
    #[error(transparent)]
    Stamp(#[from] RepairError),
    /// The field could not be read.
    #[error(transparent)]
    Field(#[from] ReadFieldError),
}

/// A lookup of planned fields by the exact path spelling used by the walk.
///
/// A different spelling falls back to reading from disk, even if the
/// filesystem resolves both names to the same file.
#[derive(Debug, Default)]
pub struct Children<'a> {
    files: HashMap<&'a RelativePath, (Position, &'a ChildFields)>,
}

impl<'a> Children<'a> {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            files: HashMap::with_capacity(capacity),
        }
    }

    /// Records the fields and planning position of a child.
    pub fn insert(&mut self, path: &'a RelativePath, position: Position, fields: &'a ChildFields) {
        self.files.insert(path, (position, fields));
    }

    /// Returns only fields planned strictly before the reading index.
    pub fn seen_from(&self, reader: Position, file: &RelativePath) -> Option<&'a ChildFields> {
        let &(position, fields) = self.files.get(file)?;
        (position < reader).then_some(fields)
    }

    /// Returns the fields for lint, which sees the whole plan.
    pub fn get(&self, file: &RelativePath) -> Option<&'a ChildFields> {
        self.files.get(file).map(|&(_, fields)| fields)
    }
}

/// A failure during planning.
#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    /// A file could not be read as text.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// A page could not be planned.
    #[error(transparent)]
    Page(#[from] PlanPageError),
    /// A field in an index or one of its children has no key line.
    #[error(transparent)]
    Index(PlanPageError),
    /// The root index supplies no name and the folder name is not UTF-8.
    #[error(transparent)]
    RootName(ReadRootNameError),
    /// The naming policy could not evaluate an entry.
    #[error(transparent)]
    Name(#[from] ValidateNameError),
    /// The exclude settings or a Git failure prevented checking why a
    /// row was pruned.
    #[error(transparent)]
    Walk(WalkError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(PlanError, WalkError, Walk);
