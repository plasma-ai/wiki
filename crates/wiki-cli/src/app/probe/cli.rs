//! Command-line argument patterns.

use crate as wiki_cli;
use crate::app::probe::PatternEntry;
use crate::app::probe::format::patterns::gateway;

pub(super) const PATTERNS: &[PatternEntry] = &[
    gateway!(
        PINNED_INSTANT,
        wiki_cli::app::clock::PINNED_INSTANT,
        [Fullmatch]
    ),
    gateway!(INTEGER, wiki_cli::app::read::INTEGER, [Fullmatch]),
];
