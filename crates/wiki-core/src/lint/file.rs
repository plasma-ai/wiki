//! The checks of `lint` that read one file alone: what `update` would
//! rewrite, the `no-lint` regions, the block's fields, the hand-wrap
//! mangles and the control characters of the content, each as v1's helper
//! of the same name makes it.
//!
//! These are the parts of a file's check, v1's helpers: each takes what it
//! reads of the [`CheckedFile`] the plan hands on, or of the caller's mask
//! of its text, so it reads no file and composes no block. The checks keep
//! v1's order inside each helper; the check that runs them in v1's order
//! of a file, [`Checks`](crate::lint::Checks), places the checks of other
//! modules between them and returns the file's
//! [`Findings`](crate::lint::Findings).

use std::collections::BTreeSet;

use wiki_format::Frontmatter;
use wiki_format::IssueCause;
use wiki_format::ReadFieldError;
use wiki_format::Regions;
use wiki_pytext::difflib;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::time::DateTime;

use crate::lint::CheckedFile;
use crate::lint::FileKind;
use crate::lint::Issue;
use crate::lint::IssueKind;
use crate::marker;
use crate::notice;
use crate::notice::Notice;
use crate::plan;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::TimestampPolicy;

/// The fields whose value is text the generated surfaces copy, the heading
/// and the parent's row, v1's `_TEXT_FIELDS`.
const TEXT_FIELDS: [&str; 4] = ["name", "title", "desc", "category"];

/// The fields of a file's stamps, in the order v1 checks them.
const STAMP_FIELDS: [&str; 2] = ["created", "updated"];

/// The directive of a region whose lines the positional checks pass by.
const NO_LINT: &str = "no-lint";

/// The desc a new file is seeded with, which `lint` notes and does not
/// judge.
const PLACEHOLDER_DESC: &str = "...";

/// The remedy for a backslash a double-quoted scalar reads as an escape,
/// v1's `_ESCAPE_ADVICE`.
const ESCAPE_ADVICE: &str = "a backslash starts an escape inside double quotes, so write LaTeX in \
                             single quotes or a block scalar, or double each backslash";

/// The failure of a check of one file, where v1's helper raises.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckFileError {
    /// A reader of the block met a field whose first line holds no colon,
    /// where v1 raises `IndexError`, with Python's words: a closed block
    /// whose body opens with a line of two or three byte order marks, where
    /// each key line is placed on the line above it.
    #[error("list index out of range")]
    NoKeyLine {
        /// The key of the field.
        key: String,
    },
}

impl From<ReadFieldError> for CheckFileError {
    fn from(error: ReadFieldError) -> Self {
        let ReadFieldError::NoKeyLine(key) = error;
        Self::NoKeyLine { key }
    }
}

/// Returns the `requires_update` issue of `file`, the diff of the text
/// `update` would write against the text read, or `None` where the two are
/// equal, as v1's `_diff` does.
///
/// The texts are compared as read, through universal newlines, so a file
/// whose only change is its carriage returns draws no diff: its
/// `crlf_notice` names it. A change the split into lines cannot see, of the
/// final newline, is named as such. The diff's lines are indented under
/// the header line, but for blank lines, which stay empty, and blank lines
/// at its end, which go.
pub fn diff(file: &CheckedFile<'_>) -> Option<Issue> {
    if file.text == file.planned {
        return None;
    }
    let path = file.path.as_str();
    let current: Vec<&str> = text::split_lines(file.text).collect();
    let corrected: Vec<&str> = text::split_lines(file.planned).collect();
    let lines = difflib::unified_diff(&current, &corrected);
    // The two header lines name no file: the issue's own header line names it.
    let mut body = lines.get(2..).unwrap_or_default();
    if body.is_empty() {
        let line = format!("{path}: Requires update (final newline differs)");
        return Some(Issue::new(IssueKind::RequiresUpdate, path, line));
    }
    while let Some((last, rest)) = body.split_last()
        && text::strip(last).is_empty()
    {
        body = rest;
    }
    let indented: Vec<String> = body
        .iter()
        .map(|line| {
            if text::strip(line).is_empty() {
                String::new()
            } else {
                format!("    {line}")
            }
        })
        .collect();
    let line = format!("{path}: Requires update\n{}", indented.join("\n"));
    Some(Issue::new(IssueKind::RequiresUpdate, path, line))
}

