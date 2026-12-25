//! Reading field values for page headings, index rows, search and lint.

use std::borrow::Cow;
use std::collections::BTreeSet;

use wiki_pytext::text;
use wiki_yaml::ScalarStyle;

use crate::frontmatter::BYTE_ORDER_MARK;
use crate::frontmatter::Frontmatter;
use crate::frontmatter::ScalarTag;
use crate::frontmatter::block;
use crate::frontmatter::block::Block;
use crate::frontmatter::block::BlockKind;
use crate::frontmatter::block::Field;
use crate::frontmatter::block::FieldValue;
use crate::frontmatter::compose;
use crate::frontmatter::compose::Content;
use crate::frontmatter::grammar;
use crate::frontmatter::grammar::Comments;
use crate::frontmatter::grammar::Nulls;
use crate::frontmatter::grammar::Quote;
use crate::frontmatter::issue::BlockIssue;
use crate::frontmatter::scalar;
use crate::patterns;

/// The tag of a scalar a strict reader resolves to null ends in this.
const NULL_TAG_END: &str = ":null";

/// How [`field_value`] identifies the key on one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKey<'a> {
    /// Let the line grammar look for a key.
    Grammar,
    /// No key starts here, even if a continuation looks like one.
    Unkeyed,
    /// The key from YAML composition, regardless of its spelling in the file.
    Composed(&'a str),
}

/// An error reading a field from its source lines.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadFieldError {
    /// A collection's field has no key line, as when the last line of an
    /// open block holds the whole collection.
    #[error("the field of {0:?} holds no key line")]
    NoKeyLine(String),
}

impl Frontmatter {
    /// Returns whether the block contains valid YAML other than a mapping.
    ///
    /// A sentence or list has no fields to repair, so the planner reports it
    /// and leaves the page unchanged.
    pub fn is_nonmapping(&self) -> bool {
        self.block().kind == BlockKind::NonMapping
    }

    /// Returns whether the block is a mapping without editable key lines.
    ///
    /// A flow mapping (`{name: x}`) or a mapping indented as a whole can
    /// still supply values, but the writer needs keys at column zero.
    pub fn is_unaddressable(&self) -> bool {
        let block = self.block();
        block.kind == BlockKind::Mapping && block.keys.is_empty()
    }

    /// Returns strict YAML findings in file line order.
    ///
    /// Empty blocks and mappings with unique scalar keys have no findings
    /// if the reader accepts them.
    pub fn issues(&self) -> &[BlockIssue] {
        &self.block().issues
    }

    /// Returns whether `key` holds a sequence or a mapping in a block a strict
    /// reader accepts.
    pub fn is_collection_field(&self, key: &str) -> bool {
        matches!(self.composed_field(key), Some(FieldValue::Collection))
    }

    /// A non-scalar key invalidates the whole mapping. Read such blocks by
    /// line even if the composer recovered some of the other fields.
    fn readable_block(&self) -> Option<&Block> {
        let block = self.block();
        (block.kind != BlockKind::Invalid).then_some(block)
    }

    fn composed_field(&self, key: &str) -> Option<&FieldValue> {
        self.readable_block()?.field(key)
    }

    /// Returns the distinct non-null scalars of a sequence in source order.
    /// A missing key, a mapping or a nested collection gives no sequence.
    pub fn scalar_sequence(&self, key: &str) -> Option<Vec<String>> {
        if !self.is_collection_field(key) {
            return None;
        }
        // The block keeps only the source text of collections. Read the
        // whole document so an alias can refer to an earlier field.
        let (body, _) = block::body_lines(self.as_str());
        let graph = compose::compose(&body).ok()??;
        let Content::Mapping { pairs, .. } = &graph.root().content else {
            return None;
        };
        let &(_, field) = pairs.iter().find(|&&(id, _)| {
            matches!(&graph.node(id).content, Content::Scalar { value, .. } if value == key)
        })?;
        let Content::Sequence(items) = &graph.node(field).content else {
            return None;
        };
        let mut seen = BTreeSet::new();
        let mut values = Vec::new();
        for &id in items {
            let Content::Scalar { value, tag, .. } = &graph.node(id).content else {
                return None;
            };
            if tag.as_str() != ScalarTag::Null.as_str() && seen.insert(value) {
                values.push(value.clone());
            }
        }
        Some(values)
    }

    /// Returns distinct decoded controls in order of first appearance.
    ///
    /// Only a double-quoted scalar in a readable block interprets backslash
    /// escapes. The caller can use [`crate::short_escape`] to name each one.
    pub fn quoted_controls(&self, key: &str) -> Vec<char> {
        let Some(FieldValue::Scalar(scalar)) = self.composed_field(key) else {
            return Vec::new();
        };
        if scalar.style != ScalarStyle::DoubleQuoted {
            return Vec::new();
        }
        let mut controls = Vec::new();
        for found in patterns::FIELD_CONTROLS.finditer(&scalar.text) {
            for control in found.as_str().chars() {
                if !controls.contains(&control) {
                    controls.push(control);
                }
            }
        }
        controls
    }

