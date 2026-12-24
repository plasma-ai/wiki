//! Owned YAML events, source positions and failures at the reader boundary.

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

/// Reads a complete stream, including its two boundary events.
fn read(text: &str) -> TestResult<Vec<Event>> {
    let mut reader = Reader::new(text);
    let events = reader.by_ref().collect::<Result<Vec<_>, _>>()?;
    assert_eq!(events[0].kind, EventKind::StreamStart);
    assert_eq!(
        events.last().expect("stream end").kind,
        EventKind::StreamEnd
    );
    assert!(reader.next().is_none());
    Ok(events)
}

/// A byte offset and the corresponding zero-based line and column.
fn mark(offset: usize, line: usize, column: usize) -> Mark {
    Mark {
        offset,
        line,
        column,
    }
}

/// Returns decoded scalars with the spans of their original spellings.
fn scalars(events: &[Event]) -> Vec<(&str, Mark, Mark)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Scalar { value, .. } => Some((value.as_str(), event.start, event.end)),
            _ => None,
        })
        .collect()
}

/// Checks that the decoded value and alias outlive the reader and its input.
#[test]
fn owned_scalars_keep_text_past_nul_and_point_to_their_source() -> TestResult {
    const SOURCE: &str = "\u{feff}é: &k \"a\\0中\"\r\nß: *k";
    let text = String::from(SOURCE);
    let events = read(&text)?;
    drop(text);

    assert_eq!(events[0].start, mark(3, 0, 0));
    assert_eq!(
        scalars(&events),
        [
            ("é", mark(3, 0, 0), mark(5, 0, 1)),
            ("a\0中", mark(7, 0, 3), mark(18, 0, 12)),
            ("ß", mark(20, 1, 0), mark(22, 1, 1)),
        ]
    );
    let value = &events[4];
    assert_eq!(
        &SOURCE[value.start.offset..value.end.offset],
        r#"&k "a\0中""#
    );
    assert!(matches!(&value.kind, EventKind::Scalar {
        anchor: Some(anchor), style: ScalarStyle::DoubleQuoted, ..
    } if anchor == "k"));
    let alias = &events[6];
    assert_eq!(&SOURCE[alias.start.offset..alias.end.offset], "*k");
    assert!(matches!(&alias.kind, EventKind::Alias { anchor } if anchor == "k"));
    Ok(())
}

/// Checks that empty input does not produce an empty document.
#[test]
fn empty_stream_has_no_document() -> TestResult {
    assert_eq!(read("")?.len(), 2);
    Ok(())
}

/// Checks that decoding preserves the style and only keeps real line breaks.
#[test_case("null", ScalarStyle::Plain, "null" ; "plain text stays unresolved")]
#[test_case("'it''s'", ScalarStyle::SingleQuoted, "it's" ; "doubled quote")]
#[test_case(r#""\x41""#, ScalarStyle::DoubleQuoted, "A" ; "hex escape")]
#[test_case("|\n  a\n  b", ScalarStyle::Literal, "a\nb" ; "literal break")]
#[test_case(">\n  a\n  b", ScalarStyle::Folded, "a b" ; "folded break")]
#[test_case("|\n  a\n", ScalarStyle::Literal, "a\n" ; "literal with final break")]
#[test_case(">\n  a\n", ScalarStyle::Folded, "a\n" ; "folded with final break")]
fn scalar_at_end_of_input_keeps_its_style(
    text: &str,
    style: ScalarStyle,
    value: &str,
) -> TestResult {
    let events = read(text)?;
    assert_eq!(
        events[2].kind,
        EventKind::Scalar {
            anchor: None,
            tag: None,
            value: value.to_owned(),
            plain_implicit: style == ScalarStyle::Plain,
            quoted_implicit: style != ScalarStyle::Plain,
            style,
        }
    );
    assert_eq!(events[3].kind, EventKind::DocumentEnd { explicit: false });
    Ok(())
}

/// A tagged block collection with a nested flow mapping and an alias.
const COLLECTIONS: &str =
    "%YAML 1.1\n%TAG !e! tag:e,2000:\n%TAG !bad! tag:%ED%A0%80\n--- !e!x &a\n- {k: [*a]}\n...\n";

