//! Line scans used by `lint`.
//!
//! Replies group regions by directive and pair each control character's
//! line number with its `U+XXXX` spelling.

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
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// Tag for a Python set.
const SET: &str = "set";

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

/// A blank line or list marker beyond the source text makes the Python
/// scanner read past the last line.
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
        return Ok(probe::past_list());
    }
    Ok(ProbeOutcome::Returned(json!(
        wiki_format::wrapped_marker_lines(masked, text)
    )))
}

/// Groups line ranges by directive in the order each directive's first region closes.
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
    probe::tuple(vec![probe::mapping(items), Value::from(errors)])
}

/// Orders set members by their JSON spelling, so line 10 precedes line 2.
pub(in crate::app::probe) fn set(lines: &BTreeSet<usize>) -> Value {
    let mut items: Vec<usize> = lines.iter().copied().collect();
    items.sort_by_cached_key(usize::to_string);
    probe::tagged(SET, items.into_iter().map(Value::from).collect())
}
