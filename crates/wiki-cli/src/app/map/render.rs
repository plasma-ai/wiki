//! Text and JSON output for `map` summaries.

use std::fmt::Write as _;

use serde::Serialize;
use wiki_core::map::MapStat;
use wiki_core::retrieval::EntitySummary;
use wiki_core::retrieval::TopicSummary;

use crate::app::output::Output;
use crate::app::output::WriteError;
use crate::app::output::counted_list;
use crate::app::output::plural;

pub(super) fn summary(stat: MapStat) -> String {
    let MapStat {
        lines,
        chars,
        words,
        ..
    } = stat;
    format!(
        "{lines} line{}, {chars} char{}, {words} word{}",
        plural(lines),
        plural(chars),
        plural(words)
    )
}

/// An entity or topic has the same plural name in JSON and in the empty message.
pub(super) trait MapEntry: Serialize {
    const NAME: &'static str;

    fn write_text(&self, out: &mut String);
}

pub(super) fn list<T: MapEntry>(
    output: &mut Output,
    entries: Vec<T>,
    json: bool,
) -> Result<(), WriteError> {
    if json {
        return output.data(&counted_list(T::NAME, &entries));
    }
    if entries.is_empty() {
        return output.data(&format!("No {} found.", T::NAME));
    }
    let mut out = String::new();
    for entry in entries {
        entry.write_text(&mut out);
    }
    output.data_text(&out)
}

impl MapEntry for EntitySummary {
    const NAME: &'static str = "entities";

    fn write_text(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "{:<36}  {:>4} mention{}  [{}]",
            self.display,
            self.mentions_count,
            plural(self.mentions_count),
            self.kind
        );
        for mention in &self.mentions {
            if let Some(date) = &mention.event_date {
                let _ = write!(out, "  {date}");
            }
            let _ = writeln!(out, "  {}:{}", mention.path, mention.line);
        }
    }
}

impl MapEntry for TopicSummary {
    const NAME: &'static str = "topics";

    fn write_text(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "{:<28}  {:>6.3}  ({} occ, {} page{})",
            self.term,
            self.score,
            self.occurrences,
            self.pages,
            plural(self.pages)
        );
    }
}