    /// Returns whether a comment cut short a plain `desc` in a readable block.
    ///
    /// A comment after text can end the value on any continuation line.
    /// Standalone comments and hashes inside quotes do not count.
    pub fn comment_cuts_desc(&self) -> bool {
        let Some(FieldValue::Scalar(scalar)) = self.composed_field("desc") else {
            return false;
        };
        if scalar.style != ScalarStyle::Plain {
            return false;
        }
        let text = self.field_text("desc").unwrap_or_default();
        text.split('\n')
            .filter(|line| !grammar::is_comment_line(line, Comments::Any))
            .any(|line| patterns::COMMENT_AFTER_TEXT.search(line).is_some())
    }

    /// Returns the first value of `key` as text.
    ///
    /// Missing fields, bare keys without a value and non-mappings return
    /// `None`. The YAML reader folds plain scalars, decodes quoted scalars
    /// and retains the spelling of timestamps. This method strips final
    /// newlines from literal and folded block scalars. Collections contribute
    /// their source lines joined without comments.
    ///
    /// Invalid YAML falls back to [`Self::read_field_lines`], so a value
    /// containing an unquoted `: ` or a block with conflict markers can
    /// still be read. Both paths normalize carriage returns to line breaks
    /// and discard NULs, which would make Git classify a file as binary.
    ///
    /// # Errors
    ///
    /// Returns [`ReadFieldError::NoKeyLine`] when a collection's field
    /// has no key line.
    ///
    /// # Panics
    ///
    /// Panics where the line grammar reads the block and the pattern built
    /// for `key` is past the gateway's size limit, as it is for a key of
    /// about 514,000 bytes or more.
    pub fn read_field(&self, key: &str) -> Result<Option<Cow<'_, str>>, ReadFieldError> {
        let Some(block) = self.readable_block() else {
            return Ok(self
                .read_field_lines(key)
                .map(|value| cleaned(Cow::Owned(value))));
        };
        let Some(value) = block.field(key) else {
            return Ok(None);
        };
        let value = match value {
            // Unaddressable mappings may have no source lines for the collection.
            FieldValue::Collection => {
                let Some(text) = self.field_text(key) else {
                    return Ok(None);
                };
                let key_line = text.split('\n').next().unwrap_or_default();
                if !key_line.contains(':') {
                    return Err(ReadFieldError::NoKeyLine(key.to_owned()));
                }
                let Some(text) = grammar::collection_text(text) else {
                    return Ok(None);
                };
                Cow::Owned(text)
            }
            FieldValue::Scalar(scalar) => match scalar.style {
                // The final line breaks of a block scalar are its chomping.
                ScalarStyle::Literal | ScalarStyle::Folded => {
                    Cow::Borrowed(text::rstrip_chars(&scalar.text, "\n"))
                }
                // A bare key with no value reads as no value.
                ScalarStyle::Plain if scalar.text.is_empty() => return Ok(None),
                ScalarStyle::Plain | ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted => {
                    Cow::Borrowed(scalar.text.as_str())
                }
            },
        };
        Ok(Some(cleaned(value)))
    }

    /// Returns `name` on one line, or `None` if the block has no name.
    ///
    /// Joining multiline values keeps both the repaired name and the page
    /// heading on one line.
    ///
    /// # Errors
    ///
    /// Returns [`ReadFieldError::NoKeyLine`] where [`Self::read_field`] does.
    pub fn name(&self) -> Result<Option<String>, ReadFieldError> {
        Ok(self.read_field("name")?.map(|value| join_lines(&value)))
    }

    /// Returns `title` on one line for use as a heading.
    ///
    /// Missing, blank or unset titles yield empty text. A quoted or block
    /// scalar containing `null` yields the literal word.
    ///
    /// # Errors
    ///
    /// Returns [`ReadFieldError::NoKeyLine`] where [`Self::read_field`] does.
    pub fn title(&self) -> Result<String, ReadFieldError> {
        self.label("title")
    }

    /// Returns `desc` with paragraph breaks intact, or `None` if absent.
    ///
    /// An empty block scalar yields empty text.
    ///
    /// # Errors
    ///
    /// Returns [`ReadFieldError::NoKeyLine`] where [`Self::read_field`] does.
    pub fn desc(&self) -> Result<Option<Cow<'_, str>>, ReadFieldError> {
        self.read_field("desc")
    }

    /// Returns `category` on one line for the parent's link label.
    ///
    /// Missing, blank or unset categories yield empty text. A quoted or block
    /// scalar containing `null` yields the literal word.
    ///
    /// # Errors
    ///
    /// Returns [`ReadFieldError::NoKeyLine`] where [`Self::read_field`] does.
    pub fn category(&self) -> Result<String, ReadFieldError> {
        self.label("category")
    }

    /// Headings and index labels occupy one line. Check the reset spelling
    /// before reading the text, while quotes still distinguish `'null'`.
    fn label(&self, key: &str) -> Result<String, ReadFieldError> {
        if self.is_unset_field(key) {
            return Ok(String::new());
        }
        Ok(join_lines(&self.read_field(key)?.unwrap_or_default()))
    }

    /// Returns the fields of the block, or `None` if the line grammar must read them.
    ///
    /// Empty blocks and non-mappings have no fields. In particular a `key:`
    /// inside a list belongs to a list item.
    pub fn scalar_fields(&self) -> Option<&[Field]> {
        Some(&self.readable_block()?.fields)
    }

    /// Returns whether `key` is absent or explicitly reset.
    ///
    /// Only a plain lowercase `null` resets a composed field. The fallback
    /// reader checks the source with the repair rule [`grammar::is_valueless`]
    /// before unquoting, so an authored `'null'` stays literal.
    ///
    /// # Panics
    ///
    /// Panics where the line grammar reads the block and `key` holds a line
    /// break: the field's first line is then no key line, and a key line
    /// holds the colon after its key. Panics there too where the pattern
    /// built for `key` is past the gateway's size limit, as it is for a key
    /// of about 514,000 bytes or more.
    pub fn is_unset_field(&self, key: &str) -> bool {
        if let Some(block) = self.readable_block() {
            return match block.field(key) {
                None => true,
                Some(FieldValue::Collection) => false,
                // Plain and resolved as null: a tag `!!str` makes it text.
                Some(FieldValue::Scalar(scalar)) => {
                    scalar.text == "null"
                        && scalar.style == ScalarStyle::Plain
                        && scalar.tag.ends_with(NULL_TAG_END)
                }
            };
        }
        let block = self.unmarked();
        let Some(text) = block.field_text(key) else {
            return true;
        };
        let (indicator, body) = text.split_once('\n').unwrap_or((text, ""));
        grammar::is_valueless(indicator, body, Nulls::Null)
    }
}