/// Checks that an unused prefix keeps its bytes and the used handle expands.
#[test]
fn document_directives_preserve_order_and_expand_the_used_handle() -> TestResult {
    let kinds: Vec<_> = read(COLLECTIONS)?
        .into_iter()
        .map(|event| event.kind)
        .collect();
    let prefix = String::from_utf8(b"tag:\xED\xA0\x80".to_vec()).expect_err("surrogate");
    assert_eq!(
        kinds[1],
        EventKind::DocumentStart {
            explicit: true,
            version: Some(VersionDirective { major: 1, minor: 1 }),
            tags: vec![
                TagDirective {
                    handle: "!e!".to_owned(),
                    prefix: TagText::Text("tag:e,2000:".to_owned()),
                },
                TagDirective {
                    handle: "!bad!".to_owned(),
                    prefix: TagText::Undecodable(prefix),
                },
            ],
        }
    );
    assert_eq!(
        kinds[2],
        EventKind::SequenceStart {
            anchor: Some("a".to_owned()),
            tag: Some(TagText::Text("tag:e,2000:x".to_owned())),
            implicit: false,
            flow: false,
        }
    );
    assert_eq!(
        kinds[3],
        EventKind::MappingStart {
            anchor: None,
            tag: None,
            flow: true,
            implicit: true,
        }
    );
    assert_eq!(
        kinds[5],
        EventKind::SequenceStart {
            anchor: None,
            tag: None,
            flow: true,
            implicit: true,
        }
    );
    assert_eq!(
        kinds[7..],
        [
            EventKind::SequenceEnd,
            EventKind::MappingEnd,
            EventKind::SequenceEnd,
            EventKind::DocumentEnd { explicit: true },
            EventKind::StreamEnd,
        ]
    );
    Ok(())
}

/// Checks that an undecodable tag keeps its node and a NUL ends only the next tag.
#[test]
fn invalid_tag_bytes_do_not_end_the_stream() -> TestResult {
    let events = read("[&x 1, &x !<%C0%80> 2, !<a%00b> c]")?;
    let bytes = String::from_utf8(vec![0xC0, 0x80]).expect_err("overlong NUL");
    assert_eq!(
        events[4].kind,
        EventKind::Scalar {
            anchor: Some("x".to_owned()),
            tag: Some(TagText::Undecodable(bytes)),
            value: "2".to_owned(),
            plain_implicit: false,
            quoted_implicit: false,
            style: ScalarStyle::Plain,
        }
    );
    assert!(matches!(&events[5].kind, EventKind::Scalar {
        tag: Some(TagText::Text(tag)), value, ..
    } if tag == "a" && value == "c"));
    Ok(())
}

/// Checks that the first error ends the stream and identifies the source in libyaml's words.
#[test_case(
    "\u{feff}é: \u{1}", 0,
    &ReadError::Reader {
        problem: "control characters are not allowed".to_owned(),
        offset: 7, value: Some(1),
    },
    "control characters are not allowed at byte 7" ; "raw control"
)]
#[test_case(
    "\u{feff}# é\r\n\"\\x", 1,
    &ReadError::Scanner {
        problem: "did not find expected hexdecimal number".to_owned(),
        problem_mark: mark(12, 1, 3),
        context: Some(ReadContext {
            text: "while parsing a quoted scalar".to_owned(),
            mark: mark(9, 1, 0),
        }),
    },
    "did not find expected hexdecimal number at line 2, column 4" ; "incomplete escape"
)]
#[test_case(
    "%YAML 1.3\n---\n", 1,
    &ReadError::Parser {
        problem: "found incompatible YAML document".to_owned(),
        problem_mark: mark(0, 0, 0), context: None,
    },
    "found incompatible YAML document at line 1, column 1" ; "unsupported version"
)]
#[test_case(
    "\u{feff}é: [中", 6,
    &ReadError::Parser {
        problem: "did not find expected ',' or ']'".to_owned(),
        problem_mark: mark(11, 1, 0),
        context: Some(ReadContext {
            text: "while parsing a flow sequence".to_owned(),
            mark: mark(7, 0, 3),
        }),
    },
    "did not find expected ',' or ']' at line 2, column 1" ; "unfinished collection"
)]
fn first_error_is_terminal(
    text: &str,
    preceding: usize,
    expected: &ReadError,
    message: &str,
) -> TestResult {
    let mut reader = Reader::new(text);
    for _ in 0..preceding {
        reader.next().expect("event before the error")?;
    }
    let error = reader
        .next()
        .expect("terminal item")
        .expect_err("invalid YAML");
    assert!(reader.next().is_none());
    drop(reader);
    assert_eq!(&error, expected);
    assert_eq!(error.to_string(), message);
    Ok(())
}