/// Returns the lines of `masked`, the file's text as
/// [`wiki_format::mask_code`] masks it, that the well-formed `no-lint`
/// regions hold, each from 1, with the `region_marker` issue of each
/// directive out of its place, as v1's `_lint_regions` does.
///
/// A region a nested start spoils holds no line.
pub fn lint_regions(path: &RelativePath, masked: &str) -> (BTreeSet<usize>, Vec<Issue>) {
    let Regions { regions, errors } = wiki_format::parse_regions(masked);
    let suppressed = regions
        .into_iter()
        .filter(|region| region.directive == NO_LINT)
        .flat_map(|region| region.lines)
        .collect();
    let path = path.as_str();
    let issues = errors
        .iter()
        .map(|error| Issue::new(IssueKind::RegionMarker, path, format!("{path}: {error}")))
        .collect();
    (suppressed, issues)
}

/// Returns the `malformed_frontmatter` issue of a file whose block the
/// planner keeps as it is written, for a mapping whose keys no writer can
/// reach or a block its repair would break, as v1's `_lint_unrepairable`
/// does.
///
/// The verdict is the planner's, so `lint` and `update` judge one pass over
/// the block. A block that is no mapping is the strict reader's finding,
/// which [`lint_block`] reports.
pub fn lint_unrepairable(file: &CheckedFile<'_>) -> Option<Issue> {
    let reason = file
        .refusal
        .filter(|&reason| (reason == plan::UNADDRESSABLE) || (reason == plan::UNREPAIRABLE))?;
    let path = file.path.as_str();
    let line = format!("{path}: Malformed frontmatter ({reason})");
    Some(Issue::new(IssueKind::MalformedFrontmatter, path, line))
}

/// Runs the six checks of the block of `file` in v1's order: its desc, its
/// title under `titles_required`, its stamps under `timestamp`, the strict
/// reader's findings, the control characters of its quoted text fields and
/// its text fields that hold a mapping or a list.
///
/// A file with no closed block draws nothing. The notices are those of the
/// desc, a placeholder or a desc past 500 code points, and a failure keeps
/// those emitted before it.
///
/// # Errors
///
/// Returns [`CheckFileError::NoKeyLine`] where a reader of the desc, the
/// title or a stamp meets a field whose first line holds no colon, as v1
/// raises `IndexError` and ends the command.
pub fn lint_block(
    file: &CheckedFile<'_>,
    titles_required: bool,
    timestamp: &TimestampPolicy,
) -> Run<Vec<Issue>, CheckFileError> {
    let mut notices = Vec::new();
    let result = file.block.map_or(Ok(Vec::new()), |block| {
        lint_fields(
            file.path.as_str(),
            block,
            titles_required,
            timestamp,
            &mut notices,
        )
    });
    Run { result, notices }
}

/// Returns the `missing_period` issue of the row of an index that links
/// `target` as `label` with the description `link_desc`, where the
/// description ends in no period, as v1's `_lint_link_desc` does.
///
/// The caller asks only of a row whose description is authored: where the
/// child holds a real desc, `update` writes it into the row, and the diff
/// shows any drift. An empty description and the placeholder are not
/// judged.
pub fn lint_link_desc(
    path: &RelativePath,
    target: &str,
    label: &str,
    link_desc: &str,
) -> Option<Issue> {
    let joined = wiki_format::join_lines(link_desc);
    if joined.is_empty() || (joined == PLACEHOLDER_DESC) || joined.ends_with('.') {
        return None;
    }
    let path = path.as_str();
    let line = format!("{path}: Missing period in [[{target}|{label}]]");
    let issue = Issue::new(IssueKind::MissingPeriod, path, line)
        .with("target", target)
        .with("label", label);
    Some(issue)
}

