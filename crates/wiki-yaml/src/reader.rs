//! A safe iterator over libyaml's events.
//!
//! The vendored Rust translation of libyaml retains its C interface.
//! [`Reader`] owns the parser and [`ParsedEvent`] owns one raw event. Each
//! frees its allocations on drop, even if iteration stops early.

use std::ffi::CStr;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::ptr::NonNull;
use std::slice;

use unsafe_libyaml_norway::yaml_error_type_t;
use unsafe_libyaml_norway::yaml_event_t;
use unsafe_libyaml_norway::yaml_event_type_t;
use unsafe_libyaml_norway::yaml_mapping_style_t;
use unsafe_libyaml_norway::yaml_mark_t;
use unsafe_libyaml_norway::yaml_parser_t;
use unsafe_libyaml_norway::yaml_scalar_style_t;
use unsafe_libyaml_norway::yaml_sequence_style_t;

use crate::event::Event;
use crate::event::EventKind;
use crate::event::Mark;
use crate::event::ScalarStyle;
use crate::event::TagDirective;
use crate::event::TagText;
use crate::event::VersionDirective;

/// The UTF-8 byte order mark that libyaml skips at the start of a stream.
const BYTE_ORDER_MARK: char = '\u{feff}';

/// An iterator over the owned events of one YAML stream.
///
/// Iteration ends after [`EventKind::StreamEnd`] or the first [`ReadError`].
/// The reader accepts any string without panicking or printing diagnostics.
///
/// As in libyaml 0.2.5, automatic encoding detection skips an initial byte
/// order mark. [`Mark`] offsets still refer to the original string.
///
/// # Examples
///
/// ```
/// use wiki_yaml::EventKind;
/// use wiki_yaml::Reader;
///
/// let mut scalars = Vec::new();
/// for event in Reader::new("title: Notes\n") {
///     if let EventKind::Scalar { value, .. } = event?.kind {
///         scalars.push(value);
///     }
/// }
/// assert_eq!(scalars, ["title", "Notes"]);
/// # Ok::<(), wiki_yaml::ReadError>(())
/// ```
#[derive(Debug)]
#[must_use = "a reader parses nothing until it is iterated"]
pub struct Reader<'text> {
    /// The parser, in an allocation of its own that never moves.
    // NOTE: libyaml stores this address inside the parser and reads the text
    // through it. Every call therefore reaches the parser through this one
    // pointer: a pointer made from a new mutable reference would end the
    // stored one's right to read.
    parser: NonNull<yaml_parser_t>,
    /// Bytes skipped during encoding detection.
    bom: usize,
    /// Whether the stream has ended or has failed.
    finished: bool,
    /// The text, which the parser reads through pointers that it keeps.
    text: PhantomData<&'text str>,
}

