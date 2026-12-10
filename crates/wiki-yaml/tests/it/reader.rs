//! Tests for the reader: what the v1 comparison's differential cannot show.
//!
//! The differential holds the events and the errors of every text it draws
//! to the oracle's loader. These tests pin the reader's own contract: the
//! units of a mark, the end of a stream, what an event keeps of a tag that is
//! no UTF-8, the limit of a simple key, and that a reader frees libyaml's
//! memory and does not panic, wherever it stops. Every text is small enough
//! for Miri, and one passes the end of libyaml's raw buffer of 16,384 bytes.

use proptest::prelude::*;
use test_case::test_case;
use wiki_yaml::Event;
use wiki_yaml::EventKind;
use wiki_yaml::Mark;
use wiki_yaml::ReadContext;
use wiki_yaml::ReadError;
use wiki_yaml::Reader;
use wiki_yaml::ScalarStyle;
use wiki_yaml::TagDirective;
use wiki_yaml::TagText;
use wiki_yaml::VersionDirective;

use crate::support::TestResult;

/// A text with an event of every kind: directives, a tag with a handle, an
/// anchor and an alias, a scalar of each style, and flow collections.
const EVERY_KIND: &str = "%YAML 1.1\n%TAG !e! tag:e,2000:\n--- !e!x &a\n- *a\n- 'q'\n- \"\\x41\"\n- |\n  lit\n- >\n  fold\n- {k: [v]}\n...\n";

/// The pieces the property test builds texts of: YAML's indicators,
/// directives, anchors, tags and escapes, the breaks and the characters its
/// reader refuses, and characters of every width in UTF-8.
const PIECES: &[&str] = &[
    "- ",
    "? ",
    ": ",
    ":",
    ", ",
    "[",
    "]",
    "{",
    "}",
    "#",
    "&a ",
    "*a",
    "!e!x ",
    "!<%C0%80> ",
    "%TAG !e! tag:e,2000:\n",
    "%YAML 1.1\n",
    "--- ",
    "...",
    "|",
    ">-",
    "'",
    "\"",
    "\\",
    "\\x4",
    "\n",
    "  ",
    "\t",
    "\r",
    "\u{85}",
    "\u{2028}",
    "\u{feff}",
    "\0",
    "\u{1}",
    "a",
    "é",
    "中",
    "😀",
];

/// Checks that each event of a text is read with what it carries, in order.
#[test]
fn every_event_kind_is_read_with_what_it_carries() -> TestResult {
    let scalar = |value: &str, plain: bool, style| EventKind::Scalar {
        anchor: None,
        tag: None,
        value: value.to_owned(),
        plain_implicit: plain,
        quoted_implicit: !plain,
        style,
    };
    let kinds: Vec<EventKind> = read(EVERY_KIND)
        .into_iter()
        .map(|event| event.map(|event| event.kind))
        .collect::<Result<_, _>>()?;
    assert_eq!(
        kinds,
        [
            EventKind::StreamStart,
            EventKind::DocumentStart {
                explicit: true,
                version: Some(VersionDirective { major: 1, minor: 1 }),
                tags: vec![TagDirective {
                    handle: "!e!".to_owned(),
                    prefix: TagText::Text("tag:e,2000:".to_owned()),
                }],
            },
            EventKind::SequenceStart {
                anchor: Some("a".to_owned()),
                tag: Some(TagText::Text("tag:e,2000:x".to_owned())),
                implicit: false,
                flow: false,
            },
            EventKind::Alias {
                anchor: "a".to_owned()
            },
            scalar("q", false, ScalarStyle::SingleQuoted),
            scalar("A", false, ScalarStyle::DoubleQuoted),
            scalar("lit\n", false, ScalarStyle::Literal),
            scalar("fold\n", false, ScalarStyle::Folded),
            EventKind::MappingStart {
                anchor: None,
                tag: None,
                implicit: true,
                flow: true,
            },
            scalar("k", true, ScalarStyle::Plain),
            EventKind::SequenceStart {
                anchor: None,
                tag: None,
                implicit: true,
                flow: true,
            },
            scalar("v", true, ScalarStyle::Plain),
            EventKind::SequenceEnd,
            EventKind::MappingEnd,
            EventKind::SequenceEnd,
            EventKind::DocumentEnd { explicit: true },
            EventKind::StreamEnd,
        ]
    );
    Ok(())
}

