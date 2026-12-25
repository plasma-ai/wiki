//! Read-only checks of a wiki and the issues reported by `lint`.
//!
//! Workers run [`Checks`] while the planner still has each file's text and
//! parsed frontmatter. [`pass`] collects their [`Findings`] in walk order
//! after the plan succeeds. This keeps failures and the first warning about
//! each wiki's Git ignore rules independent of worker scheduling.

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

/// A lint issue with its display text and ordered fields for `lint --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    kind: IssueKind,
    path: String,
    fields: Vec<(&'static str, IssueValue)>,
    text: String,
}

impl Issue {
    /// Creates an issue on a file or folder.
    pub fn new(kind: IssueKind, path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind,
            path: path.into(),
            fields: Vec::new(),
            text: text.into(),
        }
    }

    /// Appends a field to the JSON row.
    ///
    /// The names `severity`, `kind`, `path` and `text` belong to the row itself.
    #[must_use]
    pub fn with(mut self, name: &'static str, value: impl Into<IssueValue>) -> Self {
        self.fields.push((name, value.into()));
        self
    }

    /// Returns the issue kind.
    pub fn kind(&self) -> IssueKind {
        self.kind
    }

    /// Returns the file or folder at fault.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns the extra fields in the order they appear after `path`.
    pub fn fields(&self) -> &[(&'static str, IssueValue)] {
        &self.fields
    }

    /// Returns the text `lint` prints for the issue.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the row `lint --json` writes for the issue.
    pub fn row(&self) -> Value {
        let mut row = vec![
            ("severity".to_owned(), Value::Str("issue".to_owned())),
            ("kind".to_owned(), Value::Str(self.kind.name().to_owned())),
            ("path".to_owned(), Value::Str(self.path.clone())),
        ];
        for (name, value) in &self.fields {
            let value = match value {
                IssueValue::Text(text) => Value::Str(text.clone()),
                IssueValue::Number(number) => Value::Int(Int::from(*number)),
                IssueValue::Texts(texts) => {
                    Value::List(texts.iter().cloned().map(Value::Str).collect())
                }
            };
            row.push(((*name).to_owned(), value));
        }
        row.push(("text".to_owned(), Value::Str(self.text.clone())));
        Value::Dict(row)
    }
}

/// A field value in a lint issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueValue {
    /// A string.
    Text(String),
    /// An unsigned integer, such as a line number.
    Number(usize),
    /// A list of strings.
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

/// Keeps the public list of kinds and their JSON names in sync with the enum.
macro_rules! issue_kinds {
    ($($(#[$doc:meta])+ $kind:ident => $name:literal,)+) => {
        /// A category of lint issue.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum IssueKind {
            $($(#[$doc])+ $kind,)+
        }

        impl IssueKind {
            /// Every kind in order of its JSON name.
            pub const ALL: [Self; [$($name),+].len()] = [$(Self::$kind),+];

            /// Returns the kind as `lint --json` writes it.
            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$kind => $name,)+
                }
            }
        }
    };
}

issue_kinds! {
    /// A link whose absolute target lands inside the wiki.
    AbsoluteLink => "absolute_link",
    /// A page with no frontmatter, which `update` will adopt.
    BarePage => "bare_page",
    /// An index row whose target is gone.
    BrokenLink => "broken_link",
    /// A merge conflict marker.
    ConflictMarkers => "conflict_markers",
    /// A control character in a double-quoted text field.
    ControlCharacter => "control_character",
    /// A link to a folder instead of its index.
    DirectoryLink => "directory_link",
    /// A wikilink a formatter escaped.
    EscapedWikilinks => "escaped_wikilinks",
    /// An index row whose target matches an exclude pattern.
    ExcludedLinkTarget => "excluded_link_target",
    /// An index row whose target the repository ignores.
    GitignoredLinkTarget => "gitignored_link_target",
    /// A line break inside a hyphenated word.
    HyphenDangle => "hyphen_dangle",
    /// A folder whose name the naming policy refuses.
    InvalidFolderName => "invalid_folder_name",
    /// A page whose name the naming policy refuses.
    InvalidPageName => "invalid_page_name",
    /// A wiki whose `name:` the naming policy refuses.
    InvalidWikiName => "invalid_wiki_name",
    /// A block a strict YAML reader rejects.
    InvalidYaml => "invalid_yaml",
    /// A stale link, under `lint.strict`.
    LinkStale => "link_stale",
    /// An unclosed block or one the planner cannot repair.
    MalformedFrontmatter => "malformed_frontmatter",
    /// A merge repair hint left in the file.
    MergeHint => "merge_hint",
    /// An index with no `***` delimiter.
    MissingDelimiter => "missing_delimiter",
    /// A folder with no index.
    MissingIndex => "missing_index",
    /// A description without a final period.
    MissingPeriod => "missing_period",
    /// A file with no authored title, under `titles.required`.
    MissingTitle => "missing_title",
    /// A folder that declares a wiki of its own.
    NestedWikiRoot => "nested_wiki_root",
    /// A text field that holds a mapping or a list.
    NonscalarField => "nonscalar_field",
    /// A link that leaves the wiki outside every `links.external` folder.
    OutsideLink => "outside_link",
    /// A `no-lint` marker that opens or closes no region.
    RegionMarker => "region_marker",
    /// A link whose `.` or `..` segment lands inside the wiki.
    RelativeLink => "relative_link",
    /// A file `update` would rewrite.
    RequiresUpdate => "requires_update",
    /// A page hidden by a folder of the same name.
    ShadowedPage => "shadowed_page",
    /// An index row whose target is a symlink.
    SymlinkLinkTarget => "symlink_link_target",
    /// An index with no closed frontmatter.
    TruncatedIndex => "truncated_index",
    /// An unknown settings key.
    UnknownSettingsKey => "unknown_settings_key",
    /// A stamp that does not match the configured format.
    UnparseableStamp => "unparseable_stamp",
    /// A line that opens with a list marker in the middle of a sentence.
    WrappedMarker => "wrapped_marker",
}

/// The source and proposed text of one file, borrowed from the planner.
#[derive(Debug, Clone, Copy)]
pub struct CheckedFile<'a> {
    /// Whether the file is a page or an index.
    pub kind: FileKind,
    /// The path relative to the wiki root.
    pub path: &'a RelativePath,
    /// The source text with normalized newlines.
    pub text: &'a str,
    /// Whether the source bytes contain a carriage return.
    pub crlf: bool,
    /// The parsed frontmatter, if the source has a closed block.
    pub block: Option<&'a Frontmatter>,
    /// The text `update` would write.
    pub planned: &'a str,
    /// The planner's reason for leaving the source untouched, if any.
    pub refusal: Option<&'a str>,
}

/// The kind of file being checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// A page.
    Page,
    /// The index of a folder.
    Index,
}
