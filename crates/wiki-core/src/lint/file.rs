//! Diagnostics computed from a file's source, parsed fields and planned text.

use std::borrow::Cow;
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

/// Text copied into headings and index rows, in diagnostic order.
const TEXT_FIELDS: [&str; 4] = ["name", "title", "desc", "category"];
const STAMP_FIELDS: [&str; 2] = ["created", "updated"];
const NO_LINT: &str = "no-lint";

const ESCAPE_ADVICE: &str = "a backslash starts an escape inside double quotes, so write LaTeX in \
                             single quotes or a block scalar, or double each backslash";

/// A frontmatter read failure during a file check.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckFileError {
    /// A frontmatter field has no key line.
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

/// Returns the diff that `update` would apply, if the text changes.
///
/// The planner normalizes line endings before comparison. A change of
/// carriage returns alone gets a separate notice. A final newline change
/// needs an explicit message because splitting into lines hides it.
pub fn diff(file: &CheckedFile<'_>) -> Option<Issue> {
    if file.text == file.planned {
        return None;
    }
    let path = file.path.as_str();
    let current: Vec<&str> = text::split_lines(file.text).collect();
    let corrected: Vec<&str> = text::split_lines(file.planned).collect();
    let lines = difflib::unified_diff(&current, &corrected);
    // The issue already names the file, so omit the two file headers.
    let [_, _, body @ ..] = lines.as_slice() else {
        let line = format!("{path}: Requires update (final newline differs)");
        return Some(Issue::new(IssueKind::RequiresUpdate, path, line));
    };
    let mut message = format!("{path}: Requires update");
    for line in body {
        message.push('\n');
        if !text::strip(line).is_empty() {
            message.push_str("    ");
            message.push_str(line);
        }
    }
    // Empty context lines inside a hunk count, trailing ones do not.
    message.truncate(message.trim_end_matches('\n').len());
    Some(Issue::new(IssueKind::RequiresUpdate, path, message))
}

/// Returns the one-based lines suppressed by `no-lint` and any marker errors.
///
/// Use [`wiki_format::mask_code`] for `masked`. A directive must stand alone
/// in the source. A nested start invalidates the entire region.
pub fn lint_regions(
    path: &RelativePath,
    masked: &str,
    text: &str,
) -> (BTreeSet<usize>, Vec<Issue>) {
    let Regions { regions, errors } = wiki_format::parse_regions(masked, text);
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

/// Reports a block the planner cannot safely edit.
///
/// The planner supplies the refusal so this check uses the same verdict
/// as `update`. [`lint_block`] handles YAML that is not a mapping.
pub fn lint_unrepairable(file: &CheckedFile<'_>) -> Option<Issue> {
    let reason = file.refusal.filter(|&reason| {
        matches!(
            reason,
            plan::UNADDRESSABLE | plan::UNREPAIRABLE | plan::STAMP_ALIAS
        )
    })?;
    let path = file.path.as_str();
    let line = format!("{path}: Malformed frontmatter ({reason})");
    Some(Issue::new(IssueKind::MalformedFrontmatter, path, line))
}

/// Checks descriptions, required titles, stamps, YAML and text fields.
///
/// A file without closed frontmatter has no fields to check. Placeholder
/// and long descriptions produce notices that survive a later failure.
///
/// # Errors
///
/// Returns [`CheckFileError::NoKeyLine`] if a description, title or stamp
/// has no readable key line.
pub fn lint_block(
    file: &CheckedFile<'_>,
    titles_required: bool,
    timestamp: &TimestampPolicy,
) -> Run<Vec<Issue>, CheckFileError> {
    Run::collect(|notices| {
        let Some(block) = file.block else {
            return Ok(Vec::new());
        };
        let path = file.path.as_str();
        let mut issues = Vec::new();
        issues.extend(lint_desc(path, block, notices)?);
        if titles_required && block.title()?.is_empty() {
            let line = format!("{path}: Missing title (author a value)");
            issues.push(Issue::new(IssueKind::MissingTitle, path, line));
        }
        issues.extend(lint_timestamps(path, block, timestamp)?);
        issues.extend(lint_frontmatter_yaml(path, block));
        lint_text_fields(path, block, &mut issues);
        Ok(issues)
    })
}

/// Checks the final period of an authored index row description.
///
/// The caller skips rows whose descriptions come from their child pages.
/// Empty descriptions and placeholders need no period.
pub fn lint_link_desc(
    path: &RelativePath,
    target: &str,
    label: &str,
    link_desc: &str,
) -> Option<Issue> {
    let joined = wiki_format::join_lines(link_desc);
    if !wiki_format::is_authored(&joined) || joined.ends_with('.') {
        return None;
    }
    let path = path.as_str();
    let line = format!("{path}: Missing period in [[{target}|{label}]]");
    let issue = Issue::new(IssueKind::MissingPeriod, path, line)
        .with("target", target)
        .with("label", label);
    Some(issue)
}

/// Reports split hyphenated words first, then misplaced list markers.
///
/// Both lines of a pair must be in scope. This includes unsuppressed lines
/// below the block and the original `desc` lines, since YAML folding hides
/// line breaks. Use [`wiki_format::mask_code`] for `masked` and the line
/// numbers from [`lint_regions`] for `suppressed`.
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
    let lines: Vec<&str> = masked.split('\n').collect();
    let desc = file
        .block
        .map(|block| block.field_line_ranges(&lines, &["desc"]))
        .unwrap_or_default();
    let block_end = file.block.map_or(0, block_lines);
    let in_scope = |line| {
        desc.contains(&line)
            || (line > block_end && line <= lines.len() && !suppressed.contains(&line))
    };
    let path = file.path.as_str();
    let mut issues = Vec::new();
    for line in dangles {
        if in_scope(line) && in_scope(line + 1) {
            let text = format!(
                "{path}: Hyphen dangle (line {line}): the line break splits a hyphenated word; \
                 rejoin the wrapped line"
            );
            issues.push(Issue::new(IssueKind::HyphenDangle, path, text).with("line", line));
        }
    }
    for line in markers {
        if in_scope(line) && in_scope(line - 1) {
            let text = format!(
                "{path}: Wrapped list marker (line {line}): the line reads as a list item; rejoin \
                 the wrapped line or open a real list after a blank line"
            );
            issues.push(Issue::new(IssueKind::WrappedMarker, path, text).with("line", line));
        }
    }
    issues
}