/// Checks that a mark holds a byte offset into the text it was read from,
/// past a byte order mark that opens the text, and a line and a column in
/// code points, so that the marks of an event slice its text.
#[test]
fn marks_are_byte_offsets_with_lines_and_columns_in_code_points() {
    let text = "\u{feff}é: ü\nß: [中]\n";
    let events = read(text);
    let spans: Vec<(&str, Mark, Mark)> = events
        .iter()
        .filter_map(|event| match event {
            Ok(Event {
                kind: EventKind::Scalar { .. },
                start,
                end,
            }) => Some((&text[start.offset..end.offset], *start, *end)),
            _ => None,
        })
        .collect();
    let mark = |offset, line, column| Mark {
        offset,
        line,
        column,
    };
    assert_eq!(
        spans,
        [
            ("é", mark(3, 0, 0), mark(5, 0, 1)),
            ("ü", mark(7, 0, 3), mark(9, 0, 4)),
            ("ß", mark(10, 1, 0), mark(12, 1, 1)),
            ("中", mark(15, 1, 4), mark(18, 1, 5)),
        ]
    );
    let Some(Ok(first)) = events.first() else {
        panic!("the stream should start")
    };
    assert_eq!(first.start, mark(3, 0, 0));
}

/// Checks that a text with no document and texts that end without a line
/// break read to the end of their streams.
#[test_case("", &[] ; "an empty text")]
#[test_case("a: |\n  x", &["a", "x"] ; "a literal block")]
#[test_case(">\n A", &["A"] ; "a folded block")]
#[test_case("a: 'b'", &["a", "b"] ; "a quoted scalar")]
fn text_without_a_final_line_break_reads_to_its_end(text: &str, values: &[&str]) -> TestResult {
    let events: Vec<Event> = read(text).into_iter().collect::<Result<_, _>>()?;
    let scalars: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Scalar { value, .. } => Some(value.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(scalars, values);
    assert_eq!(
        events.last().map(|event| &event.kind),
        Some(&EventKind::StreamEnd)
    );
    Ok(())
}

/// Checks that a reader yields the error of each class of libyaml's, in its
/// words and with its marks, as its last item.
#[test_case(
    "a: \u{1}",
    1,
    ReadError::Reader {
        problem: "control characters are not allowed".to_owned(),
        offset: 3,
        value: Some(1),
    } ;
    "a character no stream holds"
)]
#[test_case(
    "\"\\x",
    2,
    ReadError::Scanner {
        problem: "did not find expected hexdecimal number".to_owned(),
        problem_mark: Mark { offset: 3, line: 0, column: 3 },
        context: Some(ReadContext {
            text: "while parsing a quoted scalar".to_owned(),
            mark: Mark { offset: 0, line: 0, column: 0 },
        }),
    } ;
    "an escape with no digits, in libyaml's spelling"
)]
#[test_case(
    "%YAML 1.3\n---\n",
    2,
    ReadError::Parser {
        problem: "found incompatible YAML document".to_owned(),
        problem_mark: Mark { offset: 0, line: 0, column: 0 },
        context: None,
    } ;
    "a version libyaml does not read"
)]
#[test_case(
    "a: [b",
    7,
    ReadError::Parser {
        problem: "did not find expected ',' or ']'".to_owned(),
        problem_mark: Mark { offset: 5, line: 1, column: 0 },
        context: Some(ReadContext {
            text: "while parsing a flow sequence".to_owned(),
            mark: Mark { offset: 3, line: 0, column: 3 },
        }),
    } ;
    "a flow sequence the text does not close"
)]
fn error_ends_the_stream(text: &str, items: usize, error: ReadError) {
    let mut reader = Reader::new(text);
    let read: Vec<Result<Event, ReadError>> = reader.by_ref().collect();
    assert_eq!(read.len(), items);
    assert_eq!(read.last(), Some(&Err(error)));
    assert!(read[..items - 1].iter().all(Result::is_ok));
    assert!(reader.next().is_none());
}

