//! The index merge script's input protocol and clean-merge repairs.

use std::borrow::Cow;
use std::cell::LazyCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

use wiki_format::Frontmatter;
use wiki_format::Index;
use wiki_format::IndexDelimiter;
use wiki_format::ReadFieldError;
use wiki_format::patterns::H1_LINE;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::child::RunChildError;
use crate::context::Context;
use crate::marker::DELIMITER;
use crate::merge;
use crate::plan;
use crate::stamp;
use crate::stamp::MergeBlocks;

/// The index merge, run by Bash with boundaries supplied by the index parser.
pub static INDEX_MERGE: &str = include_str!("../../../../wiki/_assets/git/merge_index.sh");

/// Builds the script arguments in order. Each input contributes its closing
/// fence and delimiter line numbers, counted from one with zero for absent.
pub(super) fn args(
    paths: [&Path; 3],
    marker_size: &OsStr,
    sides: &[Vec<u8>; 3],
    keys: Vec<&str>,
) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("-c"),
        OsString::from(INDEX_MERGE),
        OsString::from("merge_index.sh"),
    ];
    args.extend(paths.map(OsString::from));
    args.push(marker_size.to_owned());

    // The checkout cannot supply the children of all three sides. Only
    // disputed breaks need the corresponding row from the common base.
    let [_, base, _] = sides;
    let base_rows = LazyCell::new(|| {
        let text = String::from_utf8_lossy(base);
        wiki_format::parse_index(&text, DELIMITER)
            .links
            .into_iter()
            .map(|link| (link.target, link.desc))
            .collect::<HashMap<_, _>>()
    });
    for side in sides {
        // Lossy decoding preserves line numbers. The script copies raw bytes.
        let text = String::from_utf8_lossy(side);
        let (block, body) = wiki_format::split_page(&text);
        let fence = block.map_or(0, |(_, count)| count);
        let lines: Vec<&str> = body.split('\n').collect();
        let boundary =
            wiki_format::index_boundary(&lines, DELIMITER, |target| base_rows.get(target).cloned());
        let delimiter = match boundary {
            IndexDelimiter::Literal(line) => fence + line + 1,
            _ => 0,
        };
        args.push(fence.to_string().into());
        args.push(delimiter.to_string().into());
    }

    // Byte-oriented awk needs whole UTF-8 sequences as alternatives.
    // Newlines already separate records.
    let spaces = unicode::WHITESPACE
        .ranges()
        .iter()
        .cloned()
        .flatten()
        .filter(|&c| c != '\n')
        .map(String::from)
        .collect::<Vec<_>>()
        .join("|");
    args.push(spaces.into());
    args.extend(keys.into_iter().map(OsString::from));
    args
}

/// Returns the generated keys the script can safely copy from our index.
pub(super) fn generated_keys(blocks: &MergeBlocks) -> Vec<&'static str> {
    let [_, base, _] = blocks;
    let mut keys = vec!["name"];
    if stamp::needs_creation_stamp(base.as_ref()).unwrap_or(false) {
        keys.push("created");
    }
    keys.push("updated");
    keys.retain(|key| blocks.iter().flatten().all(|block| can_copy(block, key)));
    keys
}

/// The script must find exactly the same field as the frontmatter parser.
fn can_copy(block: &Frontmatter, key: &str) -> bool {
    // Copying a field could strand an alias on either side.
    if block.block().aliased
        && block
            .field_text(key)
            .is_some_and(|field| field.contains(['&', '*']))
    {
        return false;
    }
    // The script matches every bare key, so it can miss a quoted or tagged
    // key or overwrite a continuation of an authored value.
    let lines = block
        .as_str()
        .split('\n')
        .enumerate()
        .filter_map(|(i, line)| {
            let (name, value) = text::lstrip_chars(line, "\u{feff}").split_once(':')?;
            (text::rstrip_chars(name, " \t") == key
                && (value.is_empty() || value.starts_with([' ', '\t', '\r'])))
            .then_some(i + 1)
        });
    lines.eq(block.field_line(key))
}

/// Returns an index with the heading and row order that `update` writes.
///
/// The script keeps our heading and appends new rows from the other
/// branch. After a clean merge, use the merged title or name for the
/// heading and sort the combined rows. A heading or row block already
/// in form keeps its bytes. Leave the entire text alone if the delimiter
/// is missing or multiple rows refer to the same target. Only `update`
/// can consult the child files to resolve duplicate rows.
///
/// # Errors
///
/// Returns [`ReadFieldError`] if the title or name cannot be read.
pub fn canonicalize_index(text: &str) -> Result<Cow<'_, str>, ReadFieldError> {
    let lines: Vec<&str> = text.split('\n').collect();
    let start = wiki_format::split_page(text)
        .0
        .map_or(0, |(_, count)| count);
    let Some(end) = Index::delimiter_line(&lines[start..], DELIMITER).map(|i| start + i) else {
        return Ok(Cow::Borrowed(text));
    };
    let first = (start..end)
        .find(|&i| wiki_format::match_link_row(lines[i]).is_some())
        .unwrap_or(end);
    let Index {
        frontmatter,
        links,
        user_content,
    } = wiki_format::parse_index(text, DELIMITER);
    let heading = match &frontmatter {
        Some(frontmatter) => {
            let title = frontmatter.title()?;
            if title.is_empty() {
                frontmatter.name()?.unwrap_or_default()
            } else {
                title
            }
        }
        None => String::new(),
    };
    let mut targets = HashSet::with_capacity(links.len());
    if links
        .iter()
        .any(|link| !targets.insert(unicode::nfc(&link.target)))
    {
        return Ok(Cow::Borrowed(text));
    }

    let mut lines: Vec<_> = lines.into_iter().map(Cow::Borrowed).collect();
    if !heading.is_empty()
        && let Some(i) = (start..first).find(|&i| H1_LINE.match_start(&lines[i]).is_some())
    {
        let line = format!("# {heading}");
        if text::rstrip(&lines[i]) != line {
            lines[i] = Cow::Owned(line);
        }
    }
    // Even in sorted order, rows from different branches can together
    // form a short conflict. Render changed rows as render_index does.
    let mut ordered = plan::sort_links(links.clone());
    wiki_format::escape_row_conflicts(frontmatter.as_ref(), &mut ordered, &user_content);
    if ordered != links {
        let rows = ordered.iter().flat_map(|link| {
            [
                Cow::Owned(wiki_format::format_link(
                    &link.target,
                    &link.label,
                    &link.desc,
                )),
                Cow::Borrowed(""),
            ]
        });
        lines.splice(first..end, rows);
    }
    Ok(Cow::Owned(lines.join("\n")))
}

pub(super) fn is_canonical(text: &str) -> bool {
    canonicalize_index(text).is_ok_and(|canonical| canonical == text)
}

pub(super) fn canonicalize_file(ours: &Path, context: Context<'_>) -> Result<(), RunChildError> {
    let Ok(bytes) = fs::read(ours) else {
        return Ok(());
    };
    if let Ok(text) = str::from_utf8(&bytes)
        && let Ok(canonical) = canonicalize_index(text)
        && canonical != text
    {
        merge::write(ours, &canonical, context)?;
    }
    Ok(())
}
