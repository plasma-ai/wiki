//! The patterns of `map` and of the checks of an index's delimiter, each
//! under the name its row of `parity/format_map.toml` states.

use wiki_core::map;
use wiki_core::marker;

use crate::app::probe::PatternEntry;
use crate::app::probe::format::patterns;
use crate::app::probe::format::patterns::Operation;

/// The patterns, with the operations v1 calls on each.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[
    PatternEntry {
        name: "LINK_ROW_SHAPE",
        home: "wiki_core::marker::LINK_ROW_SHAPE",
        text: Some(|| marker::LINK_ROW_SHAPE.as_str()),
        flags: || marker::LINK_ROW_SHAPE.flags(),
        operations: &[Operation::Match],
        answer: |arguments| {
            patterns::operated(&marker::LINK_ROW_SHAPE, &[Operation::Match], arguments)
        },
    },
    PatternEntry {
        name: "CATEGORY_LABEL",
        home: "wiki_core::map::CATEGORY_LABEL",
        text: Some(|| map::CATEGORY_LABEL.as_str()),
        flags: || map::CATEGORY_LABEL.flags(),
        operations: &[Operation::Match],
        answer: |arguments| {
            patterns::operated(&map::CATEGORY_LABEL, &[Operation::Match], arguments)
        },
    },
];
