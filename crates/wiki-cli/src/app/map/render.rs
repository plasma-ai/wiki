//! Text and JSON output for `map` summaries.

use std::fmt::Write as _;

use wiki_core::map::MapStat;
use wiki_core::retrieval::EntitySummary;
use wiki_core::retrieval::TopicSummary;
use wiki_pytext::json;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;

use crate::app::output::JSON;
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
pub(super) trait MapEntry {
    const NAME: &'static str;

    fn write_text(&self, out: &mut String);
    fn into_json(self) -> Value;
}

pub(super) fn list<T: MapEntry>(
    output: &mut Output,
    entries: Vec<T>,
    json: bool,
) -> Result<(), WriteError> {
    if json {
        let items = entries.into_iter().map(T::into_json).collect();
        return output.data(&json::dumps(&counted_list(T::NAME, items), JSON));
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

    fn into_json(self) -> Value {
        let mentions = self
            .mentions
            .into_iter()
            .map(|mention| {
                let mut fields = vec![
                    ("path".to_owned(), Value::Str(mention.path)),
                    ("line".to_owned(), Value::Int(Int::from(mention.line))),
                ];
                if let Some(date) = mention.event_date {
                    fields.push(("event_date".to_owned(), Value::Str(date)));
                }
                Value::Dict(fields)
            })
            .collect();
        Value::Dict(vec![
            ("kind".to_owned(), Value::Str(self.kind)),
            ("normalized".to_owned(), Value::Str(self.normalized)),
            ("display".to_owned(), Value::Str(self.display)),
            (
                "mentions_count".to_owned(),
                Value::Int(Int::from(self.mentions_count)),
            ),
            ("mentions".to_owned(), Value::List(mentions)),
        ])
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

    fn into_json(self) -> Value {
        Value::Dict(vec![
            ("term".to_owned(), Value::Str(self.term)),
            ("score".to_owned(), Value::Float(self.score)),
            (
                "occurrences".to_owned(),
                Value::Int(Int::from(self.occurrences)),
            ),
            ("pages".to_owned(), Value::Int(Int::from(self.pages))),
        ])
    }
}
