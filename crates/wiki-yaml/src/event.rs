//! The events of a YAML stream, as owned values.

use std::fmt;
use std::string::FromUtf8Error;

/// One event of a YAML stream, with the span of the text it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// What the event is, with what it carries.
    pub kind: EventKind,
    /// Where the event starts.
    pub start: Mark,
    /// Where the event ends.
    pub end: Mark,
}

/// What an event of a YAML stream is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKind {
    /// The start of the stream, before any text is read.
    StreamStart,
    /// The end of the stream.
    StreamEnd,
    /// The start of a document.
    DocumentStart {
        /// Whether the text opens the document with `---`.
        explicit: bool,
        /// The `%YAML` directive of the document, or `None` without one.
        version: Option<VersionDirective>,
        /// The `%TAG` directives of the document, in the order the text
        /// states them.
        tags: Vec<TagDirective>,
    },
    /// The end of a document.
    DocumentEnd {
        /// Whether the text closes the document with `...`.
        explicit: bool,
    },
    /// A node that stands for an earlier one.
    Alias {
        /// The anchor of the node it stands for, without the `*`.
        anchor: String,
    },
    /// A scalar.
    Scalar {
        /// The anchor of the node, without the `&`, or `None` without one.
        anchor: Option<String>,
        /// The tag as the text states it, with its handle resolved, or `None`
        /// without one. No tag is resolved from the value.
        tag: Option<TagText>,
        /// The text of the scalar: a plain one folded across its lines, a
        /// quoted one decoded, a block one with the line breaks it keeps.
        value: String,
        /// Whether the tag may be left out when the scalar is written plain.
        plain_implicit: bool,
        /// Whether the tag may be left out when the scalar is written in any
        /// other style.
        quoted_implicit: bool,
        /// How the text spells the scalar.
        style: ScalarStyle,
    },
    /// The start of a sequence.
    SequenceStart {
        /// The anchor of the node, without the `&`, or `None` without one.
        anchor: Option<String>,
        /// The tag as the text states it, with its handle resolved, or `None`
        /// without one.
        tag: Option<TagText>,
        /// Whether the tag may be left out when the sequence is written.
        implicit: bool,
        /// Whether the text spells the sequence between `[` and `]`, and not
        /// as a block of `-` items.
        flow: bool,
    },
    /// The end of a sequence.
    SequenceEnd,
    /// The start of a mapping.
    MappingStart {
        /// The anchor of the node, without the `&`, or `None` without one.
        anchor: Option<String>,
        /// The tag as the text states it, with its handle resolved, or `None`
        /// without one.
        tag: Option<TagText>,
        /// Whether the tag may be left out when the mapping is written.
        implicit: bool,
        /// Whether the text spells the mapping between `{` and `}`, and not
        /// as a block of keys.
        flow: bool,
    },
    /// The end of a mapping.
    MappingEnd,
}

/// How a text spells a scalar.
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

/// The `%YAML` directive of a document: the version of YAML it states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionDirective {
    /// The number before the dot.
    pub major: u32,
    /// The number after the dot.
    pub minor: u32,
}

/// A `%TAG` directive of a document: a handle and the prefix it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagDirective {
    /// The handle, with its `!` marks, such as `!e!`.
    pub handle: String,
    /// The prefix the handle stands for in a tag.
    pub prefix: TagText,
}

/// A tag, or the prefix of a `%TAG` directive, as the bytes its percent
/// escapes spell.
///
/// libyaml checks the escapes of a tag only for the form of UTF-8, so they may
/// spell bytes that are no UTF-8, such as an overlong form or a surrogate. The
/// oracle's loader fails on such a text only when it decodes it, and what it
/// reports turns on what it read before, so an event keeps the bytes and the
/// reader reads on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagText {
    /// The text, which is UTF-8.
    Text(String),
    /// The bytes, which are no UTF-8, with where they stop being UTF-8.
    Undecodable(FromUtf8Error),
}

/// A position in the text a reader was given.
///
/// libyaml 0.2.5 counts the index and the column of a mark in code points,
/// from the end of a byte order mark that opens the text. A `Mark` keeps the
/// line and the column, and it holds the position itself as a byte offset
/// into the whole text: the count of code points from the end of such a mark
/// to [`offset`](Self::offset) is the index that libyaml gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    /// The byte offset into the text, on a character boundary.
    pub offset: usize,
    /// The line, counted from 0. A line ends at a line feed, at a carriage
    /// return with the line feed that follows one, and at U+0085, U+2028 and
    /// U+2029.
    pub line: usize,
    /// The column: the count of code points from the start of the line. A
    /// byte order mark that opens the text is not counted, and one that opens
    /// a later line is.
    pub column: usize,
}

/// Writes the line and the column counted from 1, as a person reads them.
impl fmt::Display for Mark {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A line or a column of a text in memory is below `usize::MAX`.
        let line = self.line + 1;
        let column = self.column + 1;
        write!(f, "line {line}, column {column}")
    }
}