/// Returns the hand-wrap mangles of `file`, as v1's `_lint_wrap_mangles`
/// finds them: each `hyphen_dangle`, a line break inside a hyphenated word,
/// and then each `wrapped_marker`, a list marker that opens a line in the
/// middle of a sentence or right under a paragraph's line.
///
/// `masked` is the text as [`wiki_format::mask_code`] masks it, and
/// `suppressed` the lines the `no-lint` regions hold. The scan covers the
/// lines below the block, less `suppressed`, and the lines of the block's
/// `desc` field, whose wrap a folded read of the field cannot see; the rest
/// of the block never wraps. A finding needs the line it pairs with in
/// scope too, the next line for a dangle and the line above for a marker.
pub fn lint_wrap_mangles(
    file: &CheckedFile<'_>,
    masked: &str,
    suppressed: &BTreeSet<usize>,
) -> Vec<Issue> {
    let dangles = wiki_format::hyphen_dangle_lines(masked);
    let markers = wiki_format::wrapped_marker_lines(masked, file.text);
    if dangles.is_empty() && markers.is_empty() {
        return Vec::new();
    }
    // Bound the scope: the desc's lines and the unsuppressed lines below
    // the block.
    let lines: Vec<&str> = masked.split('\n').collect();
    let mut in_scope = file
        .block
        .map(|block| block.field_line_ranges(&lines, &["desc"]))
        .unwrap_or_default();
    let block_end = file.block.map_or(0, block_lines);
    in_scope.extend((block_end + 1..=lines.len()).filter(|line| !suppressed.contains(line)));
    let path = file.path.as_str();
    let mut issues = Vec::new();
    for line in dangles {
        if in_scope.contains(&line) && in_scope.contains(&(line + 1)) {
            let text = format!(
                "{path}: Hyphen dangle (line {line}): the line break splits a hyphenated word; \
                 rejoin the wrapped line"
            );
            issues.push(Issue::new(IssueKind::HyphenDangle, path, text).with("line", line));
        }
    }
    for line in markers {
        if in_scope.contains(&line) && in_scope.contains(&(line - 1)) {
            let text = format!(
                "{path}: Wrapped list marker (line {line}): the line reads as a list item; rejoin \
                 the wrapped line or open a real list after a blank line"
            );
            issues.push(Issue::new(IssueKind::WrappedMarker, path, text).with("line", line));
        }
    }
    issues
}

/// Returns the `content_control_character` notice of `file`, which names
/// the first control character of its authored content and counts the
/// rest, or `None` where the content holds none, as v1's
/// `_lint_content_controls` does.
///
/// Authored content is a page's body less its first heading, and an
/// index's text below its delimiter: the heading and the rows are written
/// from the block's fields, so a control character there is the field's
/// finding. `suppressed` holds the lines the `no-lint` regions hold, which
/// are passed by.
pub fn lint_content_controls(
    file: &CheckedFile<'_>,
    suppressed: &BTreeSet<usize>,
) -> Option<Notice> {
    let found = wiki_format::control_characters(file.text);
    if found.is_empty() {
        return None;
    }
    // Bound the authored lines: below an index's delimiter, or below a
    // page's block but its first heading.
    let lines: Vec<&str> = file.text.split('\n').collect();
    let mut start = file.block.map_or(0, block_lines);
    let mut generated = None;
    match file.kind {
        FileKind::Index => {
            start = (start..lines.len())
                .find(|&index| text::rstrip(lines[index]) == marker::DELIMITER)
                .map_or(lines.len(), |index| index + 1);
        }
        FileKind::Page => {
            let below = lines.get(start..).unwrap_or_default().join("\n");
            if let Some(heading) = wiki_format::find_heading(&below) {
                generated = Some(start + heading.line + 1);
            }
        }
    }
    let mut authored = found.iter().filter(|control| {
        (control.line > start)
            && (Some(control.line) != generated)
            && !suppressed.contains(&control.line)
    });
    let first = authored.next()?;
    Some(Notice::ContentControlCharacter {
        path: file.path.as_str().to_owned(),
        line: first.line,
        character: code_point(first.character),
        count: authored.count() + 1,
    })
}

/// Runs the six checks of `block`, the block of the file `path`, in v1's
/// order, and pushes the desc's notices on `notices`.
fn lint_fields(
    path: &str,
    block: &Frontmatter,
    titles_required: bool,
    timestamp: &TimestampPolicy,
    notices: &mut Vec<Notice>,
) -> Result<Vec<Issue>, CheckFileError> {
    let mut issues = Vec::new();
    issues.extend(lint_desc(path, block, notices)?);
    issues.extend(lint_title(path, block, titles_required)?);
    issues.extend(lint_timestamps(path, block, timestamp)?);
    issues.extend(lint_frontmatter_yaml(path, block));
    issues.extend(lint_field_controls(path, block));
    issues.extend(lint_field_types(path, block));
    Ok(issues)
}