/// Checks that a simple key fits up to 1,024 code points at every UTF-8 width.
#[test_case("a" ; "one byte")]
#[test_case("é" ; "two bytes")]
#[test_case("中" ; "three bytes")]
#[test_case("😀" ; "four bytes")]
fn simple_key_limit_counts_code_points(unit: &str) -> TestResult {
    let key = unit.repeat(1024);
    let events = read(&format!("{key}: x"))?;
    let end = key.len();
    assert_eq!(
        scalars(&events),
        [
            (key.as_str(), mark(0, 0, 0), mark(end, 0, 1024)),
            ("x", mark(end + 2, 0, 1026), mark(end + 3, 0, 1027)),
        ]
    );

    let longer = unit.repeat(1025);
    let text = format!("{longer}: x");
    let error = Reader::new(&text).find_map(Result::err);
    assert_eq!(
        error,
        Some(ReadError::Scanner {
            problem: "mapping values are not allowed in this context".to_owned(),
            problem_mark: mark(longer.len(), 0, 1025),
            context: None,
        })
    );
    Ok(())
}

/// Checks that the raw buffer can split a four-byte key at any interior byte.
#[test_case(1 ; "one byte before refill")]
#[test_case(2 ; "two bytes before refill")]
#[test_case(3 ; "three bytes before refill")]
fn split_character_survives_a_refill(before: usize) -> TestResult {
    const RAW_BUFFER: usize = 16_384;
    let key = RAW_BUFFER - before;
    let text = format!("#{}\n😀: 中\n", "x".repeat(key - 2));
    assert_eq!(
        scalars(&read(&text)?),
        [
            ("😀", mark(key, 1, 0), mark(key + 4, 1, 1)),
            ("中", mark(key + 6, 1, 3), mark(key + 9, 1, 4)),
        ]
    );
    Ok(())
}

/// Checks that moving a live reader and dropping it at each boundary are safe under Miri.
#[test]
fn reader_can_move_and_stop_between_events() -> TestResult {
    drop(Reader::new(COLLECTIONS));
    for (stop, event) in read(COLLECTIONS)?.into_iter().enumerate() {
        let mut reader = Box::new(Reader::new(COLLECTIONS));
        reader.by_ref().take(stop).for_each(drop);
        let mut moved = *reader;
        assert_eq!(moved.next(), Some(Ok(event)));
    }
    Ok(())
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

    /// Checks that every span can slice its input and only one item ends a stream.
    #[test]
    fn arbitrary_streams_have_sliceable_marks_and_one_end(
        pieces in prop::collection::vec(
            prop_oneof![
                3 => prop::sample::select(vec![
                    "- ", "? ", ": ", ":", ", ", "[", "]", "{", "}", "#", "&a ", "*a",
                    "!e!x ", "!<%C0%80> ", "%TAG !e! tag:e,2000:\n", "%YAML 1.1\n", "--- ", "...",
                    "|", ">-", "'", "\"", "\\", "\\x4", "\n", "  ", "\t", "\r", "\r\n",
                    "\u{85}", "\u{2028}", "\u{2029}", "\u{feff}", "\0", "\u{1}", "a", "é", "中", "😀",
                ]).prop_map(str::to_owned),
                1 => any::<char>().prop_map(String::from),
            ],
            0..32,
        ),
    ) {
        let text = pieces.concat();
        let mut reader = Reader::new(&text);
        loop {
            match reader.next().expect("stream end or error") {
                Ok(event) => {
                    prop_assert!(text.get(event.start.offset..event.end.offset).is_some());
                    if event.kind != EventKind::StreamEnd {
                        continue;
                    }
                }
                Err(ReadError::Reader { offset, .. }) => prop_assert!(text.is_char_boundary(offset)),
                Err(
                    ReadError::Scanner { problem_mark, context, .. }
                    | ReadError::Parser { problem_mark, context, .. },
                ) => {
                    prop_assert!(text.is_char_boundary(problem_mark.offset));
                    if let Some(context) = context {
                        prop_assert!(text.is_char_boundary(context.mark.offset));
                    }
                }
                Err(ReadError::Memory) => (),
            }
            break;
        }
        prop_assert!(reader.next().is_none());
    }
}