impl<'text> Reader<'text> {
    /// Creates a reader that starts parsing `text` on the first call to `next`.
    #[expect(
        unsafe_code,
        reason = "libyaml's parser is set up through its C interface"
    )]
    pub fn new(text: &'text str) -> Self {
        let parser = Box::new(MaybeUninit::<yaml_parser_t>::uninit());
        let parser = NonNull::from(Box::leak(parser)).cast::<yaml_parser_t>();
        // SAFETY: the pointer is to an allocation of the parser's size and
        // alignment that nothing else reaches, and the call writes every byte
        // of it before it reads one.
        let initialized = unsafe { unsafe_libyaml_norway::yaml_parser_initialize(parser.as_ptr()) };
        assert!(
            initialized.ok,
            "libyaml's initializer should report no failure: it aborts when memory runs out"
        );
        let length =
            u64::try_from(text.len()).expect("the length of a text in memory should fit 64 bits");
        // SAFETY: the parser is initialized and has no input yet. The text is
        // `length` bytes that stay borrowed for as long as the reader lives,
        // and libyaml only reads them.
        unsafe {
            unsafe_libyaml_norway::yaml_parser_set_input_string(
                parser.as_ptr(),
                text.as_ptr(),
                length,
            );
        }
        // Forcing UTF-8 would count the byte order mark in the first column.
        let bom = if text.starts_with(BYTE_ORDER_MARK) {
            BYTE_ORDER_MARK.len_utf8()
        } else {
            0
        };
        Self {
            parser,
            bom,
            finished: false,
            text: PhantomData,
        }
    }

    /// Parses the next event and copies it out of libyaml's memory.
    #[expect(
        unsafe_code,
        reason = "libyaml's parser is called through its C interface"
    )]
    fn read(&mut self) -> Result<Event, ReadError> {
        let mut event = MaybeUninit::<yaml_event_t>::uninit();
        // SAFETY: the parser is initialized, holds its input and is reached
        // through the pointer it was set up with. `event` is memory of the
        // event's size and alignment, which the call zeroes before it reads
        // any of it.
        let parsed = unsafe {
            unsafe_libyaml_norway::yaml_parser_parse(self.parser.as_ptr(), event.as_mut_ptr())
        };
        if parsed.fail {
            return Err(self.error());
        }
        // SAFETY: the call succeeded, so it zeroed every byte of the event and
        // then filled it.
        let event = ParsedEvent(unsafe { event.assume_init() });
        Ok(event.to_event(self.bom))
    }

    /// Copies the error that the parser holds after a parse has failed.
    #[expect(unsafe_code, reason = "libyaml's parser holds its error as C strings")]
    fn error(&self) -> ReadError {
        // SAFETY: the pointer is to the initialized parser, which lives until
        // the reader drops, and no call writes to it while the reference
        // lives.
        let parser = unsafe { self.parser.as_ref() };
        // SAFETY: the pointer is null or to a string literal of libyaml's,
        // which ends in a NUL byte and is never freed.
        let problem = unsafe { copy_c_string(parser.problem.cast()) };
        // SAFETY: the pointer is null or to a string literal of libyaml's,
        // which ends in a NUL byte and is never freed.
        let context = unsafe { copy_c_string(parser.context.cast()) };
        let problem = problem.as_deref().map(libyaml_problem);
        let context = context.map(|text| ReadContext {
            text: diagnostic_text(&text),
            mark: mark(parser.context_mark, self.bom),
        });
        match parser.error {
            yaml_error_type_t::YAML_READER_ERROR => ReadError::Reader {
                problem: problem.expect("libyaml should word every reader error"),
                offset: count(parser.problem_offset),
                value: u32::try_from(parser.problem_value).ok(),
            },
            yaml_error_type_t::YAML_SCANNER_ERROR => ReadError::Scanner {
                problem: problem.expect("libyaml should word every scanner error"),
                problem_mark: mark(parser.problem_mark, self.bom),
                context,
            },
            yaml_error_type_t::YAML_PARSER_ERROR => ReadError::Parser {
                problem: problem.expect("libyaml should word every parser error"),
                problem_mark: mark(parser.problem_mark, self.bom),
                context,
            },
            yaml_error_type_t::YAML_MEMORY_ERROR => ReadError::Memory,
            _ => unreachable!(
                "libyaml should fail a parse with a reader, scanner, parser or memory error"
            ),
        }
    }
}

impl Iterator for Reader<'_> {
    type Item = Result<Event, ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let event = self.read();
        self.finished = match &event {
            Ok(event) => event.kind == EventKind::StreamEnd,
            Err(_) => true,
        };
        Some(event)
    }
}

impl FusedIterator for Reader<'_> {}

impl Drop for Reader<'_> {
    #[expect(
        unsafe_code,
        reason = "libyaml's parser is freed through its C interface"
    )]
    fn drop(&mut self) {
        // SAFETY: the parser is initialized and is deleted this once. The call
        // frees what the parser owns at any point of a stream.
        unsafe { unsafe_libyaml_norway::yaml_parser_delete(self.parser.as_ptr()) };
        let parser = self.parser.cast::<MaybeUninit<yaml_parser_t>>();
        // SAFETY: the pointer is the one `new` leaked from a `Box` of this
        // type, and nothing reads it after this.
        drop(unsafe { Box::from_raw(parser.as_ptr()) });
    }
}

