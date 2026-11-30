//! The writers of a frontmatter block, and the check that a repair keeps a
//! block whole.

use wiki_pytext::re::SearchError;
use wiki_pytext::text;
use wiki_yaml::ScalarStyle;

use crate::frontmatter::Frontmatter;
use crate::frontmatter::block::BlockKind;
use crate::frontmatter::block::FieldValue;
use crate::frontmatter::grammar;
use crate::patterns;

/// The keys a repair writes into every block: the name, the description and
/// the two stamps.
const WRITTEN: [&str; 4] = ["name", "desc", "created", "updated"];

/// The keys whose values the tool owns and a repair rewrites whole: the name
/// and the two stamps.
const OWNED: [&str; 3] = ["name", "created", "updated"];

/// The keys a repair removes where they are unset.
const REMOVED: [&str; 2] = ["title", "category"];

/// Returns whether the repair that wrote `after` from `before` broke the
/// block: whether a strict reader rejects `after` where it accepted
/// `before`, or misses in `after` a field the repair wrote.
///
/// A repair edits by the line grammar, so a planner keeps a block the
/// repair would break as it is written. A repair breaks a block that
/// composes where a quote the line grammar did not see closes around the
/// lines the repair wrote, or around a key line of `before` that the line
/// grammar read: the reader then folds the `name`, `desc`, `created` or
/// `updated` the repair wrote, or that key, into a scalar. And a quoted
/// value of a key the tool owns that folds in a line shaped as a key or an
/// item ([`folds_structure`]) breaks the block too, since the rewrite of
/// the value's lines would delete that line.
///
/// `before` is a block a planner repairs: one that closes with its fence,
/// and that is neither a mapping no writer can address nor valid YAML that
/// is no mapping, which a planner keeps as it is written. In another block
/// v1 may read the field of a quoted value the tool owns as no text at all
/// and split its key line past its end, where the check scans no line of
/// that value.
///
/// # Errors
///
/// Returns [`SearchError`] where [`Frontmatter::field_text`] does on
/// `before`.
pub fn repair_breaks_frontmatter(
    before: &Frontmatter,
    after: &Frontmatter,
) -> Result<bool, SearchError> {
    let read = before.block();
    let written = after.block();
    if !written.issues.is_empty() && read.issues.is_empty() {
        return Ok(true);
    }
    if written.kind == BlockKind::Invalid {
        return Ok(false);
    }
    let mut required = WRITTEN.to_vec();
    if read.kind == BlockKind::Mapping {
        // Only the lines a quote leaves open on the key line are scanned: a
        // comment line after the closing quote is one the repair writes
        // again.
        for key in OWNED {
            let quoted = matches!(
                read.field(key),
                Some(FieldValue::Scalar(scalar))
                    if matches!(scalar.style, ScalarStyle::DoubleQuoted | ScalarStyle::SingleQuoted)
            );
            if quoted && folds_structure(before.field_text(key)?.unwrap_or_default()) {
                return Ok(true);
            }
        }
    } else {
        // Every key the line grammar reads must stay, but an unset title and
        // category, which the repair removes.
        let read_keys = before.as_str().split('\n').filter_map(grammar::key_of);
        required.extend(read_keys.filter(|key| !REMOVED.contains(key)));
    }
    Ok(required.iter().any(|key| written.field(key).is_none()))
}

/// Returns whether the quoted value a field opens on its key line, left
/// open there, folds a line shaped as a key or as a sequence item into
/// itself before a line closes it.
///
/// `field` is the text of a field, its key line and the lines below it,
/// such as [`Frontmatter::field_text`] gives. A key line with no colon
/// opens no value, and folds nothing.
pub fn folds_structure(field: &str) -> bool {
    let mut lines = field.split('\n');
    let key_line = lines.next().unwrap_or_default();
    let Some((_, after_colon)) = key_line.split_once(':') else {
        return false;
    };
    let value = patterns::PROPERTIES_THEN_SPACE_OR_END.sub_with(text::strip(after_colon), |_| "");
    let Some(quote) = value
        .chars()
        .next()
        .filter(|char| matches!(char, '"' | '\''))
    else {
        return false;
    };
    if grammar::quote_close(&value).is_some() {
        return false;
    }
    for line in lines {
        let keyed = patterns::KEYED_LINE.match_start(line).is_some();
        let item = patterns::ITEM_LINE.match_start(line).is_some();
        if keyed || item {
            return true;
        }
        if grammar::quote_close(&format!("{quote}{}", text::strip(line))).is_some() {
            break;
        }
    }
    false
}
