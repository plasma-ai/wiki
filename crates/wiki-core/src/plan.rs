//! The plan of a run: what `update` would write, as one value that
//! `update --check`, `lint` and the writer all read, v1's `_plan` with its
//! overlay, its baseline and its notices.
//!
//! v1 keeps the text it read of every file, and the text it would write to
//! every file, until the run ends. The engine drops a file's texts once the
//! stage that reads them is done with the file, but for the files a later
//! step reads: a file that changes, whose two texts the writer compares and
//! writes, and a file `git status` lists, whose text the check of a file
//! edited since its stamp reads. [`Kept::admit`] is that rule, and the one
//! way to keep a text, so the texts a run holds follow the files that
//! change, not the wiki. Whatever else reads a file's text is done by the
//! stage that holds it: the plan itself, the scan for conflict markers, the
//! checks of `lint` and the diff they report.
//!
//! The plan is made in two parallel stages and one pass. Stage A plans every
//! page whole, and the frontmatter block of every index. Stage B builds the
//! rows of every index and renders it. v1 plans the pages and then the
//! indexes, each folder after the folders below it, because an index reads
//! the blocks of the files in its folder and of the indexes one level down.
//! Two stages give the same texts, since that is all one file's plan reads
//! of another: the block of its planned text, never its rows or its content,
//! and no file's block turns on another file. An index's own text lives from
//! stage A to stage B, where its rows are read.
//!
//! What an index reads of another file is a [`ChildFields`], which stage A
//! makes for every file and [`Children`] hands to stage B. v1 sees a planned
//! text only once it is planned, so an index sees the files that come before
//! it in v1's order, which is the order of [`Position`], and reads any other
//! from the disk.
//!
//! A worker of a stage returns a [`Staged`] and prints nothing. The pass
//! that follows takes the answers in v1's order: [`Plan::new`] puts the
//! files in that order whatever order they arrive in, and joins their
//! notices in it.

use std::collections::HashMap;
use std::collections::HashSet;
use std::mem;

use wiki_format::ReadFieldError;
use wiki_format::RepairError;
use wiki_pytext::unicode;

use crate::context::Interrupted;
use crate::name::ReadRootNameError;
use crate::notice::Notice;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::settings::ValidateNameError;
use crate::walk::WalkError;

mod index;
mod page;

pub use crate::plan::index::IndexDraft;
pub use crate::plan::index::IndexStage;
pub use crate::plan::index::IndexView;
pub(crate) use crate::plan::index::disk_fields;
pub(crate) use crate::plan::index::expected_links;
pub use crate::plan::index::finish;
pub use crate::plan::index::judge;
pub use crate::plan::index::plan;
pub use crate::plan::index::plan_unwritten_root;
pub(crate) use crate::plan::index::row_page;
pub(crate) use crate::plan::index::sort_links;
pub(crate) use crate::plan::index::stage_checked_index_rows;
pub use crate::plan::index::stage_index_blocks;
pub use crate::plan::index::stage_index_rows;
pub(crate) use crate::plan::page::NONMAPPING;
pub use crate::plan::page::PagePlan;
pub use crate::plan::page::PageStage;
pub use crate::plan::page::PlanPageError;
pub(crate) use crate::plan::page::UNADDRESSABLE;
pub(crate) use crate::plan::page::UNREPAIRABLE;
pub use crate::plan::page::plan_page;
pub(crate) use crate::plan::page::stage_checked_pages;
pub use crate::plan::page::stage_pages;

/// What a run would write: the files it planned, in v1's order, the texts
/// it keeps of them, and the notices of the plan.
///
/// A plan is made once and read by every step after it. `update --check`
/// reports [`Self::changes`], `lint` reports what its checks found beside
/// the same texts, and the writer writes them, each file under the stamp
/// the plan was made with.
#[derive(Debug)]
pub struct Plan {
    /// The stamp of the run, as v1's `now`.
    now: String,
    /// The files the plan read or would create, by their position.
    files: Vec<Planned>,
    /// The notices of the plan, in the order v1 emits them.
    notices: Vec<Notice>,
}

/// One file of a plan, without its notices.
#[derive(Debug)]
struct Planned {
    /// Where the file stands in v1's order.
    position: Position,
    /// The file, relative to the wiki's root.
    path: RelativePath,
    /// Whether the text read holds a conflict marker.
    conflicted: bool,
    /// The texts the plan keeps of the file.
    kept: Option<Kept>,
}

