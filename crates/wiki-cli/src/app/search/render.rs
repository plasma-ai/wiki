//! Output of page searches and searches with evidence.

use std::fmt::Write as _;

use wiki_core::evidence::EvidenceHit;
use wiki_core::evidence::PageMeta;
use wiki_core::evidence::Passage;
use wiki_core::evidence::enforce_byte_budget;
use wiki_core::retrieval;
use wiki_core::search::EvidenceReport;
use wiki_core::search::Found;
use wiki_core::search::QueryMode;
use wiki_pytext::json;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;
use wiki_pytext::text;

use super::SearchArgs;
use crate::app::outcome::CommandError;
use crate::app::output::JSON;
use crate::app::output::Output;
use crate::app::output::WriteError;
use crate::app::output::counted_list;

/// Aligns excerpts with the path after the seven-column score and two spaces.
const INDENT: &str = "         ";

/// Prints one snippet per page. JSON always includes the results list.
pub(super) fn pages(output: &mut Output, found: Vec<Found>, json: bool) -> Result<(), WriteError> {
    if json {
        let results = found
            .into_iter()
            .map(|page| {
                Value::Dict(vec![
                    ("path".to_owned(), Value::Str(page.path)),
                    ("snippet".to_owned(), Value::Str(page.snippet)),
                    ("score".to_owned(), Value::Float(page.score)),
                ])
            })
            .collect();
        return output.data(&json::dumps(&counted_list("results", results), JSON));
    }
    for page in found {
        output.data(&format!(
            "{:>7.3}  {}\n{INDENT}{}",
            page.score, page.path, page.snippet
        ))?;
    }
    Ok(())
}

/// Measures the full response, including the final newline, against the byte limit.
pub(super) fn evidence(
    output: &mut Output,
    args: &SearchArgs,
    report: EvidenceReport,
) -> Result<(), CommandError> {
    let render = |hits: &[EvidenceHit], truncated| {
        if args.json {
            let doc = evidence_document(args, hits, report.candidates, report.mode_used, truncated);
            let mut rendered = json::dumps(&doc, JSON);
            rendered.push('\n');
            rendered
        } else {
            evidence_text(args, hits)
        }
    };
    let (mut hits, truncated) = match args.max_bytes {
        None => (report.hits, false),
        Some(budget) => enforce_byte_budget(report.hits, budget.get(), |hits, truncated| {
            render(hits, truncated).len()
        })
        .ok_or_else(|| CommandError::InvalidOptionValue {
            option: "--max-bytes",
            reason: "is too small for the JSON report".to_owned(),
        })?,
    };
    // Relevance decides which hits fit, even when the reader requests date order.
    retrieval::order_hits(&mut hits, report.order_chronologically);
    output.data_text(&render(&hits, truncated))?;
    if truncated
        && !args.json
        && let Some(budget) = args.max_bytes
    {
        output.notice(&format!("Output truncated at {} bytes.", budget.get()))?;
    }
    Ok(())
}

fn evidence_document(
    args: &SearchArgs,
    hits: &[EvidenceHit],
    candidates: usize,
    mode_used: QueryMode,
    truncated: bool,
) -> Value {
    let results = hits
        .iter()
        .map(|hit| {
            let mut fields = vec![
                ("path".to_owned(), Value::Str(hit.path.clone())),
                ("score".to_owned(), Value::Float(hit.score)),
                (
                    "normalized_score".to_owned(),
                    Value::Float(hit.normalized_score),
                ),
            ];
            if args.show_meta {
                fields.push(("meta".to_owned(), metadata(&hit.meta)));
            }
            let passages = hit
                .passages
                .iter()
                .map(|passage| passage_document(passage, args.with_heading))
                .collect();
            fields.push(("passages".to_owned(), Value::List(passages)));
            Value::Dict(fields)
        })
        .collect();
    Value::Dict(vec![
        ("results".to_owned(), Value::List(results)),
        (
            "summary".to_owned(),
            Value::Dict(vec![
                ("results".to_owned(), Value::Int(Int::from(hits.len()))),
                ("candidates".to_owned(), Value::Int(Int::from(candidates))),
                ("mode".to_owned(), Value::Str(mode_used.as_str().to_owned())),
                ("truncated".to_owned(), Value::Bool(truncated)),
            ]),
        ),
    ])
}