/// The first error in a YAML stream.
///
/// Callers use the exact problem and context strings from libyaml 0.2.5
/// to classify diagnostics and locate the offending text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// A character that YAML forbids, such as a raw NUL.
    #[error("{problem} at byte {offset}")]
    Reader {
        /// The problem reported by libyaml.
        problem: String,
        /// The character's byte offset in the original string.
        offset: usize,
        /// The code point, if libyaml identifies one.
        value: Option<u32>,
    },
    /// An invalid YAML token.
    #[error("{problem} at {problem_mark}")]
    Scanner {
        /// The problem reported by libyaml.
        problem: String,
        /// Where the scanner detected the problem.
        problem_mark: Mark,
        /// The enclosing construct, if libyaml identifies one.
        context: Option<ReadContext>,
    },
    /// A document the parser rejects, such as one with an unsupported version.
    #[error("{problem} at {problem_mark}")]
    Parser {
        /// The problem reported by libyaml.
        problem: String,
        /// Where the parser detected the problem.
        problem_mark: Mark,
        /// The enclosing construct, if libyaml identifies one.
        context: Option<ReadContext>,
    },
    /// A flow nesting depth or indentation column beyond libyaml's signed
    /// 32-bit limit.
    #[error("the text passes a limit of libyaml's parser")]
    Memory,
}

/// What libyaml was reading when it found a problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadContext {
    /// The description, in libyaml's words, such as
    /// `while scanning a simple key`.
    pub text: String,
    /// Where the construct starts.
    pub mark: Mark,
}

/// An event in libyaml's memory, which the value frees when it drops.
struct ParsedEvent(yaml_event_t);

