//! Output of page searches and searches with evidence.

use std::fmt::Write as _;

use serde::Serialize;
use wiki_core::evidence::EvidenceHit;
use wiki_core::evidence::PageMeta;
use wiki_core::evidence::Passage;
use wiki_core::evidence::SourceSpan;
use wiki_core::evidence::enforce_byte_budget;
use wiki_core::retrieval;
use wiki_core::search::EvidenceReport;
use wiki_core::search::Found;
use wiki_core::search::QueryMode;
use wiki_core::temporal::ResolvedDate;
use wiki_pytext::text;

use super::SearchArgs;
use crate::app::outcome::CommandError;
use crate::app::output::JsonFormat;
use crate::app::output::Output;
use crate::app::output::WriteError;
use crate::app::output::counted_list_json;
use crate::app::output::json_string;

/// Aligns excerpts with the path after the seven-column score and two spaces.
const INDENT: &str = "         ";

/// Prints one snippet per page. JSON always includes the results list.
pub(super) fn pages(
    output: &mut Output,
    found: Vec<Found>,
    format: Option<JsonFormat>,
) -> Result<(), WriteError> {
    if let Some(format) = format {
        return output.data(counted_list_json("results", &found, format));
    }
    for page in found {
        output.data(format!(
            "{:>7.3}  {}\n{INDENT}{}",
            page.score, page.path, page.snippet
        ))?;
    }
    Ok(())
}

/// Post-rendering counts for `WIKI_SEARCH_TRACE` finalization.
pub(super) struct RenderStats {
    pub(super) rendered_pages: usize,
    pub(super) truncated: bool,
}

/// Measures the full response, including the final newline, against the byte limit.
pub(super) fn evidence(
    output: &mut Output,
    args: &SearchArgs,
    report: EvidenceReport,
) -> Result<RenderStats, CommandError> {
    let format = args.json_format();
    let render = |hits: &[EvidenceHit], truncated| {
        if let Some(format) = format {
            let doc = evidence_document(args, hits, report.candidates, report.mode_used, truncated);
            let mut rendered = json_string(&doc, format);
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
    let rendered_pages = hits.len();
    // Relevance decides which hits fit, even when the reader requests date order.
    retrieval::order_hits(&mut hits, report.order_chronologically);
    output.data_text(&render(&hits, truncated))?;
    if truncated
        && !args.json
        && let Some(budget) = args.max_bytes
    {
        output.notice(&format!("Output truncated at {} bytes.", budget.get()))?;
    }
    Ok(RenderStats {
        rendered_pages,
        truncated,
    })
}

#[derive(Serialize)]
struct Document<'a> {
    results: Vec<Hit<'a>>,
    summary: Summary,
}

#[derive(Serialize)]
struct Summary {
    results: usize,
    candidates: usize,
    mode: &'static str,
    truncated: bool,
}

#[derive(Serialize)]
struct Hit<'a> {
    path: &'a str,
    score: f64,
    normalized_score: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    meta: Option<&'a PageMeta>,
    passages: Vec<Excerpt<'a>>,
}

#[derive(Serialize)]
struct Excerpt<'a> {
    #[serde(flatten)]
    span: SourceSpan,
    #[serde(skip_serializing_if = "Option::is_none")]
    heading: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    heading_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_date: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    match_field: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'a str>,
    #[serde(skip_serializing_if = "<[ResolvedDate]>::is_empty")]
    resolved_dates: &'a [ResolvedDate],
    text: &'a str,
}

fn evidence_document<'a>(
    args: &SearchArgs,
    hits: &'a [EvidenceHit],
    candidates: usize,
    mode_used: QueryMode,
    truncated: bool,
) -> Document<'a> {
    let results = hits
        .iter()
        .map(|hit| Hit {
            path: &hit.path,
            score: hit.score,
            normalized_score: hit.normalized_score,
            meta: args.show_meta.then_some(&hit.meta),
            passages: hit
                .passages
                .iter()
                .map(|passage| excerpt(passage, args.with_heading))
                .collect(),
        })
        .collect();
    Document {
        results,
        summary: Summary {
            results: hits.len(),
            candidates,
            mode: mode_used.as_str(),
            truncated,
        },
    }
}

fn excerpt(passage: &Passage, with_heading: bool) -> Excerpt<'_> {
    Excerpt {
        span: passage.span,
        heading: passage.heading.as_deref().filter(|_| with_heading),
        heading_line: passage.heading_line.filter(|_| with_heading),
        event_date: passage.event_date.as_deref(),
        match_field: passage.match_field.as_deref(),
        role: passage.role.as_deref(),
        resolved_dates: &passage.resolved_dates,
        text: &passage.text,
    }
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
