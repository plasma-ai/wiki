//! The globs of a wiki's exclude patterns, and the pattern that excludes a
//! path, each under the name its row of `parity/format_map.toml` states.
//!
//! A glob is a tree, not the text of a regex, so `translate` answers whether
//! the glob matches a path: what v1's regex for it gives `re.match`.

use std::any;

use serde_json::Value;
use wiki_core::exclusion::Exclusions;
use wiki_core::glob;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::format::patterns;
use crate::app::probe::format::patterns::Operation;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// The entries, in the order of the format map.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "translate",
        home: || any::type_name_of_val(&glob::translate),
        answer: |arguments| {
            let pattern = arguments.text("pattern")?;
            let path = arguments.text("path")?;
            Ok(ProbeOutcome::Returned(Value::Bool(
                glob::translate(pattern).is_match(path),
            )))
        },
    },
    ProbeEntry {
        name: "literal",
        home: || any::type_name_of_val(&glob::literal),
        answer: literal,
    },
    ProbeEntry {
        name: "exclusion_verdict",
        home: || any::type_name_of_val(&Exclusions::excluded_by),
        answer: exclusion_verdict,
    },
];

/// The patterns, with the operations v1 calls on each.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[
    PatternEntry {
        name: "GLOB_STAR_RUN",
        home: "wiki_core::glob::STAR_RUN",
        text: Some(|| glob::STAR_RUN.as_str()),
        flags: || glob::STAR_RUN.flags(),
        operations: &[Operation::Finditer],
        answer: |arguments| patterns::operated(&glob::STAR_RUN, &[Operation::Finditer], arguments),
    },
    PatternEntry {
        name: "GLOB_SET_OPERATOR",
        home: "wiki_core::glob::SET_OPERATOR",
        text: Some(|| glob::SET_OPERATOR.as_str()),
        flags: || glob::SET_OPERATOR.flags(),
        operations: &[Operation::Finditer],
        answer: |arguments| {
            patterns::operated(&glob::SET_OPERATOR, &[Operation::Finditer], arguments)
        },
    },
];

/// Answers the text of the glob `pattern` and whether it floats, as a tuple,
/// or `None` for a glob that holds a wildcard.
fn literal(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let literal = glob::literal(arguments.text("pattern")?);
    let answer = literal.map_or(Value::Null, |literal| {
        probe::tuple(vec![
            Value::from(literal.text),
            Value::Bool(literal.floating),
        ])
    });
    Ok(ProbeOutcome::Returned(answer))
}

/// Answers the pattern of `patterns`, a wiki's exclude patterns in their
/// order, that excludes each path of `paths`, or `None` where none does.
fn exclusion_verdict(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let patterns = arguments.texts("patterns")?;
    let paths = arguments.texts("paths")?;
    let exclusions = Exclusions::new(patterns.into_iter().map(str::to_owned).collect());
    let verdicts: Vec<Value> = paths
        .into_iter()
        .map(|path| {
            exclusions
                .excluded_by(path)
                .map_or(Value::Null, Value::from)
        })
        .collect();
    Ok(ProbeOutcome::Returned(Value::Array(verdicts)))
}