impl Plan {
    /// Makes the plan of a run stamped `now` from what the stages found of
    /// each file.
    ///
    /// The files are put in v1's order, the order of their positions,
    /// whatever order `files` gives them in, and their notices are joined in
    /// that order: every page's, then every index's, deepest folder first. A
    /// page that is gone since the walk has no entry. Each file has a
    /// position of its own, since [`Self::kept`] finds a file by it.
    ///
    /// # Panics
    ///
    /// In a debug build, panics where two files of `files` share a position.
    pub fn new(now: String, mut files: Vec<Staged>) -> Self {
        files.sort_by_key(|file| file.position);
        debug_assert!(
            files
                .windows(2)
                .all(|pair| pair[0].position < pair[1].position),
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

    /// Returns the stamp the plan was made with, which every text it
    /// seeded holds and every write of it carries.
    pub fn now(&self) -> &str {
        &self.now
    }

    /// Returns each file the plan read or would create, with its position,
    /// in v1's order: the keys of v1's baseline.
    pub fn files(&self) -> impl Iterator<Item = (Position, &RelativePath)> {
        self.files.iter().map(|file| (file.position, &file.path))
    }

    /// Returns the texts the plan keeps of the file at `position`, or `None`
    /// where it keeps none or holds no such file.
    pub fn kept(&self, position: Position) -> Option<&Kept> {
        let found = self.find(position)?;
        self.files[found].kept.as_ref()
    }

    /// Returns the texts the plan keeps of the file at `position`, to stage
    /// another text for it.
    pub fn kept_mut(&mut self, position: Position) -> Option<&mut Kept> {
        let found = self.find(position)?;
        self.files[found].kept.as_mut()
    }

    /// Returns each file a write would change, with its texts, in v1's
    /// order: the files `update --check` reports and `update` writes.
    pub fn changes(&self) -> impl Iterator<Item = (&RelativePath, &Kept)> {
        self.files.iter().filter_map(|file| {
            let kept = file.kept.as_ref()?;
            kept.changes().then_some((&file.path, kept))
        })
    }

    /// Returns each file whose text holds a merge conflict marker outside a
    /// `no-lint` region, in the plan's order. `update` refuses to write over
    /// one, and v1's refusal names the files sorted by code point, so its
    /// caller sorts them.
    pub fn conflicted(&self) -> impl Iterator<Item = &RelativePath> {
        self.files
            .iter()
            .filter(|file| file.conflicted)
            .map(|file| &file.path)
    }

    /// Returns the notices of the plan, in the order v1 emits them.
    pub fn notices(&self) -> &[Notice] {
        &self.notices
    }

    /// Adds a notice after the notices the plan holds, as a step that reads
    /// the plan emits one of its own.
    pub fn emit(&mut self, notice: Notice) {
        self.notices.push(notice);
    }

    /// Returns where in `files` the file at `position` is.
    fn find(&self, position: Position) -> Option<usize> {
        self.files
            .binary_search_by_key(&position, |file| file.position)
            .ok()
    }
}

/// Where a file stands in the order v1 plans, reports and writes its files:
/// every page, then every index.
///
/// The order of the positions is that order, so it is also the order in
/// which v1 stages a planned text for the plans after it to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Position {
    /// A page, by its place among the pages of the walk: the pages of each
    /// folder in the order the walk lists them, folder by folder in the
    /// walk's order.
    Page(usize),
    /// An index, by the place of its folder among the folders of the walk,
    /// counted from the last: every folder comes after the folders below
    /// it.
    Index(usize),
}

/// What a stage hands on of one file once its worker returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    /// Where the file stands in v1's order.
    pub position: Position,
    /// The file, relative to the wiki's root, as the walk spells it.
    pub path: RelativePath,
    /// Whether the text read holds a merge conflict marker outside a
    /// `no-lint` region.
    pub conflicted: bool,
    /// The texts of the file a later step reads, where one does.
    pub kept: Option<Kept>,
    /// The notices of the file's plan, in the order v1 emits them.
    pub notices: Vec<Notice>,
}

/// What a stage read of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The text of the file, with every line end read as `\n`, or `None`
    /// for an index that is not there.
    pub text: Option<String>,
    /// Whether the bytes of the file hold a carriage return, which a read
    /// as text does not show.
    pub crlf: bool,
}

