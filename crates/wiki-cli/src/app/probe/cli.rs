//! The patterns of the command line itself, each under the name its row of
//! the format map states.

use crate as wiki_cli;
use crate::app::probe::PatternEntry;
use crate::app::probe::format::patterns::gateway;

/// The entries, with the operations v1 calls on each pattern.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[
    gateway!(
        PINNED_INSTANT,
        wiki_cli::app::clock::PINNED_INSTANT,
        [Fullmatch]
    ),
    gateway!(INTEGER, wiki_cli::app::read::INTEGER, [Fullmatch]),
];
