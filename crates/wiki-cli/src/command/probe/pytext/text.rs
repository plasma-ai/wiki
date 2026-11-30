//! Python's `str` for text the engine does not control, `textwrap.dedent`,
//! and v1's `split_lines`.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_pytext::text;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The entries: v1's function under the name its row of the format map
/// states, then Python's own in the order of the reference side's names.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "split_lines",
        home: || any::type_name_of_val(&text::split_lines),
        answer: |arguments| {
            on_text(arguments, |text| {
                json!(Vec::from_iter(text::split_lines(text)))
            })
        },
    },
    ProbeEntry {
        name: "str_strip",
        home: || any::type_name_of_val(&text::strip),
        answer: |arguments| on_chars(arguments, text::strip, text::strip_chars),
    },
    ProbeEntry {
        name: "str_lstrip",
        home: || any::type_name_of_val(&text::lstrip),
        answer: |arguments| on_chars(arguments, text::lstrip, text::lstrip_chars),
    },
    ProbeEntry {
        name: "str_rstrip",
        home: || any::type_name_of_val(&text::rstrip),
        answer: |arguments| on_chars(arguments, text::rstrip, text::rstrip_chars),
    },
    ProbeEntry {
        name: "str_split",
        home: || any::type_name_of_val(&text::split),
        answer: |arguments| on_text(arguments, |text| json!(Vec::from_iter(text::split(text)))),
    },
    ProbeEntry {
        name: "str_splitlines",
        home: || any::type_name_of_val(&text::splitlines),
        answer: |arguments| {
            on_text(arguments, |text| {
                json!(Vec::from_iter(text::splitlines(text)))
            })
        },
    },
    ProbeEntry {
        name: "str_expandtabs",
        home: || any::type_name_of_val(&text::expandtabs),
        answer: expandtabs,
    },
    ProbeEntry {
        name: "str_lower",
        home: || any::type_name_of_val(&text::lower),
        answer: |arguments| on_text(arguments, |text| json!(text::lower(text))),
    },
    ProbeEntry {
        name: "str_casefold",
        home: || any::type_name_of_val(&text::casefold),
        answer: |arguments| on_text(arguments, |text| json!(text::casefold(text))),
    },
    ProbeEntry {
        name: "str_isalpha",
        home: || any::type_name_of_val(&text::isalpha),
        answer: |arguments| on_text(arguments, |text| json!(text::isalpha(text))),
    },
    ProbeEntry {
        name: "str_isalnum",
        home: || any::type_name_of_val(&text::isalnum),
        answer: |arguments| on_text(arguments, |text| json!(text::isalnum(text))),
    },
    ProbeEntry {
        name: "str_isidentifier",
        home: || any::type_name_of_val(&text::isidentifier),
        answer: |arguments| on_text(arguments, |text| json!(text::isidentifier(text))),
    },
    ProbeEntry {
        name: "str_isprintable",
        home: || any::type_name_of_val(&text::isprintable),
        answer: |arguments| on_text(arguments, |text| json!(text::isprintable(text))),
    },
    ProbeEntry {
        name: "textwrap_dedent",
        home: || any::type_name_of_val(&text::dedent),
        answer: |arguments| on_text(arguments, |text| json!(text::dedent(text))),
    },
    ProbeEntry {
        name: "str_len",
        home: || any::type_name_of_val(&text::len),
        answer: |arguments| on_text(arguments, |text| json!(text::len(text))),
    },
    ProbeEntry {
        name: "str_slice",
        home: || any::type_name_of_val(&text::offset),
        answer: slice,
    },
];

fn expandtabs(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let tabsize = arguments.count("tabsize")?;
    Ok(ProbeOutcome::Returned(Value::String(
        text::expandtabs(text, tabsize).into_owned(),
    )))
}

/// Answers `text[start:stop]`, which is empty where `stop` comes before
/// `start`.
fn slice(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let start = text::offset(text, arguments.count("start")?);
    let stop = text::offset(text, arguments.count("stop")?).max(start);
    Ok(ProbeOutcome::Returned(json!(&text[start..stop])))
}

/// Answers with what `answer` makes of the one argument, `text`.
fn on_text(
    arguments: &mut Arguments<'_>,
    answer: impl FnOnce(&str) -> Value,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(ProbeOutcome::Returned(answer(text)))
}

/// Answers a strip of `text`: of white space where `chars` is `None`, as
/// `strip` does, and of the characters of `chars` otherwise, as `with_chars`
/// does.
fn on_chars(
    arguments: &mut Arguments<'_>,
    strip: fn(&str) -> &str,
    with_chars: for<'a> fn(&'a str, &str) -> &'a str,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let stripped = match arguments.optional_text("chars")? {
        None => strip(text),
        Some(chars) => with_chars(text, chars),
    };
    Ok(ProbeOutcome::Returned(json!(stripped)))
}