/// Checks that an error is written with the line and the column of its mark
/// counted from 1, as a person reads them, and a reader error with the byte
/// of the character.
#[test]
fn error_message_counts_lines_and_columns_from_1() {
    let messages: Vec<String> = ["\"\\x", "a: \u{1}"]
        .into_iter()
        .filter_map(|text| read(text).pop()?.err())
        .map(|error| error.to_string())
        .collect();
    assert_eq!(
        messages,
        [
            "did not find expected hexdecimal number at line 1, column 4",
            "control characters are not allowed at byte 3",
        ]
    );
}

/// Checks that a simple key may hold 1,024 code points and no more, however
/// many bytes each takes, as in libyaml 0.2.5.
#[test_case('a' ; "of one byte")]
#[test_case('é' ; "of two bytes")]
#[test_case('中' ; "of three bytes")]
#[test_case('😀' ; "of four bytes")]
fn simple_key_holds_at_most_1024_code_points(character: char) {
    let key = character.to_string().repeat(1024);
    let held = read(&format!("{key}: x\n"));
    assert!(held.iter().all(Result::is_ok));
    assert!(held.iter().any(|event| matches!(
        event,
        Ok(Event { kind: EventKind::Scalar { value, .. }, .. }) if *value == key
    )));
    let refused = read(&format!("{key}{character}: x\n"));
    let offset = 1025 * character.len_utf8();
    assert_eq!(
        refused.last(),
        Some(&Err(ReadError::Scanner {
            problem: "mapping values are not allowed in this context".to_owned(),
            problem_mark: Mark {
                offset,
                line: 0,
                column: 1025,
            },
            context: None,
        }))
    );
}

/// Checks that a character cut by the end of libyaml's raw buffer of 16,384
/// bytes is read whole once the buffer is filled again, with the marks after
/// it counted in bytes across the refill. The megabyte tests of `wiki-format`
/// refill on ASCII text; these cut a character after its first, second and
/// third byte.
#[test_case(1 ; "after its first byte")]
#[test_case(2 ; "after its second byte")]
#[test_case(3 ; "after its third byte")]
fn character_cut_by_the_end_of_the_raw_buffer_is_read_whole(before: usize) -> TestResult {
    const RAW_BUFFER: usize = 16_384;
    let text = format!("#{}😀\nk: 中\n", "x".repeat(RAW_BUFFER - before - 1));
    let events: Vec<Event> = read(&text).into_iter().collect::<Result<_, _>>()?;
    let scalars: Vec<(&str, usize)> = events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Scalar { value, .. } => Some((value.as_str(), event.start.offset)),
            _ => None,
        })
        .collect();
    let key = RAW_BUFFER - before + "😀\n".len();
    assert_eq!(scalars, [("k", key), ("中", key + "k: ".len())]);
    Ok(())
}

/// Checks that a tag and a directive prefix whose escapes spell bytes that
/// are no UTF-8 are kept with their bytes, with the rest of their event, and
/// that the reader reads on to the end of the stream.
#[test]
fn tag_that_is_no_utf8_keeps_its_bytes_and_its_event() -> TestResult {
    let undecodable = |bytes: &[u8]| {
        TagText::Undecodable(String::from_utf8(bytes.to_vec()).expect_err("no UTF-8"))
    };
    let events: Vec<EventKind> = read("a: &x 1\nb: &x !<%C0%80> 2\n")
        .into_iter()
        .map(|event| event.map(|event| event.kind))
        .collect::<Result<_, _>>()?;
    assert_eq!(
        events[6],
        EventKind::Scalar {
            anchor: Some("x".to_owned()),
            tag: Some(undecodable(b"\xC0\x80")),
            value: "2".to_owned(),
            plain_implicit: false,
            quoted_implicit: false,
            style: ScalarStyle::Plain,
        }
    );
    assert_eq!(events.last(), Some(&EventKind::StreamEnd));
    let Some(Ok(Event {
        kind: EventKind::DocumentStart { tags, .. },
        ..
    })) = read("%TAG !e! tag:%ED%A0%80\n--- a\n").into_iter().nth(1)
    else {
        panic!("the document should start")
    };
    let prefix = undecodable(b"tag:\xED\xA0\x80");
    assert_eq!(
        tags,
        [TagDirective {
            handle: "!e!".to_owned(),
            prefix,
        }]
    );
    Ok(())
}