fn metadata(meta: &PageMeta) -> Value {
    let mut fields = vec![("title".to_owned(), Value::Str(meta.title.clone()))];
    if let Some(date) = &meta.event_date {
        fields.push(("event_date".to_owned(), Value::Str(date.clone())));
    }
    for (key, timestamp) in [
        ("event_at", meta.event_at),
        ("created_at", meta.created_at),
        ("updated_at", meta.updated_at),
    ] {
        if let Some(timestamp) = timestamp {
            fields.push((key.to_owned(), Value::Int(Int::from(timestamp))));
        }
    }
    Value::Dict(fields)
}

fn passage_document(passage: &Passage, with_heading: bool) -> Value {
    let mut fields = vec![
        (
            "line_start".to_owned(),
            Value::Int(Int::from(passage.span.line_start)),
        ),
        (
            "line_end".to_owned(),
            Value::Int(Int::from(passage.span.line_end)),
        ),
        (
            "byte_start".to_owned(),
            Value::Int(Int::from(passage.span.byte_start)),
        ),
        (
            "byte_end".to_owned(),
            Value::Int(Int::from(passage.span.byte_end)),
        ),
    ];
    if with_heading {
        if let Some(heading) = &passage.heading {
            fields.push(("heading".to_owned(), Value::Str(heading.clone())));
        }
        if let Some(line) = passage.heading_line {
            fields.push(("heading_line".to_owned(), Value::Int(Int::from(line))));
        }
    }
    for (key, value) in [
        ("event_date", &passage.event_date),
        ("match_field", &passage.match_field),
        ("role", &passage.role),
    ] {
        if let Some(value) = value {
            fields.push((key.to_owned(), Value::Str(value.clone())));
        }
    }
    if !passage.resolved_dates.is_empty() {
        let anchors = passage
            .resolved_dates
            .iter()
            .map(|anchor| {
                Value::Dict(vec![
                    ("phrase".to_owned(), Value::Str(anchor.phrase.clone())),
                    ("date".to_owned(), Value::Str(anchor.date.clone())),
                ])
            })
            .collect();
        fields.push(("resolved_dates".to_owned(), Value::List(anchors)));
    }
    fields.push(("text".to_owned(), Value::Str(passage.text.clone())));
    Value::Dict(fields)
}

fn evidence_text(args: &SearchArgs, hits: &[EvidenceHit]) -> String {
    let mut out = String::new();
    for hit in hits {
        let _ = write!(out, "{:>7.3}  {}", hit.score, hit.path);
        if args.show_meta {
            if let Some(date) = &hit.meta.event_date {
                let _ = write!(out, "  [{date}]");
            }
            if !hit.meta.title.is_empty() {
                let _ = write!(out, "  {}", hit.meta.title);
            }
        }
        out.push('\n');
        for passage in &hit.passages {
            let _ = write!(
                out,
                "{INDENT}L{}-{}",
                passage.span.line_start, passage.span.line_end
            );
            if let Some(field) = &passage.match_field {
                let _ = write!(out, " ({field})");
            }
            if let Some(date) = &passage.event_date {
                let _ = write!(out, " [{date}]");
            }
            if args.with_heading
                && let Some(heading) = &passage.heading
            {
                if let Some(line) = passage.heading_line {
                    let _ = write!(out, "  {line}: {heading}");
                } else {
                    let _ = write!(out, "  {heading}");
                }
            }
            out.push('\n');
            for line in text::split_lines(&passage.text) {
                let _ = writeln!(out, "{INDENT}{line}");
            }
            for anchor in &passage.resolved_dates {
                let _ = writeln!(out, "{INDENT}{} = {}", anchor.phrase, anchor.date);
            }
        }
    }
    out
}