/// Checks that the desc of `block` ends in a period, as v1's `_lint_desc`
/// does, and notes a placeholder desc and one past 500 code points on
/// `notices`.
///
/// An absent or empty desc is the repair's to fill. A plain desc that ends
/// in no period and holds ` #` lost its tail to a YAML comment, which the
/// issue's hint names.
fn lint_desc(
    path: &str,
    block: &Frontmatter,
    notices: &mut Vec<Notice>,
) -> Result<Option<Issue>, CheckFileError> {
    let Some(desc) = block.desc()?.filter(|desc| !desc.is_empty()) else {
        return Ok(None);
    };
    let mut issue = None;
    if desc == PLACEHOLDER_DESC {
        notices.push(Notice::DescMissing {
            path: path.to_owned(),
        });
    } else if !text::strip(&desc).ends_with('.') {
        let hint = if block.comment_cuts_desc() {
            " (the text after ' #' is a YAML comment; quote the value if it was meant as text)"
        } else {
            ""
        };
        let line = format!("{path}: Missing period in desc{hint}");
        issue = Some(Issue::new(IssueKind::MissingPeriod, path, line));
    }
    // A desc's length is the author's judgment, so a long one draws a note.
    let length = text::len(&wiki_format::join_lines(&desc));
    if length > notice::DESC_NOTE_CHARS {
        notices.push(Notice::DescLong {
            path: path.to_owned(),
            length,
        });
    }
    Ok(issue)
}

/// Checks that `block` holds an authored title where `titles_required`
/// asks for one, as v1's `_lint_title` does: a title that is absent, blank
/// or the placeholder `null` is missing.
fn lint_title(
    path: &str,
    block: &Frontmatter,
    titles_required: bool,
) -> Result<Option<Issue>, CheckFileError> {
    if !titles_required || !block.title()?.is_empty() {
        return Ok(None);
    }
    let line = format!("{path}: Missing title (author a value)");
    Ok(Some(Issue::new(IssueKind::MissingTitle, path, line)))
}

/// Checks that the `created` and `updated` stamps of `block` read in the
/// format of `timestamp`, as v1's `_lint_timestamps` does.
///
/// The stamps are the tool's, so a stamp that reads is never judged
/// against a clock. A missing or blank stamp is the repair's to fill. A
/// sequence or a mapping under the key reads in no format, and is spelled
/// by its lines below the key, or else by its key line's text.
fn lint_timestamps(
    path: &str,
    block: &Frontmatter,
    timestamp: &TimestampPolicy,
) -> Result<Vec<Issue>, CheckFileError> {
    let mut issues = Vec::new();
    for field in STAMP_FIELDS {
        let mut value = block.read_field(field)?.unwrap_or_default().into_owned();
        if block.is_collection_field(field) {
            // A key line the line grammar cannot place, of a mapping
            // indented as a whole, is the unrepairable check's finding.
            let Some(field_text) = block.field_text(field) else {
                continue;
            };
            let (key_line, body) = field_text.split_once('\n').unwrap_or((field_text, ""));
            value = text::strip(body).to_owned();
            if value.is_empty() {
                let (_, after) =
                    key_line
                        .split_once(':')
                        .ok_or_else(|| CheckFileError::NoKeyLine {
                            key: field.to_owned(),
                        })?;
                value = text::strip(after).to_owned();
            }
        }
        if value.is_empty() {
            continue;
        }
        // The settings refuse a format whose pattern does not compile, so a
        // stamp that fails is one the format does not read.
        if DateTime::strptime(&value, &timestamp.format).is_ok() {
            continue;
        }
        let line = format!(
            "{path}: Unparseable {field}: stamp {} (expected timestamp format {}; a changed \
             timestamp.format needs existing stamps rewritten by hand)",
            repr::py_repr(&value),
            repr::py_repr(&timestamp.format_text),
        );
        let issue = Issue::new(IssueKind::UnparseableStamp, path, line)
            .with("field", field)
            .with("value", value);
        issues.push(issue);
    }
    Ok(issues)
}