/// Checks that an escaped NUL byte ends a tag, as it ends the C string that
/// libyaml holds the tag in.
#[test]
fn escaped_nul_ends_a_tag() {
    let tags: Vec<Option<TagText>> = read("!<a%00b> c")
        .into_iter()
        .filter_map(|event| match event {
            Ok(Event {
                kind: EventKind::Scalar { tag, .. },
                ..
            }) => Some(tag),
            _ => None,
        })
        .collect();
    assert_eq!(tags, [Some(TagText::Text("a".to_owned()))]);
}

/// Checks that a reader frees what libyaml holds wherever it stops: before it
/// is read, at each event of a stream, after the end and after an error, and
/// when it moves between two reads. Miri reports a leak or a dangling
/// pointer.
#[test]
fn reader_dropped_or_moved_at_any_point_frees_libyamls_memory() {
    for stop in 0..=read(EVERY_KIND).len() + 1 {
        let mut reader = Reader::new(EVERY_KIND);
        reader.by_ref().take(stop).for_each(drop);
    }
    let mut failed = Reader::new("a: [b");
    failed.by_ref().for_each(drop);
    drop(failed);
    let mut moved = Box::new(Reader::new(EVERY_KIND));
    assert!(moved.next().is_some());
    let mut back = *moved;
    assert!(back.next().is_some());
    let mut again = [back];
    assert_eq!(again[0].by_ref().count(), read(EVERY_KIND).len() - 2);
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: if cfg!(miri) { 16 } else { 1_000 },
        failure_persistence: if cfg!(miri) {
            None
        } else {
            ProptestConfig::default().failure_persistence
        },
        ..ProptestConfig::default()
    })]

    /// Checks that any text reads without a panic, to the end of its stream
    /// or to an error that ends it, with every mark on a character boundary
    /// of the text and no event that ends before it starts.
    #[test]
    fn any_text_reads_to_an_end_with_marks_in_the_text(
        pieces in prop::collection::vec(
            prop_oneof![
                3 => prop::sample::select(PIECES).prop_map(str::to_owned),
                1 => any::<char>().prop_map(String::from),
            ],
            0..32,
        ),
    ) {
        let text = pieces.concat();
        let mut reader = Reader::new(&text);
        let read: Vec<Result<Event, ReadError>> = reader.by_ref().collect();
        prop_assert!(reader.next().is_none());
        let ended = match read.last() {
            Some(Ok(event)) => event.kind == EventKind::StreamEnd,
            Some(Err(_)) => true,
            None => false,
        };
        prop_assert!(ended);
        for event in read.iter().filter_map(|event| event.as_ref().ok()) {
            prop_assert!(text.is_char_boundary(event.start.offset));
            prop_assert!(text.is_char_boundary(event.end.offset));
            prop_assert!(event.start.offset <= event.end.offset);
        }
        match read.last() {
            Some(Err(
                ReadError::Scanner { problem_mark, context, .. }
                | ReadError::Parser { problem_mark, context, .. },
            )) => {
                prop_assert!(text.is_char_boundary(problem_mark.offset));
                if let Some(context) = context {
                    prop_assert!(text.is_char_boundary(context.mark.offset));
                }
            }
            Some(Err(ReadError::Reader { offset, .. })) => {
                prop_assert!(text.is_char_boundary(*offset));
            }
            _ => {}
        }
    }
}

/// Reads `text` to the end of its stream or to its error.
fn read(text: &str) -> Vec<Result<Event, ReadError>> {
    Reader::new(text).collect()
}
