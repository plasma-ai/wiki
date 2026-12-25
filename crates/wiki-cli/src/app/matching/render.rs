//! Line and context output for `match`. A byte limit keeps whole records.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::num::NonZeroUsize;

use wiki_core::Context;
use wiki_core::matching::FileMatch;
use wiki_core::matching::MatchGroup;

use super::MatchArgs;
use crate::app::outcome::CommandError;
use crate::app::output::Output;

/// Counts the entire record, including its separator and final newline.
pub(super) fn matches(
    output: &mut Output,
    args: &MatchArgs,
    files: &[FileMatch],
    context: Context<'_>,
) -> Result<(), CommandError> {
    let budget = args.max_bytes.map_or(usize::MAX, NonZeroUsize::get);
    let mut remaining = budget;
    let mut emit = |record: &str| -> Result<bool, CommandError> {
        context.check_interrupt()?;
        if record.len() > remaining {
            output.notice(&format!("Output truncated at {budget} bytes."))?;
            return Ok(false);
        }
        remaining -= record.len();
        output.data_text(record)?;
        Ok(true)
    };
    let show_lines = args.show_lines();
    let mut seen = BTreeSet::new();
    for (index, file) in files.iter().enumerate() {
        let record = match file {
            FileMatch::Path(path) => format!("{path}\n"),
            FileMatch::LineNumbers { path, lines } => {
                for number in lines {
                    if !emit(&format!("{path}:{number}\n"))? {
                        return Ok(());
                    }
                }
                continue;
            }
            FileMatch::Lines { path, lines } => {
                for (number, line) in lines {
                    if !emit(&format!("{path}:{number}: {line}\n"))? {
                        return Ok(());
                    }
                }
                continue;
            }
            FileMatch::Group(group) if args.lineno => {
                for line in &group.lines {
                    if line.matched && !emit(&format!("{}:{}\n", group.path, line.number))? {
                        return Ok(());
                    }
                }
                continue;
            }
            FileMatch::Group(group) if !show_lines => {
                // Date sorting can separate groups from the same file.
                if !seen.insert(group.path.as_str()) {
                    continue;
                }
                format!("{}\n", group.path)
            }
            FileMatch::Group(group) => group_text(group, args, index, context)?,
        };
        if !emit(&record)? {
            break;
        }
    }
    Ok(())
}

fn group_text(
    group: &MatchGroup,
    args: &MatchArgs,
    index: usize,
    context: Context<'_>,
) -> Result<String, CommandError> {
    let mut out = String::new();
    let has_header = args.with_heading || args.show_meta;
    if index > 0 {
        out.push_str(if has_header { "\n" } else { "--\n" });
    }
    if has_header {
        write_header(&mut out, group);
    }
    for line in &group.lines {
        context.check_interrupt()?;
        let separator = if line.matched { ':' } else { '-' };
        if !has_header {
            let _ = write!(out, "{}{separator}", group.path);
        }
        let _ = write!(out, "{}{separator}", line.number);
        if !has_header || !line.text.is_empty() {
            out.push(' ');
            out.push_str(&line.text);
        }
        out.push('\n');
    }
    Ok(out)
}

fn write_header(out: &mut String, group: &MatchGroup) {
    let _ = write!(out, "{}", group.path);
    if let Some(meta) = &group.meta {
        if let Some(date) = &group.event_date {
            let _ = write!(out, "  {date}");
        }
        if !meta.title.is_empty() {
            let _ = write!(out, "  {}", meta.title);
        }
    }
    out.push('\n');
    // A context window can already include its enclosing heading.
    if let Some((number, heading)) = group.heading.as_deref()
        && group
            .lines
            .first()
            .is_none_or(|line| line.number != *number)
    {
        let _ = writeln!(out, "{number}  {heading}");
    }
}
