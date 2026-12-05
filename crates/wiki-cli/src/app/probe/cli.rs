//! The patterns of the command line itself, each under the name its row of
//! `parity/format_map.toml` states.

use crate::app::clock;
use crate::app::probe::PatternEntry;
use crate::app::probe::format::patterns;
use crate::app::probe::format::patterns::Operation;
use crate::app::read;

/// The entries, with the operations v1 calls on each pattern.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[
    PatternEntry {
        name: "PINNED_INSTANT",
        home: "wiki_cli::app::clock::PINNED_INSTANT",
        text: Some(|| clock::PINNED_INSTANT.as_str()),
        flags: || clock::PINNED_INSTANT.flags(),
        operations: &[Operation::Fullmatch],
        answer: |arguments| {
            patterns::operated(&clock::PINNED_INSTANT, &[Operation::Fullmatch], arguments)
        },
    },
    PatternEntry {
        name: "INTEGER",
        home: "wiki_cli::app::read::INTEGER",
        text: Some(|| read::INTEGER.as_str()),
        flags: || read::INTEGER.flags(),
        operations: &[Operation::Fullmatch],
        answer: |arguments| patterns::operated(&read::INTEGER, &[Operation::Fullmatch], arguments),
    },
];
