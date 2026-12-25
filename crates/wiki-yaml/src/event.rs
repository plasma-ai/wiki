//! The events of a YAML stream, as owned values.

use std::fmt;
use std::string::FromUtf8Error;

/// An owned YAML event and its span in the original string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The event type and its data.
    pub kind: EventKind,
    /// Where the event starts.
    pub start: Mark,
    /// The exclusive end of the span.
    pub end: Mark,
}

/// The events in a YAML stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKind {
    /// The start of the stream, after any initial byte order mark.
    StreamStart,
    /// The end of the stream.
    StreamEnd,
    /// The start of a document.
    DocumentStart {
        /// Whether the text opens the document with `---`.
        explicit: bool,
        /// The document's optional `%YAML` directive.
        version: Option<VersionDirective>,
        /// The document's `%TAG` directives in source order.
        tags: Vec<TagDirective>,
    },
    /// The end of a document.
    DocumentEnd {
        /// Whether the text closes the document with `...`.
        explicit: bool,
    },
    /// A reference to an anchor. The caller resolves the alias.
    Alias {
        /// The anchor name without the leading `*`.
        anchor: String,
    },
    /// A scalar.
    Scalar {
        /// The anchor name without the leading `&`, if present.
        anchor: Option<String>,
        /// The explicit tag with its handle expanded. The reader never
        /// infers a tag from the scalar's value.
        tag: Option<TagText>,
        /// The scalar value after YAML processes line breaks and escapes.
        /// An escaped NUL is part of the value.
        value: String,
        /// Whether the tag may be left out when the scalar is written plain.
        plain_implicit: bool,
        /// Whether the tag may be left out when the scalar is written in any
        /// other style.
        quoted_implicit: bool,
        /// The scalar's style in the source.
        style: ScalarStyle,
    },
    /// The start of a sequence.
    SequenceStart {
        /// The anchor name without the leading `&`, if present.
        anchor: Option<String>,
        /// The explicit tag with its handle expanded, if present.
        tag: Option<TagText>,
        /// Whether the tag may be left out when the sequence is written.
        implicit: bool,
        /// Whether the sequence uses flow style (`[...]`).
        flow: bool,
    },
    /// The end of a sequence.
    SequenceEnd,
    /// The start of a mapping.
    MappingStart {
        /// The anchor name without the leading `&`, if present.
        anchor: Option<String>,
        /// The explicit tag with its handle expanded, if present.
        tag: Option<TagText>,
        /// Whether the tag may be left out when the mapping is written.
        implicit: bool,
        /// Whether the mapping uses flow style, including a pair inside
        /// a flow sequence such as `[key: value]`.
        flow: bool,
    },
    /// The end of a mapping.
    MappingEnd,
}

/// The source syntax of a scalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarStyle {
    /// With no quotes and no indicator.
    Plain,
    /// Between single quotes.
    SingleQuoted,
    /// Between double quotes, with backslash escapes.
    DoubleQuoted,
    /// As a literal block, under `|`.
    Literal,
    /// As a folded block, under `>`.
    Folded,
}

/// The YAML version declared by a `%YAML` directive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionDirective {
    /// The number before the dot.
    pub major: u32,
    /// The number after the dot.
    pub minor: u32,
}

/// A `%TAG` directive associating a handle with a tag prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagDirective {
    /// The handle, with its `!` marks, such as `!e!`.
    pub handle: String,
    /// The prefix the handle stands for in a tag.
    pub prefix: TagText,
}

/// A tag or `%TAG` prefix after percent decoding.
///
/// libyaml treats tags as NUL-terminated strings and accepts some invalid
/// UTF-8 sequences, including overlong encodings and surrogates. The reader
/// preserves decoding errors on the event and continues parsing. This lets
/// callers report the error when they use the tag, so an unused directive
/// need not prevent composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagText {
    /// Valid UTF-8 text.
    Text(String),
    /// The original bytes and the position of the first UTF-8 error.
    Undecodable(FromUtf8Error),
}

/// A position in the original string.
///
/// [`Self::offset`] includes the bytes of any initial byte order mark.
/// To recover libyaml's character index, count code points up to that
/// offset, excluding the initial byte order mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    /// The byte offset into the text, on a character boundary.
    pub offset: usize,
    /// The zero-based line. Line breaks include LF, CR, CRLF, U+0085,
    /// U+2028 and U+2029.
    pub line: usize,
    /// The zero-based column in code points. Only the byte order mark
    /// at the start of the stream is excluded.
    pub column: usize,
}

/// Displays one-based line and column numbers.
impl fmt::Display for Mark {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A line or a column of a text in memory is below `usize::MAX`.
        let line = self.line + 1;
        let column = self.column + 1;
        write!(f, "line {line}, column {column}")
    }
}
