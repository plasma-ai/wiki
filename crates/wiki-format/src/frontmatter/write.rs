//! The writers of a frontmatter block, and the check that a repair keeps a
//! block whole.

use wiki_pytext::text;
use wiki_yaml::ScalarStyle;

use crate::frontmatter::Frontmatter;
use crate::frontmatter::block::BlockKind;
use crate::frontmatter::block::FieldValue;
use crate::frontmatter::grammar;
use crate::frontmatter::grammar::Nulls;
use crate::frontmatter::resolve::ConstructError;
use crate::frontmatter::scalar::quote;
use crate::patterns;

/// The keys a repair writes into every block: the name, the description and
/// the two stamps.
const WRITTEN: [&str; 4] = ["name", "desc", "created", "updated"];

/// The keys whose values the tool owns and a repair rewrites whole: the name
/// and the two stamps.
const OWNED: [&str; 3] = ["name", "created", "updated"];

/// The keys a repair removes where they are unset.
const REMOVED: [&str; 2] = ["title", "category"];

impl Frontmatter {
    /// Returns the block with its `updated` stamp written as `now`, as
    /// [`Self::restamp`] writes a stamp.
    ///
    /// # Errors
    ///
    /// Returns [`ConstructError::FloatOverflow`] where [`quote`] does on
    /// `now`.
    pub fn restamp_updated(&self, now: &str) -> Result<Self, ConstructError> {
        self.restamp("updated", now)
    }

    /// Returns the block with the stamp of `key` written as `now`.
    ///
    /// The whole field ([`Self::field_span`]) is replaced, so a stamp
    /// continued on the lines below its key line leaves none of them under
    /// the new one. The comment at the end of the key line follows the
    /// stamp, the node properties before the value stay on it, so an alias
    /// of its anchor still resolves, and the comment lines of the field stay
    /// below it. A key line that ends with a carriage return keeps it. A
    /// block with no field of `key` gains one, as [`Self::fill_stamp`] adds
    /// a missing key.
    ///
    /// `now` is quoted where a plain scalar would read it otherwise
    /// ([`quote`]), and is written as it stands, so a backslash a timestamp
    /// format holds is written as one.
    ///
    /// `self` is a block that closes with its fence, as a page's block
    /// does. A field whose key line is the last line of a block with no
    /// closing fence spans no line, and the block is returned as it is.
    ///
    /// # Errors
    ///
    /// Returns [`ConstructError::FloatOverflow`] where [`quote`] does on
    /// `now`.
    pub fn restamp(&self, key: &str, now: &str) -> Result<Self, ConstructError> {
        let Some(span) = self.field_span(key) else {
            return self.fill_stamp(key, now, None);
        };
        let field = &self.as_str()[span.clone()];
        let (indicator, body) = field.split_once('\n').unwrap_or((field, ""));
        // A block of CRLF lines, as the merge driver reads a file, keeps its
        // line ending.
        let (indicator, eol) = indicator
            .strip_suffix('\r')
            .map_or((indicator, "\n"), |indicator| (indicator, "\r\n"));
        if !indicator.contains(':') {
            return Ok(self.clone());
        }
        let (tail, comments) = grammar::field_comments(indicator, body);
        let properties = grammar::properties(indicator);
        let now = quote(now)?;
        let stamp = format!("{key}: {properties}{now}{tail}{eol}{comments}");
        Ok(self.splice(span, &stamp))
    }

