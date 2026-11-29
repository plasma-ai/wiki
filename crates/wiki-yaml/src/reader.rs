//! The reader: libyaml's parser behind an iterator of owned events.
//!
//! The parser is the translation of libyaml's C code that the
//! `unsafe-libyaml-norway` crate holds, and its interface is C's: raw pointers
//! to memory that the library allocates and the caller frees. Every `unsafe`
//! block of the workspace is in this file.

use std::ffi::CStr;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::ptr::NonNull;
use std::slice;
use std::str::Utf8Error;

use unsafe_libyaml_norway::yaml_error_type_t;
use unsafe_libyaml_norway::yaml_event_delete;
use unsafe_libyaml_norway::yaml_event_t;
use unsafe_libyaml_norway::yaml_event_type_t;
use unsafe_libyaml_norway::yaml_mapping_style_t;
use unsafe_libyaml_norway::yaml_mark_t;
use unsafe_libyaml_norway::yaml_parser_delete;
use unsafe_libyaml_norway::yaml_parser_initialize;
use unsafe_libyaml_norway::yaml_parser_parse;
use unsafe_libyaml_norway::yaml_parser_set_input_string;
use unsafe_libyaml_norway::yaml_parser_t;
use unsafe_libyaml_norway::yaml_scalar_style_t;
use unsafe_libyaml_norway::yaml_sequence_style_t;

use crate::event::Event;
use crate::event::EventKind;
use crate::event::Mark;
use crate::event::ScalarStyle;
use crate::event::TagDirective;
use crate::event::VersionDirective;

/// The mark that may open a text to state its encoding.
const BYTE_ORDER_MARK: char = '\u{feff}';

/// The problem of a `\x`, `\u` or `\U` escape that lacks its digits, as the
/// dependency words it.
const HEX_PROBLEM: &str = "did not find expected hexadecimal number";

/// The same problem as libyaml 0.2.5 words it.
const HEX_PROBLEM_OF_LIBYAML: &str = "did not find expected hexdecimal number";

/// A reader of the events of one YAML text.
///
/// The reader is an iterator. It yields each event of the stream in turn, and
/// it ends after the event that ends the stream or after the first error. It
/// holds no file and prints nothing, and it reads any text without a panic.
///
/// The events and the errors are those of libyaml 0.2.5 with no encoding
/// forced on it, so a byte order mark that opens the text is read past before
/// anything is counted.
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
    /// The length in bytes of the byte order mark that opens the text, which
    /// libyaml reads past before it counts a mark.
    bom: usize,
    /// Whether the stream has ended or has failed.
    finished: bool,
    /// The text, which the parser reads through pointers that it keeps.
    text: PhantomData<&'text str>,
}

impl<'text> Reader<'text> {
    /// Creates a reader of `text`. Nothing is parsed until the reader is
    /// iterated.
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
        let initialized = unsafe { yaml_parser_initialize(parser.as_ptr()) };
        assert!(
            initialized.ok,
            "libyaml's initializer should report no failure: it aborts when memory runs out"
        );
        let length = text.len() as u64;
        // SAFETY: the parser is initialized and has no input yet. The text is
        // `length` bytes that stay borrowed for as long as the reader lives,
        // and libyaml only reads them.
        unsafe { yaml_parser_set_input_string(parser.as_ptr(), text.as_ptr(), length) };
        // No encoding is set: libyaml then detects it and reads past a byte
        // order mark that opens the text, as it does for the oracle's loader.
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
        let parsed = unsafe { yaml_parser_parse(self.parser.as_ptr(), event.as_mut_ptr()) };
        if parsed.fail {
            return Err(self.error());
        }
        // SAFETY: the call succeeded, so it zeroed every byte of the event and
        // then filled it.
        let event = ParsedEvent(unsafe { event.assume_init() });
        event.to_event(self.bom)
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
        let problem = problem.map(|problem| as_libyaml_words(literal(&problem)));
        match parser.error {
            yaml_error_type_t::YAML_READER_ERROR => ReadError::Reader {
                problem: problem.expect("libyaml should word every reader error"),
                offset: count(parser.problem_offset),
                value: u32::try_from(parser.problem_value).ok(),
            },
            yaml_error_type_t::YAML_SCANNER_ERROR => ReadError::Scanner {
                problem: problem.expect("libyaml should word every scanner error"),
                problem_mark: mark(parser.problem_mark, self.bom),
                context: context.map(|context| ReadContext {
                    text: literal(&context),
                    mark: mark(parser.context_mark, self.bom),
                }),
            },
            yaml_error_type_t::YAML_PARSER_ERROR => ReadError::Parser {
                problem: problem.expect("libyaml should word every parser error"),
                problem_mark: mark(parser.problem_mark, self.bom),
                context: context.map(|context| ReadContext {
                    text: literal(&context),
                    mark: mark(parser.context_mark, self.bom),
                }),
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
        unsafe { yaml_parser_delete(self.parser.as_ptr()) };
        let parser = self.parser.cast::<MaybeUninit<yaml_parser_t>>();
        // SAFETY: the pointer is the one `new` leaked from a `Box` of this
        // type, and nothing reads it after this.
        drop(unsafe { Box::from_raw(parser.as_ptr()) });
    }
}

/// A text that the reader does not read to the end of its stream.
///
/// The classes, the problems and the contexts are those of libyaml 0.2.5.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// A character that YAML allows in no stream, such as a control
    /// character.
    #[error("{problem} at byte {offset}")]
    Reader {
        /// What libyaml found, in its words.
        problem: String,
        /// The byte offset of the character into the text.
        offset: usize,
        /// The code point of the character, or `None` when libyaml names
        /// none.
        value: Option<u32>,
    },
    /// Characters that form no token of YAML.
    #[error("{problem} at {problem_mark}")]
    Scanner {
        /// What libyaml found, in its words.
        problem: String,
        /// Where it found the problem.
        problem_mark: Mark,
        /// What libyaml was reading, or `None` when it names nothing.
        context: Option<ReadContext>,
    },
    /// Tokens that form no document of YAML.
    #[error("{problem} at {problem_mark}")]
    Parser {
        /// What libyaml found, in its words.
        problem: String,
        /// Where it found the problem.
        problem_mark: Mark,
        /// What libyaml was reading, or `None` when it names nothing.
        context: Option<ReadContext>,
    },
    /// An event with a text that is not UTF-8: a tag, or the prefix of a
    /// `%TAG` directive, whose percent escapes spell other bytes. libyaml
    /// yields the event, and the oracle's loader fails when it decodes the
    /// text.
    #[error("the percent escapes of a tag spell bytes that are not UTF-8")]
    Decode {
        /// The bytes of the text.
        bytes: Vec<u8>,
        /// Where the bytes stop being UTF-8.
        source: Utf8Error,
    },
    /// A text past a limit that libyaml holds in 32 bits, such as the depth
    /// of its flow collections or the column of an indentation. It is
    /// libyaml's memory error.
    #[error("the text passes a limit of libyaml's parser")]
    Memory,
}