/// Reports the first control character and total count in authored content.
///
/// Skip suppressed lines, the generated page heading and everything up to
/// and including the index delimiter. Fields copied into generated text
/// are checked at their source.
pub fn lint_content_controls(
    file: &CheckedFile<'_>,
    suppressed: &BTreeSet<usize>,
) -> Option<Notice> {
    let found = wiki_format::control_characters(file.text);
    if found.is_empty() {
        return None;
    }
    let block_end = file.block.map_or(0, block_lines);
    let (start, generated) = match file.kind {
        FileKind::Index => {
            let (delimiter, _) = file
                .text
                .split('\n')
                .enumerate()
                .skip(block_end)
                .find(|(_, line)| text::rstrip(line) == marker::DELIMITER)?;
            (delimiter + 1, None)
        }
        FileKind::Page => {
            let body = file
                .text
                .splitn(block_end + 1, '\n')
                .nth(block_end)
                .unwrap_or_default();
            // Headings count from zero in the body, controls from one in the file.
            let heading =
                wiki_format::find_heading(body).map(|heading| block_end + heading.line + 1);
            (block_end, heading)
        }
    };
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

/// A plain YAML comment can hide the final period that the author typed.
fn lint_desc(
    path: &str,
    block: &Frontmatter,
    notices: &mut Vec<Notice>,
) -> Result<Option<Issue>, CheckFileError> {
    let Some(desc) = block.desc()?.filter(|desc| !desc.is_empty()) else {
        return Ok(None);
    };
    let mut issue = None;
    if desc == wiki_format::PLACEHOLDER {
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
    let length = text::len(&wiki_format::join_lines(&desc));
    if length > notice::DESC_NOTE_CHARS {
        notices.push(Notice::DescLong {
            path: path.to_owned(),
            length,
        });
    }
    Ok(issue)
}

/// Checks the format of existing stamps. `update` fills in missing ones.
fn lint_timestamps(
    path: &str,
    block: &Frontmatter,
    timestamp: &TimestampPolicy,
) -> Result<Vec<Issue>, CheckFileError> {
    let mut issues = Vec::new();
    for field in STAMP_FIELDS {
        let Some(value) = stamp_text(block, field)? else {
            continue;
        };
        if value.is_empty() || DateTime::strptime(&value, &timestamp.format).is_ok() {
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
            .with("value", value.into_owned());
        issues.push(issue);
    }
    Ok(issues)
}

/// A collection is diagnosed as written, before folding and comment removal.
/// Prefer the body when present, then the value on the key line.
fn stamp_text<'a>(
    block: &'a Frontmatter,
    field: &str,
) -> Result<Option<Cow<'a, str>>, CheckFileError> {
    let value = block.read_field(field)?;
    if !block.is_collection_field(field) {
        return Ok(value);
    }
    let Some(source) = block.field_text(field) else {
        return Ok(None);
    };
    let (key_line, body) = source.split_once('\n').unwrap_or((source, ""));
    let body = text::strip(body);
    if !body.is_empty() {
        return Ok(Some(Cow::Borrowed(body)));
    }
    let (_, after) = key_line
        .split_once(':')
        .ok_or_else(|| CheckFileError::NoKeyLine {
            key: field.to_owned(),
        })?;
    Ok(Some(Cow::Borrowed(text::strip(after))))
}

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

/// Control characters precede every collection error in the report, even
/// when the offending fields appear in the opposite order.
fn lint_text_fields(path: &str, block: &Frontmatter, issues: &mut Vec<Issue>) {
    let mut collections = Vec::new();
    for field in TEXT_FIELDS {
        let controls = block.quoted_controls(field);
        let collection = block.is_collection_field(field);
        if controls.is_empty() && !collection {
            continue;
        }
        // Only the block refusal applies to a field the line grammar cannot locate.
        let Some(line) = block.field_line(field) else {
            continue;
        };
        if collection {
            let text = format!(
                "{path}: Mapping or list in {field} (line {line}): a strict reader finds no text \
                 there, so quote the value or write it as a >- block"
            );
            let issue = Issue::new(IssueKind::NonscalarField, path, text)
                .with("field", field)
                .with("line", line);
            collections.push(issue);
            continue;
        }

        // In double quotes, LaTeX such as `\theta` decodes to a tab.
        // JSON keeps just the code points. The message also names the escapes.
        let (characters, named): (Vec<_>, Vec<_>) = controls
            .into_iter()
            .map(|control| {
                let point = code_point(control);
                let name = match wiki_format::short_escape(control) {
                    Some(letter) => format!("{point} (\\{letter})"),
                    None => point.clone(),
                };
                (point, name)
            })
            .unzip();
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
    issues.extend(collections);
}

/// Counts both fences in the block's line span.
fn block_lines(block: &Frontmatter) -> usize {
    block.as_str().split('\n').count()
}

/// Formats a Unicode code point with at least four uppercase hex digits.
fn code_point(character: char) -> String {
    format!("U+{:04X}", u32::from(character))
}