impl ParsedEvent {
    /// Copies the event into an owned one, with each mark moved past the
    /// `bom` bytes of a byte order mark that opens the text.
    #[expect(
        unsafe_code,
        reason = "libyaml's parser gives an event as a C union of raw pointers"
    )]
    fn to_event(&self, bom: usize) -> Event {
        let raw = &self.0;
        let kind = match raw.type_ {
            yaml_event_type_t::YAML_STREAM_START_EVENT => EventKind::StreamStart,
            yaml_event_type_t::YAML_STREAM_END_EVENT => EventKind::StreamEnd,
            yaml_event_type_t::YAML_DOCUMENT_START_EVENT => {
                // SAFETY: the type says that the parser filled the data as
                // those of a document start.
                let data = unsafe { raw.data.document_start };
                // SAFETY: the pointer is null or to the directive that the
                // event owns until it is deleted.
                let version = unsafe { data.version_directive.as_ref() };
                let mut tags = Vec::new();
                if !data.tag_directives.start.is_null() {
                    // SAFETY: the two pointers are into the one array of
                    // directives that the event owns, and `end` is not before
                    // `start`.
                    let length = unsafe {
                        data.tag_directives
                            .end
                            .offset_from_unsigned(data.tag_directives.start)
                    };
                    // SAFETY: the event owns `length` directives at `start`
                    // until it is deleted, and nothing writes them before
                    // that.
                    let directives =
                        unsafe { slice::from_raw_parts(data.tag_directives.start, length) };
                    for directive in directives {
                        // SAFETY: the handle is a string of the directive that
                        // ends in a NUL byte.
                        let handle = unsafe { copy_c_string(directive.handle) };
                        // SAFETY: the prefix is a string of the directive that
                        // ends in a NUL byte.
                        let prefix = unsafe { copy_c_string(directive.prefix) };
                        let handle = handle.expect("libyaml should give a directive its handle");
                        let prefix = prefix.expect("libyaml should give a directive its prefix");
                        tags.push(TagDirective {
                            handle: text(handle),
                            prefix: tag_text(prefix),
                        });
                    }
                }
                EventKind::DocumentStart {
                    explicit: !data.implicit,
                    version: version.map(|version| VersionDirective {
                        major: version_number(version.major),
                        minor: version_number(version.minor),
                    }),
                    tags,
                }
            }
            yaml_event_type_t::YAML_DOCUMENT_END_EVENT => {
                // SAFETY: the type says that the parser filled the data as
                // those of a document end.
                let data = unsafe { raw.data.document_end };
                EventKind::DocumentEnd {
                    explicit: !data.implicit,
                }
            }
            yaml_event_type_t::YAML_ALIAS_EVENT => {
                // SAFETY: the type says that the parser filled the data as
                // those of an alias.
                let data = unsafe { raw.data.alias };
                // SAFETY: the anchor is a string of the event that ends in a
                // NUL byte.
                let anchor = unsafe { copy_c_string(data.anchor) };
                let anchor = anchor.expect("libyaml should give an alias its anchor");
                EventKind::Alias {
                    anchor: text(anchor),
                }
            }
            yaml_event_type_t::YAML_SCALAR_EVENT => {
                // SAFETY: the type says that the parser filled the data as
                // those of a scalar.
                let data = unsafe { raw.data.scalar };
                // SAFETY: the anchor is null or a string of the event that
                // ends in a NUL byte.
                let anchor = unsafe { copy_c_string(data.anchor) };
                // SAFETY: the tag is null or a string of the event that ends
                // in a NUL byte.
                let tag = unsafe { copy_c_string(data.tag) };
                let length = count(data.length);
                // SAFETY: libyaml allocates the value of every scalar, an
                // empty one too, and the event owns `length` bytes of it
                // until it is deleted.
                let value = unsafe { slice::from_raw_parts(data.value, length) };
                EventKind::Scalar {
                    anchor: anchor.map(text),
                    tag: tag.map(tag_text),
                    value: text(value.to_vec()),
                    plain_implicit: data.plain_implicit,
                    quoted_implicit: data.quoted_implicit,
                    style: match data.style {
                        yaml_scalar_style_t::YAML_PLAIN_SCALAR_STYLE => ScalarStyle::Plain,
                        yaml_scalar_style_t::YAML_SINGLE_QUOTED_SCALAR_STYLE => {
                            ScalarStyle::SingleQuoted
                        }
                        yaml_scalar_style_t::YAML_DOUBLE_QUOTED_SCALAR_STYLE => {
                            ScalarStyle::DoubleQuoted
                        }
                        yaml_scalar_style_t::YAML_LITERAL_SCALAR_STYLE => ScalarStyle::Literal,
                        yaml_scalar_style_t::YAML_FOLDED_SCALAR_STYLE => ScalarStyle::Folded,
                        _ => unreachable!(
                            "libyaml should give a parsed scalar one of its five styles"
                        ),
                    },
                }
            }
            yaml_event_type_t::YAML_SEQUENCE_START_EVENT => {
                // SAFETY: the type says that the parser filled the data as
                // those of a sequence start.
                let data = unsafe { raw.data.sequence_start };
                // SAFETY: the anchor is null or a string of the event that
                // ends in a NUL byte.
                let anchor = unsafe { copy_c_string(data.anchor) };
                // SAFETY: the tag is null or a string of the event that ends
                // in a NUL byte.
                let tag = unsafe { copy_c_string(data.tag) };
                EventKind::SequenceStart {
                    anchor: anchor.map(text),
                    tag: tag.map(tag_text),
                    implicit: data.implicit,
                    flow: data.style == yaml_sequence_style_t::YAML_FLOW_SEQUENCE_STYLE,
                }
            }
            yaml_event_type_t::YAML_SEQUENCE_END_EVENT => EventKind::SequenceEnd,
            yaml_event_type_t::YAML_MAPPING_START_EVENT => {
                // SAFETY: the type says that the parser filled the data as
                // those of a mapping start.
                let data = unsafe { raw.data.mapping_start };
                // SAFETY: the anchor is null or a string of the event that
                // ends in a NUL byte.
                let anchor = unsafe { copy_c_string(data.anchor) };
                // SAFETY: the tag is null or a string of the event that ends
                // in a NUL byte.
                let tag = unsafe { copy_c_string(data.tag) };
                EventKind::MappingStart {
                    anchor: anchor.map(text),
                    tag: tag.map(tag_text),
                    implicit: data.implicit,
                    flow: data.style == yaml_mapping_style_t::YAML_FLOW_MAPPING_STYLE,
                }
            }
            yaml_event_type_t::YAML_MAPPING_END_EVENT => EventKind::MappingEnd,
            _ => unreachable!("libyaml should give a parsed event one of its ten types"),
        };
        Event {
            kind,
            start: mark(raw.start_mark, bom),
            end: mark(raw.end_mark, bom),
        }
    }
}

