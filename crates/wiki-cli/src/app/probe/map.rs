//! Map and index delimiter patterns.

use crate::app::probe::PatternEntry;
use crate::app::probe::format::patterns::gateway;

pub(super) const PATTERNS: &[PatternEntry] = &[
    gateway!(LINK_ROW_SHAPE, wiki_core::marker::LINK_ROW_SHAPE, [Match]),
    gateway!(CATEGORY_LABEL, wiki_core::map::CATEGORY_LABEL, [Match]),
];