/// Returns an `invalid_yaml` issue for each finding a strict YAML reader
/// raises on `block`, with the remedy for its cause, as v1's
/// `_lint_frontmatter_yaml` does.
fn lint_frontmatter_yaml(path: &str, block: &Frontmatter) -> Vec<Issue> {
    block
        .issues()
        .iter()
        .map(|finding| {
            let advice = match finding.cause {
                IssueCause::Parse => {
                    "a strict reader drops the whole block, so quote or rewrite the value"
                }
                IssueCause::Escape => ESCAPE_ADVICE,
                IssueCause::NonMapping => "no strict reader finds key: value pairs in it",
                IssueCause::NonScalarKey => "the wiki reads the block by its line grammar alone",
                IssueCause::DuplicateKey => {
                    "a strict reader rejects the block or keeps the last copy, the wiki reads the \
                     first"
                }
            };
            let line = format!(
                "{path}: Invalid YAML frontmatter (line {}): {}; {advice}",
                finding.line, finding.reason,
            );
            Issue::new(IssueKind::InvalidYaml, path, line)
                .with("line", finding.line)
                .with("reason", finding.reason.as_str())
        })
        .collect()
}

/// Returns a `control_character` issue for each text field of `block`
/// whose double-quoted value holds a control character, as v1's
/// `_lint_field_controls` does.
///
/// A backslash escape decodes where LaTeX was typed, `\theta` to a tab and
/// `\frac` to a form feed, and `update` copies the field into the heading
/// and the parent's row, which are never scanned, so the finding stands
/// once, on the file that holds the field. Each character is named by its
/// code point, with the escape that spells it where one letter does.
fn lint_field_controls(path: &str, block: &Frontmatter) -> Vec<Issue> {
    let mut issues = Vec::new();
    for field in TEXT_FIELDS {
        let controls = block.quoted_controls(field);
        if controls.is_empty() {
            continue;
        }
        // A key line the line grammar cannot place, of a mapping indented
        // as a whole, is the unrepairable check's finding.
        let Some(line) = block.field_line(field) else {
            continue;
        };
        let named: Vec<String> = controls
            .iter()
            .map(|&control| match wiki_format::short_escape(control) {
                Some(letter) => format!("{} (\\{letter})", code_point(control)),
                None => code_point(control),
            })
            .collect();
        let characters: Vec<String> = controls
            .iter()
            .map(|&control| code_point(control))
            .collect();
        let text = format!(
            "{path}: Control character in {field} (line {line}): {}; {ESCAPE_ADVICE}",
            named.join(", "),
        );
        let issue = Issue::new(IssueKind::ControlCharacter, path, text)
            .with("field", field)
            .with("line", line)
            .with("characters", characters);
        issues.push(issue);
    }
    issues
}

/// Returns a `nonscalar_field` issue for each text field of `block` that
/// holds a mapping or a list, as v1's `_lint_field_types` does.
///
/// `update` writes the field's lines, joined, into the heading and the
/// parent's row, while a strict reader hands its caller a collection; the
/// block is valid YAML, so no other check names it.
fn lint_field_types(path: &str, block: &Frontmatter) -> Vec<Issue> {
    let mut issues = Vec::new();
    for field in TEXT_FIELDS {
        if !block.is_collection_field(field) {
            continue;
        }
        // A key line the line grammar cannot place, of a mapping indented
        // as a whole, is the unrepairable check's finding.
        let Some(line) = block.field_line(field) else {
            continue;
        };
        let text = format!(
            "{path}: Mapping or list in {field} (line {line}): a strict reader finds no text \
             there, so quote the value or write it as a >- block"
        );
        let issue = Issue::new(IssueKind::NonscalarField, path, text)
            .with("field", field)
            .with("line", line);
        issues.push(issue);
    }
    issues
}

/// Returns how many lines of the file `block` spans, its fences included.
fn block_lines(block: &Frontmatter) -> usize {
    block.as_str().split('\n').count()
}

/// Returns the name v1 gives `character`: `U+` and its code point in four
/// or more uppercase hexadecimal digits.
fn code_point(character: char) -> String {
    format!("U+{:04X}", u32::from(character))
}