/// The texts a plan keeps of one file past the stage that read it.
///
/// A value exists only for a file a later step reads, since
/// [`Self::admit`] alone makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// The text read and the text to write.
    texts: Texts,
    /// Whether the bytes read hold a carriage return.
    crlf: bool,
}

/// The text a plan read of a file and the text it would write to it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Texts {
    /// One text: the plan writes the file as it read it.
    Same(String),
    /// Two texts.
    Rewritten {
        /// The text read, or `None` for an index that is not there.
        read: Option<String>,
        /// The text to write.
        planned: String,
    },
}

impl Kept {
    /// Returns what a plan keeps of a file it read as `source` and would
    /// write as `planned`, or `None` for a file no later step reads.
    ///
    /// A file that changes keeps both texts: the writer compares the text
    /// read with the file as it then stands, and writes the other. A file
    /// changes where its planned text is not the text read, and where its
    /// bytes hold a carriage return, which the write takes out. A file
    /// that `git status` lists (`listed`) keeps the text read, for the
    /// check of a file edited since its stamp. Any other file keeps
    /// nothing.
    pub fn admit(source: Source, planned: String, listed: bool) -> Option<Self> {
        let Source { text, crlf } = source;
        match text {
            Some(read) if read == planned => (crlf || listed).then_some(Self {
                texts: Texts::Same(read),
                crlf,
            }),
            read => Some(Self {
                texts: Texts::Rewritten { read, planned },
                crlf,
            }),
        }
    }

    /// Returns the text the plan read of the file, v1's baseline, or `None`
    /// for an index that is not there.
    pub fn baseline(&self) -> Option<&str> {
        match &self.texts {
            Texts::Same(read) => Some(read),
            Texts::Rewritten { read, .. } => read.as_deref(),
        }
    }

    /// Returns the text a write gives the file, v1's overlay entry: the
    /// planned text, with the stamp the file was read with.
    pub fn text(&self) -> &str {
        match &self.texts {
            Texts::Same(read) => read,
            Texts::Rewritten { planned, .. } => planned,
        }
    }

    /// Returns whether a write gives the file another text than the one
    /// read, which is where the writer stamps it again.
    pub fn is_rewritten(&self) -> bool {
        matches!(self.texts, Texts::Rewritten { .. })
    }

    /// Returns whether the bytes the plan read hold a carriage return.
    pub fn crlf(&self) -> bool {
        self.crlf
    }

    /// Returns whether a write changes the file: it is rewritten, or its
    /// line ends are.
    pub fn changes(&self) -> bool {
        self.is_rewritten() || self.crlf
    }

    /// Stages `text` as the text a write gives the file, in place of the
    /// one the plan made, as the restamp of a file edited since its stamp
    /// does.
    pub fn stage(&mut self, text: String) {
        let read = match mem::replace(&mut self.texts, Texts::Same(String::new())) {
            Texts::Same(read) => Some(read),
            Texts::Rewritten { read, .. } => read,
        };
        self.texts = match read {
            Some(read) if read == text => Texts::Same(read),
            read => Texts::Rewritten {
                read,
                planned: text,
            },
        };
    }
}

/// The files `git status` lists as changed from HEAD, as a stage asks about
/// them before it drops a text.
///
/// A file is found by its name composed to NFC, as git may spell one the
/// walk read decomposed. That finds every file v1's check finds, and may
/// find one more, whose text is then kept and never read.
#[derive(Debug, Clone, Default)]
pub struct Listed {
    /// The names git listed, relative to the wiki's root, composed to NFC.
    names: HashSet<String>,
}

impl Listed {
    /// Returns the listing of `names`, each relative to the wiki's root, as
    /// git spells it.
    pub fn new<'n>(names: impl IntoIterator<Item = &'n str>) -> Self {
        Self {
            names: names
                .into_iter()
                .map(|name| unicode::nfc(name).into_owned())
                .collect(),
        }
    }

    /// Returns whether git lists `file`.
    pub fn holds(&self, file: &RelativePath) -> bool {
        self.names.contains(unicode::nfc(file.as_str()).as_ref())
    }
}

