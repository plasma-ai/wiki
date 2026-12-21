//! The checks `lint` makes of one file, under the names the reference
//! side's names state: those of its text alone, and those of its wikilinks,
//! which ask the tree on disk.
//!
//! For the checks of its text, each side writes the text of a request as a
//! file below a wiki's root of its own, which it removes once the file is
//! checked, and reads it back as `lint` reads a file, so a carriage return
//! reaches the checks as `lint` hands it on. The file is an index where its
//! name is `_index.md`, as v1 tells one, and a page otherwise.

use std::any;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use wiki_core::RelativePath;
use wiki_core::link::Links;
use wiki_core::link::SharedFence;
use wiki_core::lint;
use wiki_core::lint::CheckFileError;
use wiki_core::lint::CheckedFile;
use wiki_core::lint::FileKind;
use wiki_core::lint::Issue;
use wiki_core::lint::LinkCheck;
use wiki_core::marker;
use wiki_core::notice::Notice;
use wiki_core::read;
use wiki_core::settings::Settings;
use wiki_core::settings::TimestampPolicy;
use wiki_core::walk::INDEX;
use wiki_core::walk::PatternSource;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::path::PurePath;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::format::patterns;
use crate::app::probe::format::patterns::Operation;
use crate::app::probe::link;
use crate::app::probe::name;
use crate::app::probe::pytext;
use crate::app::probe::pytext::path as tree;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::settings;

/// The label of a row that links a folder's parent, whose description
/// `lint` does not judge.
const PARENT_LABEL: &str = "..";

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "lint_file",
        home: || any::type_name::<CheckedFile<'_>>(),
        answer: lint_file,
    },
    ProbeEntry {
        name: "lint_stale_links",
        home: || any::type_name_of_val(&LinkCheck::lint_stale_links),
        answer: lint_stale_links,
    },
];

/// The patterns, with the operations v1 calls on each.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[PatternEntry {
    name: "WIKILINK",
    home: "wiki_core::lint::WIKILINK",
    text: Some(|| lint::WIKILINK.as_str()),
    flags: || lint::WIKILINK.flags(),
    operations: &[Operation::Finditer],
    answer: |arguments| patterns::operated(&lint::WIKILINK, &[Operation::Finditer], arguments),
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

/// Answers the issues and the notices of the checks `lint` makes of the
/// wikilinks of the file `path` below the wiki at `root`, as the rows `lint
/// --json` writes for them, with `strict` as `lint.strict` sets it.
///
/// The prose is `content`, or where it is `None`, the file's own as `lint`
/// reads it: the body of a page, or the text below an index's delimiter.
/// The wiki's exclude and links blocks are read first, as `lint`'s check of
/// the settings reads them. A guest wiki whose settings fail raises v1's
/// `ValueError`.
fn lint_stale_links(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = name::root(arguments)?;
    let path = arguments.relative_path("path")?;
    let content = arguments.optional_text("content")?;
    let strict = arguments.boolean("strict")?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
    let folders = match settings.exclude().and_then(|_| settings.links()) {
        Ok(folders) => folders,
        Err(error) => return Ok(settings::failed(&error)),
    };
    let content = match content {
        Some(content) => content.to_owned(),
        None => {
            let unbuilt = |error| InvalidRequestError::Unbuilt(io::Error::other(error));
            let text = read::read_text(&root, &path).map_err(unbuilt)?;
            if PurePath::new(path.as_str()).name() == INDEX {
                wiki_format::parse_index(&text, marker::DELIMITER).user_content
            } else {
                wiki_format::parse_page(&text).1.to_owned()
            }
        }
    };
    let links = Links::new(
        &root,
        folders,
        arguments.places(),
        arguments.tzpath(),
        arguments.git(),
    );
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, strict);
    let run = check
        .lint_stale_links(&path, &content, arguments.context())
        .place(&mut HashSet::new());
    Ok(match run.result {
        Ok(issues) => rows(&issues, &run.notices),
        Err(error) => link::failed(&error),
    })
}

/// Returns the answer of the checks of `file`.
fn checked_file(
    file: &CheckedFile<'_>,
    titles_required: bool,
    timestamp: &TimestampPolicy,
) -> ProbeOutcome {
    let masked = wiki_format::mask_code(file.text);
    let (suppressed, mut issues) = lint::lint_regions(file.path, &masked, file.text);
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
    rows(&issues, &notices)
}

/// Returns the answer of `issues` and `notices`: the rows `lint --json`
/// writes for each.
fn rows(issues: &[Issue], notices: &[Notice]) -> ProbeOutcome {
    let issue_rows = issues
        .iter()
        .map(|issue| pytext::json::answered(issue.row()))
        .collect();
    let note_rows = notices
        .iter()
        .map(|notice| pytext::json::answered(notice.row()))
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
