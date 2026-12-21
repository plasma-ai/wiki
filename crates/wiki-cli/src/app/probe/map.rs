//! The patterns of `map` and of the checks of an index's delimiter, each
//! under the name its row of the format map states.

use crate::app::probe::PatternEntry;
use crate::app::probe::format::patterns::gateway;

/// The patterns, with the operations v1 calls on each.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[
    gateway!(LINK_ROW_SHAPE, wiki_core::marker::LINK_ROW_SHAPE, [Match]),
    gateway!(CATEGORY_LABEL, wiki_core::map::CATEGORY_LABEL, [Match]),
];
