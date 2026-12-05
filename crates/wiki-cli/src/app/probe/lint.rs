//! The checks `lint` makes of one file alone, under the name the reference
//! side's names state.
//!
//! Each side writes the text of a request as a file below a wiki's root of
//! its own, which it removes once the file is checked, and reads it back as
//! `lint` reads a file, so a carriage return reaches the checks as `lint`
//! hands it on. The file is an index where its name is `_index.md`, as v1
//! tells one, and a page otherwise.

use std::any;
use std::fs;
use std::io;
use std::path::Path;

use wiki_core::RelativePath;
use wiki_core::lint;
use wiki_core::lint::CheckFileError;
use wiki_core::lint::CheckedFile;
use wiki_core::lint::FileKind;
use wiki_core::marker;
use wiki_core::read;
use wiki_core::settings::TimestampPolicy;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::path::PurePath;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::pytext::json::answered;
use crate::app::probe::pytext::path as tree;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// The name of a folder's index.
const INDEX: &str = "_index.md";

/// The label of a row that links a folder's parent, whose description
/// `lint` does not judge.
const PARENT_LABEL: &str = "..";

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "lint_file",
    home: || any::type_name::<CheckedFile<'_>>(),
    answer: lint_file,
}];

/// Answers the issues and the notices of the checks `lint` makes of the
/// file `path` whose text is `text`, as the rows `lint --json` writes for
/// them.
///
/// The checks run in v1's order of a file: the `no-lint` regions, the diff
/// of `planned`, the text `update` would write, the refusal `refusal` of a
/// block the planner keeps as it is written, the six checks of the block
/// under the policies `titles_required` and `format`, the description of
/// each row of an index but its parent's, the hand-wrap mangles and the
/// control characters of the content. A check that meets a field whose
/// first line holds no colon raises v1's `IndexError`.
#[expect(
    clippy::disallowed_methods,
    reason = "the probe writes a file of a tree of its own, which nothing reads yet"
)]
fn lint_file(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let path = arguments.relative_path("path")?;
    let planned = arguments.text("planned")?;
    let refusal = arguments.optional_text("refusal")?;
    let titles_required = arguments.boolean("titles_required")?;
    let format_text = arguments.text("format")?;
    let Ok(format) = Format::new(format_text) else {
        return Err(InvalidRequestError::WrongType {
            name: "format",
            expected: "a format of the directives v1 takes",
        });
    };
    let timestamp = TimestampPolicy {
        format,
        format_text: format_text.to_owned(),
        zone: TzInfo::UTC,
        zone_key: None,
    };
    let folder = tree::fresh(arguments.temp()).map_err(InvalidRequestError::Unbuilt)?;
    let outcome = (|| {
        let file = folder.join(path.as_str());
        fs::create_dir_all(file.parent().unwrap_or(&folder))
            .map_err(InvalidRequestError::Unbuilt)?;
        fs::write(&file, text).map_err(InvalidRequestError::Unbuilt)?;
        let (read, crlf) = reread(&folder, &path)?;
        let kind = if PurePath::new(path.as_str()).name() == INDEX {
            FileKind::Index
        } else {
            FileKind::Page
        };
        let (block, _) = wiki_format::parse_page(&read);
        let checked = CheckedFile {
            kind,
            path: &path,
            text: &read,
            crlf,
            block: block.as_ref(),
            planned,
            refusal,
        };
        Ok(checked_file(&checked, titles_required, &timestamp))
    })();
    let removed = fs::remove_dir_all(&folder);
    let outcome = outcome?;
    removed.map_err(InvalidRequestError::Unbuilt)?;
    Ok(outcome)
}

/// Returns the answer of the checks of `file`.
fn checked_file(
    file: &CheckedFile<'_>,
    titles_required: bool,
    timestamp: &TimestampPolicy,
) -> ProbeOutcome {
    let masked = wiki_format::mask_code(file.text);
    let (suppressed, mut issues) = lint::lint_regions(file.path, &masked);
    issues.extend(lint::diff(file));
    if file.block.is_some() {
        issues.extend(lint::lint_unrepairable(file));
    }
    let block = lint::lint_block(file, titles_required, timestamp);
    let mut notices = block.notices;
    let found = match block.result {
        Ok(found) => found,
        Err(CheckFileError::NoKeyLine { .. }) => return probe::past_list(),
    };
    issues.extend(found);
    if file.kind == FileKind::Index {
        let index = wiki_format::parse_index(file.text, marker::DELIMITER);
        for link in index.links {
            if link.label == PARENT_LABEL {
                continue;
            }
            issues.extend(lint::lint_link_desc(
                file.path,
                &link.target,
                &link.label,
                &link.desc,
            ));
        }
    }
    issues.extend(lint::lint_wrap_mangles(file, &masked, &suppressed));
    notices.extend(lint::lint_content_controls(file, &suppressed));
    let issue_rows = issues.iter().map(|issue| answered(issue.row())).collect();
    let note_rows = notices
        .iter()
        .map(|notice| answered(notice.row()))
        .collect();
    let answer = json::Value::List(vec![
        json::Value::List(issue_rows),
        json::Value::List(note_rows),
    ]);
    ProbeOutcome::Written(json::dumps(&answer, DumpOptions::default()))
}

/// Reads the file `path` below `folder` back as `lint` reads a file: its
/// text, and whether its bytes hold a carriage return.
fn reread(folder: &Path, path: &RelativePath) -> Result<(String, bool), InvalidRequestError> {
    let unbuilt = |error| InvalidRequestError::Unbuilt(io::Error::other(error));
    let text = read::read_text(folder, path).map_err(unbuilt)?;
    let crlf = read::has_crlf(folder, path).map_err(unbuilt)?;
    Ok((text, crlf))
}