    /// Returns the block with the stamp of `key` written as `now` where the
    /// block lacks one.
    ///
    /// A field of `key` that holds no value, being blank, an empty quoted
    /// text or comments alone ([`Nulls::Blank`]), is stamped in its place,
    /// so the key is never named twice, and its comments follow the stamp
    /// as [`Self::restamp`] keeps them. A field that holds a value, such as
    /// a stamp continued on an indented line or a sequence, stays as it is,
    /// for lint to judge. A block with no field of `key` gains one on the
    /// line where the field of `before` opens, where the block holds one,
    /// and else on the line [`Self::block_end`] names. `now` is quoted and
    /// written as [`Self::restamp`] writes it.
    ///
    /// `self` is a block that closes with its fence, as a page's block
    /// does. A field whose key line is the last line of a block with no
    /// closing fence spans no line, and the block is returned as it is.
    ///
    /// # Errors
    ///
    /// Returns [`ConstructError::FloatOverflow`] where [`quote`] does on
    /// `now`.
    pub fn fill_stamp(
        &self,
        key: &str,
        now: &str,
        before: Option<&str>,
    ) -> Result<Self, ConstructError> {
        if let Some(span) = self.field_span(key) {
            let field = &self.as_str()[span.clone()];
            let (indicator, body) = field.split_once('\n').unwrap_or((field, ""));
            if !indicator.contains(':') || !grammar::is_valueless(indicator, body, Nulls::Blank) {
                return Ok(self.clone());
            }
            let (tail, comments) = grammar::field_comments(indicator, body);
            let properties = grammar::properties(indicator);
            let now = quote(now)?;
            let stamp = format!("{key}: {properties}{now}{tail}\n{comments}");
            return Ok(self.splice(span, &stamp));
        }
        let at = before
            .and_then(|before| self.field_span(before))
            .map_or_else(|| self.block_end(), |span| span.start);
        let now = quote(now)?;
        Ok(self.splice(at..at, &format!("{key}: {now}\n")))
    }
}

/// Returns the block of a new page: its name, its description, no tags and
/// no sources, and its two stamps.
///
/// Each value is quoted where a plain scalar would read it otherwise
/// ([`quote`]). A description of several lines is written as a literal
/// block scalar, unless a line of it holds a character no block scalar may
/// carry, which only a double-quoted scalar escapes. A first line of
/// content that opens with white space would set the indentation libyaml
/// detects past the two spaces the lines take (a space) or be refused (a
/// tab), so such a block states its indentation. A caller with no
/// description gives `...`, the placeholder lint holds open until one is
/// written.
///
/// # Errors
///
/// Returns [`ConstructError::FloatOverflow`] where [`quote`] does on a
/// value.
pub fn build_frontmatter(
    name: &str,
    created: &str,
    updated: &str,
    desc: &str,
) -> Result<Frontmatter, ConstructError> {
    let literal = desc.contains('\n')
        && patterns::ESCAPED_CHARS
            .search(&desc.replace('\n', ""))
            .is_none();
    let desc_lines = if literal {
        let content = desc
            .split('\n')
            .find(|line| !text::strip(line).is_empty())
            .unwrap_or_default();
        let indicator = if content.starts_with([' ', '\t']) {
            "|2"
        } else {
            "|"
        };
        let body = desc.split('\n').map(|line| {
            let indented = format!("  {line}");
            text::rstrip(&indented).to_owned()
        });
        [format!("desc: {indicator}")]
            .into_iter()
            .chain(body)
            .collect()
    } else {
        vec![format!("desc: {}", quote(desc)?)]
    };
    let mut lines = vec!["---".to_owned(), format!("name: {}", quote(name)?)];
    lines.extend(desc_lines);
    lines.extend([
        "tags: []".to_owned(),
        "sources: []".to_owned(),
        format!("created: {}", quote(created)?),
        format!("updated: {}", quote(updated)?),
        "---".to_owned(),
    ]);
    Ok(Frontmatter::new(&lines.join("\n")))
}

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
pub fn repair_breaks_frontmatter(before: &Frontmatter, after: &Frontmatter) -> bool {
    let read = before.block();
    let written = after.block();
    if !written.issues.is_empty() && read.issues.is_empty() {
        return true;
    }
    if written.kind == BlockKind::Invalid {
        return false;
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
            if quoted && folds_structure(before.field_text(key).unwrap_or_default()) {
                return true;
            }
        }
    } else {
        // Every key the line grammar reads must stay, but an unset title and
        // category, which the repair removes.
        let read_keys = before.as_str().split('\n').filter_map(grammar::key_of);
        required.extend(read_keys.filter(|key| !REMOVED.contains(key)));
    }
    required.iter().any(|key| written.field(key).is_none())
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