impl Drop for ParsedEvent {
    #[expect(
        unsafe_code,
        reason = "libyaml's event is freed through its C interface"
    )]
    fn drop(&mut self) {
        // SAFETY: a parse filled the event, and it is deleted this once, so
        // each pointer it owns is to live memory.
        unsafe { unsafe_libyaml_norway::yaml_event_delete(&raw mut self.0) };
    }
}

/// Copies the bytes of the string at `pointer`, without the NUL byte that
/// ends it, or returns `None` for a null pointer.
///
/// # Safety
///
/// `pointer` is null, or it points to a string that ends in a NUL byte and
/// that nothing writes or frees during the call.
#[expect(unsafe_code, reason = "libyaml gives its texts as C strings")]
unsafe fn copy_c_string(pointer: *const u8) -> Option<Vec<u8>> {
    if pointer.is_null() {
        return None;
    }
    // SAFETY: the pointer is not null, so the caller gives a string that ends
    // in a NUL byte and that stays as it is for the call.
    let string = unsafe { CStr::from_ptr(pointer.cast()) };
    Some(string.to_bytes().to_vec())
}

/// Decodes an anchor, a handle or the value of a scalar.
fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .expect("libyaml should give an anchor, a handle and a value as UTF-8, as the text is")
}

/// Preserves invalid UTF-8 in a tag or a `%TAG` prefix.
fn tag_text(bytes: Vec<u8>) -> TagText {
    String::from_utf8(bytes).map_or_else(TagText::Undecodable, TagText::Text)
}

/// Restores libyaml 0.2.5's wording for incomplete `\x`, `\u` and `\U`
/// escapes. Callers match the typo that the vendored parser corrects.
fn libyaml_problem(bytes: &[u8]) -> String {
    if bytes == b"did not find expected hexadecimal number" {
        "did not find expected hexdecimal number".to_owned()
    } else {
        diagnostic_text(bytes)
    }
}

/// Decodes an ASCII diagnostic from libyaml.
fn diagnostic_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Restores the initial byte order mark to the source offset.
///
/// The vendored parser counts bytes after the mark. Upstream libyaml counts
/// code points instead.
fn mark(mark: yaml_mark_t, bom: usize) -> Mark {
    Mark {
        // The sum is an offset into the text, so it cannot overflow.
        offset: count(mark.index) + bom,
        line: count(mark.line),
        column: count(mark.column),
    }
}

/// Converts a count of bytes, lines or code points of a text, which libyaml
/// holds in 64 bits.
fn count(value: u64) -> usize {
    usize::try_from(value).expect("a count within a text in memory should fit `usize`")
}

/// Converts a number of a `%YAML` directive.
fn version_number(value: i32) -> u32 {
    u32::try_from(value).expect("libyaml should accept only version 1.1 or 1.2")
}