/// What the index of a folder reads of a file whose row it holds: three
/// fields of the block of the file's planned text.
///
/// Stage A reads them for every file while it holds the block, so no block
/// outlives its file's worker. A read that fails where v1 raises is kept as
/// its error: v1 raises it in the plan of the index that reads the field,
/// and of no index where none does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildFields {
    /// The category, which the label of the row opens with, read from the
    /// block as a write leaves it.
    pub category: Result<String, ReadChildError>,
    /// The desc, which the row takes for its own, read from the block as a
    /// write leaves it; `None` where the block holds none.
    pub desc: Result<Option<String>, ReadChildError>,
    /// The desc of the planned block as it stands, which `lint` reads to
    /// tell whether the row's desc is an authored one.
    pub planned_desc: Result<Option<String>, ReadFieldError>,
}

/// Why a field of a file's block, as a write leaves the block, cannot be
/// read, where v1 raises.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadChildError {
    /// The stamp a write gives the block cannot be written.
    #[error(transparent)]
    Stamp(#[from] RepairError),
    /// The field cannot be read.
    #[error(transparent)]
    Field(#[from] ReadFieldError),
}

/// What stage A read of each file for the index that holds its row, as
/// stage B asks for it.
///
/// A file is found under the path the walk spells it by, as v1 finds a
/// planned text. A path spelled otherwise is not found, though the file
/// system may take it for the same file, and its reader reads the file
/// from the disk, as v1 does.
#[derive(Debug, Default)]
pub struct Children {
    /// Each file's position and fields, by its path.
    files: HashMap<RelativePath, (Position, ChildFields)>,
}

impl Children {
    /// Adds the fields of the file at `path`, which stands at `position`.
    pub fn insert(&mut self, path: RelativePath, position: Position, fields: ChildFields) {
        self.files.insert(path, (position, fields));
    }

    /// Returns the fields of `file` as the plan of the index at `reader`
    /// sees them: those of a file v1 plans before that index, and `None`
    /// for any other, whose planned text v1 has not staged by then.
    pub fn seen_from(&self, reader: Position, file: &RelativePath) -> Option<&ChildFields> {
        let (position, fields) = self.files.get(file)?;
        (*position < reader).then_some(fields)
    }

    /// Returns the fields of `file` as a reader of the whole plan sees
    /// them, as `lint` does.
    pub fn get(&self, file: &RelativePath) -> Option<&ChildFields> {
        self.files.get(file).map(|(_, fields)| fields)
    }
}

/// Borrowed counterpart of [`Children`] used during stage B so index workers
/// read stage-A [`ChildFields`] directly without cloning every path and field
/// bundle.
#[derive(Debug, Default)]
pub struct BorrowedChildren<'a> {
    files: HashMap<&'a RelativePath, (Position, &'a ChildFields)>,
}

impl<'a> BorrowedChildren<'a> {
    /// Creates an empty lookup pre-sized for `capacity` entries.
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            files: HashMap::with_capacity(capacity),
        }
    }

    /// Inserts a borrowed reference to the file at `path` and its fields.
    pub(crate) fn insert(
        &mut self,
        path: &'a RelativePath,
        position: Position,
        fields: &'a ChildFields,
    ) {
        self.files.insert(path, (position, fields));
    }

    /// Returns the fields of `file` as seen by an index at `reader`.
    pub fn seen_from(&self, reader: Position, file: &RelativePath) -> Option<&'a ChildFields> {
        let &(position, fields) = self.files.get(file)?;
        (position < reader).then_some(fields)
    }

    /// Returns the fields of `file` across the whole plan.
    pub fn get(&self, file: &RelativePath) -> Option<&'a ChildFields> {
        self.files.get(file).map(|&(_, fields)| fields)
    }
}

/// The failure of a stage of the plan, where v1's `_plan` raises.
#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    /// A file the plan reads cannot be read as text.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The plan of a page failed.
    #[error(transparent)]
    Page(#[from] PlanPageError),
    /// The plan of an index met a field whose first line holds no colon, in
    /// its own block or in a block of a file it reads, where v1 raises
    /// `IndexError`.
    #[error(transparent)]
    Index(PlanPageError),
    /// The root's index gives no name, and the name of the root's folder is
    /// not UTF-8.
    #[error(transparent)]
    RootName(ReadRootNameError),
    /// The naming policy cannot judge the name of an entry.
    #[error(transparent)]
    Name(#[from] ValidateNameError),
    /// The cause of a pruned row cannot be asked: the exclude block fails its
    /// check, or git cannot be run.
    #[error(transparent)]
    Walk(WalkError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for PlanError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}
