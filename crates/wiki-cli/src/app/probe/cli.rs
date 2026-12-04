//! The patterns of the command line itself, each under the name its row of
//! `parity/format_map.toml` states.

use crate::app::probe::PatternEntry;
use crate::app::probe::format::patterns;
use crate::app::probe::format::patterns::Operation;
use crate::config;

/// The entries, with the operations v1 calls on each pattern.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[PatternEntry {
    name: "PINNED_INSTANT",
    home: "wiki_cli::config::PINNED_INSTANT",
    text: Some(|| config::PINNED_INSTANT.as_str()),
    flags: || config::PINNED_INSTANT.flags(),
    operations: &[Operation::Fullmatch],
    answer: |arguments| {
        patterns::operated(&config::PINNED_INSTANT, &[Operation::Fullmatch], arguments)
    },
}];
