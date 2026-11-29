//! What a strict YAML reader makes of a frontmatter block.

/// A frontmatter block as a strict YAML reader composes it.
///
/// The node graph is composed and never constructed, so a value is the text
/// of its scalar: a stamp is no date, and a title that looks like a number is
/// no number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// What the body between the fences is.
    pub kind: BlockKind,
    /// The top-level fields of a mapping, in document order. A key that the
    /// block repeats is listed once, with the value of its first occurrence.
    pub fields: Vec<Field>,
    /// The findings a strict reader raises on the block, in line order.
    pub issues: Vec<BlockIssue>,
    /// The key lines a byte-level writer can address, in document order. The
    /// list is empty unless the root is a block mapping whose keys each open
    /// a line of their own at column 0.
    pub keys: Vec<KeyLine>,
    /// Whether the block reaches a node twice, through an alias. An alias
    /// follows its anchor, so the lines of such a block keep their order.
    pub aliased: bool,
}

impl Block {
    /// Returns the value of the field `key`, or `None` when the block has no
    /// such field.
    pub fn field(&self, key: &str) -> Option<&FieldValue> {
        self.fields
            .iter()
            .find(|field| field.key == key)
            .map(|field| &field.value)
    }
}

/// What the body of a frontmatter block is to a strict YAML reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// A mapping whose keys are all scalars.
    Mapping,
    /// A body with no content.
    Empty,
    /// Valid YAML that is not a mapping, such as a sentence or a list.
    NonMapping,
    /// A body the reader rejects, or a mapping with a key that is no scalar.
    Invalid,
}

/// One top-level field of a frontmatter block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// The key, as the reader resolves it.
    pub key: String,
    /// What the key holds.
    pub value: FieldValue,
}

/// What a top-level key of a frontmatter block holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    /// One scalar.
    Scalar(Scalar),
    /// A sequence or a mapping, which is read from its source lines and never
    /// resolved.
    Collection,
}

/// A scalar value of a frontmatter block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scalar {
    /// The text the reader resolves: a plain scalar folded across its lines,
    /// a quoted one decoded, a block scalar with its final line breaks.
    pub text: String,
    /// How the block spells the scalar.
    pub style: ScalarStyle,
    /// The tag the scalar resolves to, in YAML's spelling, such as
    /// `tag:yaml.org,2002:str`.
    pub tag: String,
}

/// How a block spells a scalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarStyle {
    /// With no quotes and no indicator.
    Plain,
    /// Between single quotes.
    SingleQuoted,
    /// Between double quotes, where a backslash escapes.
    DoubleQuoted,
    /// As a literal block, under `|`.
    Literal,
    /// As a folded block, under `>`.
    Folded,
}

/// One finding a strict YAML reader raises on a frontmatter block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockIssue {
    /// The line of the file the finding is on, counted from 1. The block
    /// opens the file, so its first fence is line 1.
    pub line: usize,
    /// The reader's problem, or the description of a finding the reader does
    /// not word.
    pub reason: String,
    /// What kind of finding it is.
    pub cause: IssueCause,
}

/// The kind of a finding on a frontmatter block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueCause {
    /// The reader rejects the body.
    Parse,
    /// A double-quoted scalar holds a backslash escape that decodes to
    /// nothing.
    Escape,
    /// The body is valid YAML and no mapping.
    NonMapping,
    /// A key is a sequence or a mapping.
    NonScalarKey,
    /// A mapping names a key twice.
    DuplicateKey,
}

/// One top-level key of a frontmatter block, with the line that opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyLine {
    /// The key, as the reader resolves it, or `None` for a key that is a
    /// sequence or a mapping.
    pub key: Option<String>,
    /// The block line the key opens: a line of the block, counted from 0 at
    /// its first fence, and no line of the file.
    pub line: usize,
}
