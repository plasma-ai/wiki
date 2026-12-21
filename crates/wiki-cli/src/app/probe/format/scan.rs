//! The scans `lint` runs over the lines of a page, each function under the
//! name its row of the format map states.
//!
//! An answer is in Python's shape: the regions of a page as v1's mapping of
//! each directive to its tuples of a first and a last line, with the errors
//! as v1's texts; a set of lines in its marked form; and a control
//! character as the text `U+XXXX`. Where the masked text of
//! `wrapped_marker_lines` has a line its raw text lacks and v1 reads that
//! line of the raw text, which no caller of v1's does, the answer is the
//! `IndexError` v1 raises, and the engine's function is not called.

use std::any;
use std::collections::BTreeSet;

use serde_json::Value;
use serde_json::json;
use wiki_format::Regions;
use wiki_format::patterns;
use wiki_pytext::text;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::TAG;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// The mark of a mapping of Python's.
const MAP: &str = "map";

/// The mark of a set of Python's.
const SET: &str = "set";

/// The entries, in the order of the format map.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "parse_regions",
        home: || any::type_name_of_val(&wiki_format::parse_regions),
        answer: |arguments| {
            // The region probes receive only the mask, so it is their source too.
            let masked = arguments.text("masked")?;
            Ok(ProbeOutcome::Returned(regions(
                &wiki_format::parse_regions(masked, masked),
            )))
        },
    },
    ProbeEntry {
        name: "no_lint_lines",
        home: || any::type_name_of_val(&wiki_format::no_lint_lines),
        answer: |arguments| {
            let masked = arguments.text("masked")?;
            Ok(ProbeOutcome::Returned(set(&wiki_format::no_lint_lines(
                masked, masked,
            ))))
        },
    },
    ProbeEntry {
        name: "escaped_wikilink_lines",
        home: || any::type_name_of_val(&wiki_format::escaped_wikilink_lines),
        answer: |arguments| {
            let masked = arguments.text("masked")?;
            Ok(ProbeOutcome::Returned(json!(
                wiki_format::escaped_wikilink_lines(masked)
            )))
        },
    },
    ProbeEntry {
        name: "hyphen_dangle_lines",
        home: || any::type_name_of_val(&wiki_format::hyphen_dangle_lines),
        answer: |arguments| {
            let masked = arguments.text("masked")?;
            Ok(ProbeOutcome::Returned(json!(
                wiki_format::hyphen_dangle_lines(masked)
            )))
        },
    },
    ProbeEntry {
        name: "wrapped_marker_lines",
        home: || any::type_name_of_val(&wiki_format::wrapped_marker_lines),
        answer: wrapped_marker_lines,
    },
    ProbeEntry {
        name: "control_characters",
        home: || any::type_name_of_val(&wiki_format::control_characters),
        answer: |arguments| {
            let text = arguments.text("text")?;
            let found = wiki_format::control_characters(text)
                .into_iter()
                .map(|found| {
                    let code_point = format!("U+{:04X}", u32::from(found.character));
                    probe::tuple(vec![json!(found.line), Value::from(code_point)])
                })
                .collect();
            Ok(ProbeOutcome::Returned(Value::Array(found)))
        },
    },
];

/// Answers the lines of the wrapped markers, or the `IndexError` v1 raises
/// where it reads a line of `text` past its end: a line of `masked` past the
/// end of `text` that is blank or opens with a list marker.
fn wrapped_marker_lines(
    arguments: &mut Arguments<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let masked = arguments.text("masked")?;
    let text = arguments.text("text")?;
    let past = masked.split('\n').skip(text.split('\n').count());
    if past.into_iter().any(|line| {
        text::strip(line).is_empty()
            || patterns::LIST_MARKER
                .match_start(text::lstrip(line))
                .is_some()
    }) {
        return Ok(ProbeOutcome::Raised {
            exception: PythonException::IndexError,
            text: "list index out of range".to_owned(),
        });
    }
    Ok(ProbeOutcome::Returned(json!(
        wiki_format::wrapped_marker_lines(masked, text)
    )))
}

/// Returns the regions of a page as v1's tuple of a mapping and a list: each
/// directive, in the order its first region closes, to the tuples of the
/// first and the last line of its regions, and the text of each error.
fn regions(regions: &Regions<'_>) -> Value {
    let mut directives: Vec<(&str, Vec<Value>)> = Vec::new();
    for region in &regions.regions {
        let lines = probe::tuple(vec![json!(region.lines.start()), json!(region.lines.end())]);
        match directives
            .iter_mut()
            .find(|(directive, _)| *directive == region.directive)
        {
            Some((_, ranges)) => ranges.push(lines),
            None => directives.push((region.directive, vec![lines])),
        }
    }
    let items: Vec<Value> = directives
        .into_iter()
        .map(|(directive, ranges)| json!([directive, ranges]))
        .collect();
    let errors: Vec<Value> = regions
        .errors
        .iter()
        .map(|error| Value::from(error.to_string()))
        .collect();
    probe::tuple(vec![json!({TAG: MAP, "items": items}), Value::from(errors)])
}

/// Returns a set of lines in its marked form, its members in the order of
/// their JSON text, as the spec states.
pub(in crate::app::probe) fn set(lines: &BTreeSet<usize>) -> Value {
    let mut items: Vec<usize> = lines.iter().copied().collect();
    items.sort_by_cached_key(usize::to_string);
    json!({TAG: SET, "items": items})
}
