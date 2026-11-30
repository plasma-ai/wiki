//! The YAML reader, which the probe answers for as the list of events the
//! oracle's loader reads from a text.

use std::any;
use std::string::FromUtf8Error;

use serde_json::Value;
use serde_json::json;
use wiki_yaml::Event;
use wiki_yaml::EventKind;
use wiki_yaml::Mark;
use wiki_yaml::ReadContext;
use wiki_yaml::ReadError;
use wiki_yaml::Reader;
use wiki_yaml::ScalarStyle;
use wiki_yaml::TagText;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The mark that may open a text to state its encoding, which libyaml reads
/// past before it counts an index.
const BYTE_ORDER_MARK: char = '\u{feff}';

/// The entries.
pub(super) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "yaml_events",
    home: any::type_name::<Reader<'_>>,
    answer: yaml_events,
}];

/// Returns each event of the text as a list of the name of its Python class,
/// its two marks and what it carries, and in place of the event the reader
/// does not give, its error as a list of the name of the exception and its
/// fields.
///
/// The oracle's loader decodes the texts of an event as it makes the event,
/// in the order the event lists them, so the first tag or directive prefix
/// that is no UTF-8 ends the list with the decode error.
fn yaml_events(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let bom = if text.starts_with(BYTE_ORDER_MARK) {
        BYTE_ORDER_MARK.len_utf8()
    } else {
        0
    };
    let index = |mark: Mark| {
        json!([
            text[bom..mark.offset].chars().count(),
            mark.line,
            mark.column
        ])
    };
    let mut events = Vec::new();
    for event in Reader::new(text) {
        let listed = match event {
            Ok(event) => listed(&event, index),
            Err(error) => Err(failed(&error, index)),
        };
        match listed {
            Ok(listed) => events.push(listed),
            Err(error) => {
                events.push(error);
                break;
            }
        }
    }
    Ok(ProbeOutcome::Returned(Value::Array(events)))
}

/// Returns an event as the list of the name of its Python class, its two
/// marks and what it carries, or the decode error of its first text that is
/// no UTF-8.
fn listed(event: &Event, index: impl Fn(Mark) -> Value) -> Result<Value, Value> {
    let marks = [index(event.start), index(event.end)];
    let listed = match &event.kind {
        EventKind::StreamStart => json!(["StreamStartEvent", marks[0], marks[1]]),
        EventKind::StreamEnd => json!(["StreamEndEvent", marks[0], marks[1]]),
        EventKind::DocumentStart {
            explicit,
            version,
            tags,
        } => {
            let mut pairs = Vec::new();
            for tag in tags {
                pairs.push(json!([tag.handle, text(&tag.prefix)?]));
            }
            let version = version.map(|version| json!([version.major, version.minor]));
            let tags = (!pairs.is_empty()).then_some(pairs);
            json!([
                "DocumentStartEvent",
                marks[0],
                marks[1],
                explicit,
                version,
                tags
            ])
        }
        EventKind::DocumentEnd { explicit } => {
            json!(["DocumentEndEvent", marks[0], marks[1], explicit])
        }
        EventKind::Alias { anchor } => json!(["AliasEvent", marks[0], marks[1], anchor]),
        EventKind::Scalar {
            anchor,
            tag,
            value,
            plain_implicit,
            quoted_implicit,
            style,
        } => {
            let tag = tag.as_ref().map(text).transpose()?;
            let implicit = [plain_implicit, quoted_implicit];
            let style = match style {
                ScalarStyle::Plain => "",
                ScalarStyle::SingleQuoted => "'",
                ScalarStyle::DoubleQuoted => "\"",
                ScalarStyle::Literal => "|",
                ScalarStyle::Folded => ">",
            };
            json!([
                "ScalarEvent",
                marks[0],
                marks[1],
                anchor,
                tag,
                implicit,
                style,
                value
            ])
        }
        EventKind::SequenceStart {
            anchor,
            tag,
            implicit,
            flow,
        } => {
            let tag = tag.as_ref().map(text).transpose()?;
            json!([
                "SequenceStartEvent",
                marks[0],
                marks[1],
                anchor,
                tag,
                implicit,
                flow
            ])
        }
        EventKind::SequenceEnd => json!(["SequenceEndEvent", marks[0], marks[1]]),
        EventKind::MappingStart {
            anchor,
            tag,
            implicit,
            flow,
        } => {
            let tag = tag.as_ref().map(text).transpose()?;
            json!([
                "MappingStartEvent",
                marks[0],
                marks[1],
                anchor,
                tag,
                implicit,
                flow
            ])
        }
        EventKind::MappingEnd => json!(["MappingEndEvent", marks[0], marks[1]]),
    };
    Ok(listed)
}

/// Returns a tag or a directive prefix, or the decode error of one that is no
/// UTF-8, as the name of the exception, the bytes, and the start and end of
/// the first bytes that are not.
fn text(tag: &TagText) -> Result<&str, Value> {
    match tag {
        TagText::Text(text) => Ok(text),
        TagText::Undecodable(error) => Err(undecodable(error)),
    }
}

/// Returns a decode error as the name of the exception and its fields.
fn undecodable(error: &FromUtf8Error) -> Value {
    let bytes = error.as_bytes();
    let start = error.utf8_error().valid_up_to();
    // The decoder ends the bytes it names at the end of a sequence the text
    // cuts short.
    let end = error
        .utf8_error()
        .error_len()
        .map_or(bytes.len(), |length| start + length);
    json!(["UnicodeDecodeError", bytes, start, end])
}

/// Returns an error of the reader as the name of the exception the oracle's
/// loader raises and its fields, with `-1` for a character the reader names
/// none of.
fn failed(error: &ReadError, index: impl Fn(Mark) -> Value) -> Value {
    let context = |context: &Option<ReadContext>| match context {
        Some(context) => [json!(context.text), index(context.mark)],
        None => [Value::Null, Value::Null],
    };
    match error {
        ReadError::Reader {
            problem,
            offset,
            value,
        } => {
            let value = value.map_or(-1, i64::from);
            json!(["ReaderError", problem, offset, value])
        }
        ReadError::Scanner {
            problem,
            problem_mark,
            context: read,
        } => {
            let [text, mark] = context(read);
            json!(["ScannerError", problem, index(*problem_mark), text, mark])
        }
        ReadError::Parser {
            problem,
            problem_mark,
            context: read,
        } => {
            let [text, mark] = context(read);
            json!(["ParserError", problem, index(*problem_mark), text, mark])
        }
        ReadError::Memory => json!(["MemoryError"]),
    }
}