/// Extracts the value on a single line for line-by-line search.
///
/// Leading byte order marks are skipped as in [`Frontmatter::block`]. If the
/// line opens a field, the reader strips the key, colon, node properties
/// and surrounding quotes ([`scalar::unquote`]). Otherwise it trims only
/// whitespace. Unlike [`Frontmatter::read_field`], it preserves line numbers.
///
/// A key from [`Frontmatter::line_keys`] identifies spellings outside the
/// line grammar, including spaces and escaped or doubled quotes. A composed
/// key with an empty name has the same effect as [`LineKey::Unkeyed`].
pub fn field_value<'l>(line: &'l str, key: LineKey<'_>) -> Cow<'l, str> {
    let line = text::lstrip_chars(line, BYTE_ORDER_MARK);
    let opened = match key {
        LineKey::Unkeyed | LineKey::Composed("") => return Cow::Borrowed(text::strip(line)),
        LineKey::Grammar => None,
        LineKey::Composed(key) => Some(key),
    };
    let keyed_value = patterns::keyed_value(opened);
    let Some(matched) = keyed_value.match_start(line) else {
        return Cow::Borrowed(text::strip(line));
    };
    let rest = text::strip(&line[matched.end()..]);
    match patterns::PROPERTIES_THEN_BLANK.sub_with(rest, |_| "") {
        Cow::Borrowed(value) => unquoted_value(value),
        Cow::Owned(value) => Cow::Owned(unquoted_value(&value).into_owned()),
    }
}

/// Strips each line and joins them with one space per line break.
pub fn join_lines(text: &str) -> String {
    text::strip(text)
        .split('\n')
        .map(text::strip)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns `value` with each carriage return read as a line break and each
/// NUL dropped.
fn cleaned<'a>(value: Cow<'a, str>) -> Cow<'a, str> {
    if !value.contains(['\r', '\0']) {
        return value;
    }
    Cow::Owned(text::universal_newlines(&value).replace('\0', ""))
}

/// A closing quote on a later line leaves the opening quote to remove here.
fn unquoted_value(value: &str) -> Cow<'_, str> {
    let Some(quote) = value
        .chars()
        .next()
        .filter(|&char| Quote::of(char).is_some())
    else {
        return scalar::unquote(grammar::uncommented(value, None));
    };
    match grammar::quote_close(value) {
        Some(close) => scalar::unquote(&value[..=close]),
        None => Cow::Owned(scalar::unquote(&format!("{value}{quote}")).into_owned()),
    }
}