/// What libyaml was reading when it found a problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadContext {
    /// The description, in libyaml's words, such as
    /// `while scanning a simple key`.
    pub text: String,
    /// Where what it was reading starts.
    pub mark: Mark,
}

/// An event in libyaml's memory, which the value frees when it drops.
struct ParsedEvent(yaml_event_t);

impl ParsedEvent {
    /// Copies the event into an owned one, with each mark moved past the
    /// `bom` bytes of a byte order mark that opens the text.
    ///
    /// The texts are decoded in the order the oracle's loader decodes them,
    /// so the error is for the text that loader fails on.
    #[expect(
        unsafe_code,
        reason = "libyaml's parser gives an event as a C union of raw pointers"
    )]
    fn to_event(&self, bom: usize) -> Result<Event, ReadError> {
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
                            handle: decode(handle)?,
                            prefix: decode(prefix)?,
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
                    anchor: decode(anchor)?,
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
                    anchor: anchor.map(decode).transpose()?,
                    tag: tag.map(decode).transpose()?,
                    value: decode(value.to_vec())?,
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
                    anchor: anchor.map(decode).transpose()?,
                    tag: tag.map(decode).transpose()?,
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
                    anchor: anchor.map(decode).transpose()?,
                    tag: tag.map(decode).transpose()?,
                    implicit: data.implicit,
                    flow: data.style == yaml_mapping_style_t::YAML_FLOW_MAPPING_STYLE,
                }
            }
            yaml_event_type_t::YAML_MAPPING_END_EVENT => EventKind::MappingEnd,
            _ => unreachable!("libyaml should give a parsed event one of its ten types"),
        };
        Ok(Event {
            kind,
            start: mark(raw.start_mark, bom),
            end: mark(raw.end_mark, bom),
        })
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
        unsafe { yaml_event_delete(&raw mut self.0) };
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

/// Decodes a text of an event.
fn decode(bytes: Vec<u8>) -> Result<String, ReadError> {
    String::from_utf8(bytes).map_err(|error| ReadError::Decode {
        source: error.utf8_error(),
        bytes: error.into_bytes(),
    })
}

/// Decodes a string literal of libyaml's, each of which is ASCII.
fn literal(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Returns `problem` in the words of libyaml 0.2.5.
fn as_libyaml_words(problem: String) -> String {
    // The dependency corrects the spelling of one problem. The reader gives
    // the problems of libyaml 0.2.5, which the oracle's loader shows and which
    // a finding on a block is worded from, so the correction is undone here
    // and nowhere else.
    if problem == HEX_PROBLEM {
        HEX_PROBLEM_OF_LIBYAML.to_owned()
    } else {
        problem
    }
}

/// Converts a mark of libyaml's, which counts its index in bytes from the end
/// of the `bom` bytes of a byte order mark that opens the text.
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
