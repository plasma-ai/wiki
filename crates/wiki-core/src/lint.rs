//! What `lint` reports of a wiki: its issues, each as v1's `Issue`, and
//! what the checks of one file read.
//!
//! The check of one file is made of parts, v1's helpers, each taking what
//! it reads of a [`CheckedFile`], of the caller's mask of its text or of
//! the wiki's settings. The check that composes them, [`Checks`], returns
//! the file's [`Findings`]: its issues in the order v1 emits them, what it
//! noticed, and the failure that ended it, where one did.
//! The check runs in the stage of the plan that holds the file's text, a
//! page's in the stage that plans the page and an index's in the stage
//! that builds its rows, so `lint` reads no file a second time, and it
//! reads the block the planner read, so it composes no text again.
//! A wiki's fence, the host's or a guest's, is drawn once a run, and v1
//! notices one git cannot draw at the first file that asks it, so a check
//! keeps what it noticed as a [`Noticed`](crate::link::Noticed), which
//! [`pass`] places in v1's order of files. A fence is keyed by its wiki,
//! as v1 holds one wiki for the host and one for each guest folder; a
//! guest whose settings fail fails each file that needs it, so the first
//! in v1's order ends the run.
//! The command line renders the issues: an engine operation prints nothing.

use wiki_format::Frontmatter;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;

use crate::relative::RelativePath;

mod check;
mod driver;
mod file;
mod links;

pub use crate::lint::check::Checks;
pub use crate::lint::check::Findings;
pub use crate::lint::check::FolderFindings;
pub use crate::lint::driver::LintError;
pub use crate::lint::driver::check_folders;
pub use crate::lint::driver::check_pages;
pub use crate::lint::driver::lint;
pub use crate::lint::driver::pass;
pub use crate::lint::file::CheckFileError;
pub use crate::lint::file::diff;
pub use crate::lint::file::lint_block;
pub use crate::lint::file::lint_content_controls;
pub use crate::lint::file::lint_link_desc;
pub use crate::lint::file::lint_regions;
pub use crate::lint::file::lint_unrepairable;
pub use crate::lint::file::lint_wrap_mangles;
pub use crate::lint::links::CheckedLinks;
pub use crate::lint::links::LinkCheck;
pub use crate::lint::links::WIKILINK;
pub(crate) use crate::lint::links::link_prose;
pub(crate) use crate::lint::links::wikilink_parts;

/// One issue of `lint`: the line v1 prints for it, with its kind and the
/// fields a reader of `lint --json` branches on.
///
/// The file or folder at fault is always the first field, `path`, and the
/// others follow in the order v1 gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// The kind.
    kind: IssueKind,
    /// The file or folder at fault, as v1 names it.
    path: String,
    /// The fields after the path, by their names, in v1's order.
    fields: Vec<(&'static str, IssueValue)>,
    /// The line v1 prints.
    text: String,
}

impl Issue {
    /// Returns the issue of kind `kind` on `path`, which `lint` prints as
    /// `text`.
    pub fn new(kind: IssueKind, path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind,
            path: path.into(),
            fields: Vec::new(),
            text: text.into(),
        }
    }

    /// Returns the issue with the field `name` after the fields it holds.
    ///
    /// A field takes none of the names a row holds besides the fields
    /// (`severity`, `kind`, `path` and `text`), as no field of v1's does.
    #[must_use]
    pub fn with(mut self, name: &'static str, value: impl Into<IssueValue>) -> Self {
        self.fields.push((name, value.into()));
        self
    }

    /// Returns the kind of the issue.
    pub fn kind(&self) -> IssueKind {
        self.kind
    }

    /// Returns the file or folder at fault, as v1 names it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns the fields after the path, by their names, in v1's order.
    pub fn fields(&self) -> &[(&'static str, IssueValue)] {
        &self.fields
    }

    /// Returns the line `lint` prints for the issue.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the row `lint --json` writes for the issue: its severity and
    /// its kind, its path and its other fields in order, and its line as
    /// `text`.
    pub fn row(&self) -> Value {
        let mut row = vec![
            ("severity".to_owned(), Value::Str("issue".to_owned())),
            ("kind".to_owned(), Value::Str(self.kind.name().to_owned())),
            ("path".to_owned(), Value::Str(self.path.clone())),
        ];
        row.extend(self.fields.iter().map(|(name, value)| {
            let value = match value {
                IssueValue::Text(text) => Value::Str(text.clone()),
                IssueValue::Number(number) => Value::Int(Int::from(*number)),
                IssueValue::Texts(texts) => {
                    Value::List(texts.iter().cloned().map(Value::Str).collect())
                }
            };
            ((*name).to_owned(), value)
        }));
        row.push(("text".to_owned(), Value::Str(self.text.clone())));
        Value::Dict(row)
    }
}

