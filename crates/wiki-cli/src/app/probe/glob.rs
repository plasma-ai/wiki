//! Exclusion patterns and glob matching.
//!
//! A compiled glob is a tree, so `translate` compares its match on a path
//! with Python's `re.match` on the translated pattern.

use std::any;

use serde_json::Value;
use wiki_core::exclusion::Exclusions;
use wiki_core::glob;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::format::patterns::gateway;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(super) const ENTRIES: &[ProbeEntry] = &[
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

pub(super) const PATTERNS: &[PatternEntry] = &[
    gateway!(GLOB_STAR_RUN, wiki_core::glob::STAR_RUN, [Finditer]),
    gateway!(GLOB_SET_OPERATOR, wiki_core::glob::SET_OPERATOR, [Finditer]),
];

/// Returns the literal text and floating flag, or null for a wildcard pattern.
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

/// Returns the first pattern excluding each path, or null if none applies.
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