/// What a field of an issue holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueValue {
    /// A text.
    Text(String),
    /// A number, such as a line of the file.
    Number(usize),
    /// A list of texts.
    Texts(Vec<String>),
}

impl From<&str> for IssueValue {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for IssueValue {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<usize> for IssueValue {
    fn from(number: usize) -> Self {
        Self::Number(number)
    }
}

impl From<Vec<String>> for IssueValue {
    fn from(texts: Vec<String>) -> Self {
        Self::Texts(texts)
    }
}

/// The kind of an issue, each of v1's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssueKind {
    /// A link whose absolute target lands inside the wiki.
    AbsoluteLink,
    /// A page with no frontmatter, which `update` will adopt.
    BarePage,
    /// An index row whose target is gone.
    BrokenLink,
    /// A merge conflict marker.
    ConflictMarkers,
    /// A control character in a double-quoted text field.
    ControlCharacter,
    /// A link that names a folder, not the folder's index.
    DirectoryLink,
    /// A wikilink a formatter escaped.
    EscapedWikilinks,
    /// An index row whose target an exclude pattern takes out.
    ExcludedLinkTarget,
    /// An index row whose target the repository ignores.
    GitignoredLinkTarget,
    /// A line break inside a hyphenated word.
    HyphenDangle,
    /// A folder whose name the naming policy refuses.
    InvalidFolderName,
    /// A page whose name the naming policy refuses.
    InvalidPageName,
    /// A wiki whose `name:` the naming policy refuses.
    InvalidWikiName,
    /// A block a strict YAML reader rejects.
    InvalidYaml,
    /// A stale link, under `lint.strict`.
    LinkStale,
    /// A block the planner keeps as it is written.
    MalformedFrontmatter,
    /// A hint line the merge driver left for a hand resolution.
    MergeHint,
    /// An index with no `***` delimiter.
    MissingDelimiter,
    /// A folder with no index.
    MissingIndex,
    /// A desc that does not end in a period.
    MissingPeriod,
    /// A file with no authored title, under `titles.required`.
    MissingTitle,
    /// A folder that declares a wiki of its own.
    NestedWikiRoot,
    /// A text field that holds a mapping or a list.
    NonscalarField,
    /// A link that leaves the wiki outside every `links.external` folder.
    OutsideLink,
    /// A `no-lint` marker that opens or closes no region.
    RegionMarker,
    /// A link whose `.` or `..` segment lands inside the wiki.
    RelativeLink,
    /// A file `update` would rewrite.
    RequiresUpdate,
    /// A page a folder of its name hides.
    ShadowedPage,
    /// An index row whose target is a symlink.
    SymlinkLinkTarget,
    /// An index with no closed frontmatter.
    TruncatedIndex,
    /// A key of the settings file that no setting has.
    UnknownSettingsKey,
    /// A stamp the timestamp format does not read.
    UnparseableStamp,
    /// A line that opens with a list marker in the middle of a sentence.
    WrappedMarker,
}

impl IssueKind {
    /// Every kind, in the order of their names.
    pub const ALL: [Self; 33] = [
        Self::AbsoluteLink,
        Self::BarePage,
        Self::BrokenLink,
        Self::ConflictMarkers,
        Self::ControlCharacter,
        Self::DirectoryLink,
        Self::EscapedWikilinks,
        Self::ExcludedLinkTarget,
        Self::GitignoredLinkTarget,
        Self::HyphenDangle,
        Self::InvalidFolderName,
        Self::InvalidPageName,
        Self::InvalidWikiName,
        Self::InvalidYaml,
        Self::LinkStale,
        Self::MalformedFrontmatter,
        Self::MergeHint,
        Self::MissingDelimiter,
        Self::MissingIndex,
        Self::MissingPeriod,
        Self::MissingTitle,
        Self::NestedWikiRoot,
        Self::NonscalarField,
        Self::OutsideLink,
        Self::RegionMarker,
        Self::RelativeLink,
        Self::RequiresUpdate,
        Self::ShadowedPage,
        Self::SymlinkLinkTarget,
        Self::TruncatedIndex,
        Self::UnknownSettingsKey,
        Self::UnparseableStamp,
        Self::WrappedMarker,
    ];

    /// Returns the name of the kind, as `lint --json` writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::AbsoluteLink => "absolute_link",
            Self::BarePage => "bare_page",
            Self::BrokenLink => "broken_link",
            Self::ConflictMarkers => "conflict_markers",
            Self::ControlCharacter => "control_character",
            Self::DirectoryLink => "directory_link",
            Self::EscapedWikilinks => "escaped_wikilinks",
            Self::ExcludedLinkTarget => "excluded_link_target",
            Self::GitignoredLinkTarget => "gitignored_link_target",
            Self::HyphenDangle => "hyphen_dangle",
            Self::InvalidFolderName => "invalid_folder_name",
            Self::InvalidPageName => "invalid_page_name",
            Self::InvalidWikiName => "invalid_wiki_name",
            Self::InvalidYaml => "invalid_yaml",
            Self::LinkStale => "link_stale",
            Self::MalformedFrontmatter => "malformed_frontmatter",
            Self::MergeHint => "merge_hint",
            Self::MissingDelimiter => "missing_delimiter",
            Self::MissingIndex => "missing_index",
            Self::MissingPeriod => "missing_period",
            Self::MissingTitle => "missing_title",
            Self::NestedWikiRoot => "nested_wiki_root",
            Self::NonscalarField => "nonscalar_field",
            Self::OutsideLink => "outside_link",
            Self::RegionMarker => "region_marker",
            Self::RelativeLink => "relative_link",
            Self::RequiresUpdate => "requires_update",
            Self::ShadowedPage => "shadowed_page",
            Self::SymlinkLinkTarget => "symlink_link_target",
            Self::TruncatedIndex => "truncated_index",
            Self::UnknownSettingsKey => "unknown_settings_key",
            Self::UnparseableStamp => "unparseable_stamp",
            Self::WrappedMarker => "wrapped_marker",
        }
    }
}

/// What the checks of one file read: the file as the plan read it, and what
/// the plan made of it.
#[derive(Debug, Clone, Copy)]
pub struct CheckedFile<'a> {
    /// Whether the file is a page or an index.
    pub kind: FileKind,
    /// The file, relative to the wiki's root.
    pub path: &'a RelativePath,
    /// The text of the file, as the plan read it.
    pub text: &'a str,
    /// Whether the bytes of the file hold a carriage return.
    pub crlf: bool,
    /// The frontmatter block of the text, where it holds a closed one: the
    /// value the planner read, with what was composed from it.
    pub block: Option<&'a Frontmatter>,
    /// The text `update` would write to the file.
    pub planned: &'a str,
    /// The reason the planner keeps the block as it is written, where it
    /// does: the reason of the plan's `frontmatter_malformed` notice.
    pub refusal: Option<&'a str>,
}

/// Which of a wiki's two kinds of file a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// A page.
    Page,
    /// The index of a folder.
    Index,
}
