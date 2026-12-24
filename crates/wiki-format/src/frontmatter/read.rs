//! The readers of a frontmatter block.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::iter;
use std::ops::Range;

use wiki_pytext::text;
use wiki_yaml::ScalarStyle;

use crate::frontmatter::Frontmatter;
use crate::frontmatter::ScalarTag;
use crate::frontmatter::block;
use crate::frontmatter::block::BlockIssue;
use crate::frontmatter::block::BlockKind;
use crate::frontmatter::block::Field;
use crate::frontmatter::block::FieldValue;
use crate::frontmatter::compose;
use crate::frontmatter::compose::Content;
use crate::frontmatter::grammar;
use crate::frontmatter::grammar::Comments;
use crate::frontmatter::grammar::FlowDepth;
use crate::frontmatter::grammar::Nulls;
use crate::frontmatter::grammar::Quote;
use crate::frontmatter::scalar;
use crate::patterns;

/// The tag of a scalar a strict reader resolves to null ends in this.
const NULL_TAG_END: &str = ":null";

/// What [`field_value`] knows of the key a line of a block opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKey<'a> {
    /// Nothing: the line grammar decides whether the line opens a key, by
    /// any key's spelling.
    Grammar,
    /// The line opens no key of the composed block, as a line that continues
    /// a quoted scalar does, whatever its shape.
    Unkeyed,
    /// The line opens this key of the composed block, in any spelling.
    Composed(&'a str),
}

/// The reason a reader of a field fails, where v1 raises.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadFieldError {
    /// A collection's field has no key line, as when the last line of an
    /// open block holds the whole collection.
    #[error("the field of {0:?} holds no key line")]
    NoKeyLine(String),
}

impl Frontmatter {
    /// Returns whether the block is valid YAML that is no mapping of keys to
    /// values.
    ///
    /// A sentence or a list between the fences has no field to read or to
    /// repair, so a planner keeps such a page as it is written and reports
    /// it.
    pub fn is_nonmapping(&self) -> bool {
        self.block().kind == BlockKind::NonMapping
    }

    /// Returns whether the block is a mapping whose keys no byte-level
    /// writer can reach.
    ///
    /// A flow mapping (`{name: x}`), or a mapping indented as a whole, has
    /// no key line at column 0 for a repair to refresh, fill or reorder, so
    /// a planner keeps such a page as it is written and reports it. A reader
    /// still reads its fields through the composed block.
    pub fn is_unaddressable(&self) -> bool {
        let block = self.block();
        block.kind == BlockKind::Mapping && block.keys.is_empty()
    }

    /// Returns the findings a strict YAML reader raises on the block, in
    /// line order.
    ///
    /// A block with none is a mapping with scalar keys, each named once,
    /// that the reader accepts.
    pub fn issues(&self) -> &[BlockIssue] {
        &self.block().issues
    }

    /// Returns the text of the first field of `key`, its key line and the
    /// lines that continue it, or `None` where the block has no such field.
    ///
    /// The field is the one [`Self::field_span`] bounds.
    ///
    /// # Panics
    ///
    /// Panics where [`Self::field_span`] does.
    pub fn field_text(&self, key: &str) -> Option<&str> {
        let span = self.field_span(key)?;
        Some(&self.as_str()[span])
    }

    /// Returns the line of the file the first field of `key` opens on,
    /// counted from 1, or `None` where the block has no such field.
    ///
    /// The field is the one [`Self::field_span`] bounds. The block opens the
    /// file, so a line of the block is a line of the file.
    ///
    /// # Panics
    ///
    /// Panics where [`Self::field_span`] does.
    pub fn field_line(&self, key: &str) -> Option<usize> {
        let span = self.field_span(key)?;
        Some(self.as_str()[..span.start].matches('\n').count() + 1)
    }

    /// Returns whether `key` holds a sequence or a mapping in a block a strict
    /// reader accepts.
    pub fn is_collection_field(&self, key: &str) -> bool {
        self.scalar_fields()
            .and_then(|fields| field_of(fields, key))
            .is_some_and(|value| matches!(value, FieldValue::Collection))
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
        let Content::Mapping { pairs, .. } = &graph.node(graph.root()).content else {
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

    /// Returns the control characters a double-quoted value of `key` holds in
    /// a block a strict reader accepts, each once, in the order they first
    /// appear.
    ///
    /// Only a double-quoted scalar decodes a backslash, so a plain,
    /// single-quoted or block value holds its text as it is typed and names
    /// none, and neither does an escape that decodes to text. The caller
    /// names each character by its code point and by its escape, which
    /// [`short_escape`](crate::frontmatter::short_escape) gives.
    pub fn quoted_controls(&self, key: &str) -> Vec<char> {
        let Some(FieldValue::Scalar(scalar)) = self
            .scalar_fields()
            .and_then(|fields| field_of(fields, key))
        else {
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

    /// Returns whether a ` #` comment cut a plain `desc` short in a block a
    /// strict reader accepts.
    ///
    /// Only a plain scalar loses text to a comment, and only a block the
    /// reader accepts is read through it. The field's text is searched for a
    /// comment after value text, on its key line and on the lines that
    /// continue it alike.
    pub fn comment_cuts_desc(&self) -> bool {
        let Some(FieldValue::Scalar(scalar)) = self
            .scalar_fields()
            .and_then(|fields| field_of(fields, "desc"))
        else {
            return false;
        };
        if scalar.style != ScalarStyle::Plain {
            return false;
        }
        let text = self.field_text("desc").unwrap_or_default();
        // Only a comment after value text on a line of the value cuts any.
        // The pattern spans no line break, so each line is searched alone.
        text.split('\n')
            .filter(|line| !grammar::is_comment_line(line, Comments::Any))
            .any(|line| patterns::COMMENT_AFTER_TEXT.search(line).is_some())
    }

    /// Returns the value of `key` as a strict YAML reader reads it, or `None`
    /// where the block has no such field or a bare key holds no value.
    ///
    /// The value is the text a reader resolves, never a value of another
    /// type: a plain scalar folded across the lines that continue it, a
    /// quoted one decoded, a block scalar's body without its final line
    /// breaks, which every caller reads as chomping, and a stamp as its text.
    /// The first field of a key a block repeats is read. A sequence or a
    /// mapping reads as its lines joined, and a block that is no mapping has
    /// no field. A block the reader rejects is read by the line grammar
    /// ([`Self::read_field_lines`]), so a value with an unquoted `: ` inside
    /// it, or a block with conflict markers, still reads.
    ///
    /// A carriage return reads as the line break it is, since every caller
    /// reads the value by lines, and a NUL is dropped, since git reads a
    /// file that holds one as binary.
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
        let Some(fields) = self.scalar_fields() else {
            return Ok(self
                .read_field_lines(key)
                .map(|value| cleaned(Cow::Owned(value))));
        };
        let Some(value) = field_of(fields, key) else {
            return Ok(None);
        };
        let value = match value {
            // A sequence or a mapping is never resolved: its lines, without
            // their comments, join into the text the search index reads. A
            // mapping the line grammar cannot place has no lines to give.
            FieldValue::Collection => {
                let text = self.field_text(key);
                let key_line = text.map(|text| text.split('\n').next().unwrap_or_default());
                if key_line.is_some_and(|line| !line.contains(':')) {
                    return Err(ReadFieldError::NoKeyLine(key.to_owned()));
                }
                let Some(text) = text.and_then(grammar::collection_text) else {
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

    /// Returns the value of `name`, joined into one line, or `None` where the
    /// block has none.
    ///
    /// A block scalar reads as its body, as [`Self::desc`] reads it. A value
    /// of several lines, a block scalar or a bare key over indented lines, is
    /// joined into one: a repair writes the name back as a plain scalar and
    /// the heading of the page holds it on one line, so a line break would
    /// leave a line of the block unindented and a second heading line that
    /// every parse reads as content.
    ///
    /// # Errors
    ///
    /// Returns [`ReadFieldError::NoKeyLine`] where [`Self::read_field`] does.
    pub fn name(&self) -> Result<Option<String>, ReadFieldError> {
        Ok(self.read_field("name")?.map(|value| join_lines(&value)))
    }

    /// Returns the value of `title`, joined into one line, or the empty text
    /// where the block has none, where it is blank, or where it is the plain
    /// word `null`.
    ///
    /// So a caller takes the heading of a page as the title or else the
    /// name. A quoted or block `null` is text and reads as it is written. A
    /// value of several lines is joined into one, since the heading of a
    /// page holds it on one line.
    ///
    /// # Errors
    ///
    /// Returns [`ReadFieldError::NoKeyLine`] where [`Self::read_field`] does.
    pub fn title(&self) -> Result<String, ReadFieldError> {
        // A bare key leaves the reading to the reader of a field, which reads
        // an indented body as a plain scalar of several lines and no body as
        // no value.
        if self.is_unset_field("title") {
            return Ok(String::new());
        }
        Ok(join_lines(&self.read_field("title")?.unwrap_or_default()))
    }

    /// Returns the value of `desc`, or `None` where the block has none.
    ///
    /// A block scalar reads as its body, whatever its indicators, and an
    /// empty body as the empty text.
    ///
    /// # Errors
    ///
    /// Returns [`ReadFieldError::NoKeyLine`] where [`Self::read_field`] does.
    pub fn desc(&self) -> Result<Option<Cow<'_, str>>, ReadFieldError> {
        self.read_field("desc")
    }

    /// Returns the value of `category`, joined into one line, or the empty
    /// text where the block has none, where it is blank, or where it is the
    /// plain word `null`, which is how a category is unset.
    ///
    /// A quoted or block `null` is text and reads as it is written. A value of
    /// several lines is joined into one, since the label of the parent's link
    /// row holds it, where a line break would break the row on every parse.
    ///
    /// # Errors
    ///
    /// Returns [`ReadFieldError::NoKeyLine`] where [`Self::read_field`] does.
    pub fn category(&self) -> Result<String, ReadFieldError> {
        // A bare key leaves the reading to the reader of a field, as in
        // `title`.
        if self.is_unset_field("category") {
            return Ok(String::new());
        }
        Ok(join_lines(
            &self.read_field("category")?.unwrap_or_default(),
        ))
    }

    /// Returns the key of the composed block each line of the file opens, by
    /// the line, counted from 1.
    ///
    /// The block opens the file, so its block line `n` is the file's line
    /// `n + 1`. A block the reader rejects, and a mapping whose keys the line
    /// grammar cannot place, name no key here and are read by the line
    /// grammar.
    pub fn line_keys(&self) -> BTreeMap<usize, &str> {
        let key_at = self.key_at().unwrap_or_default();
        key_at
            .into_iter()
            .map(|(line, key)| (line + 1, key))
            .collect()
    }

    /// Returns the lines of the file, counted from 1, that belong to a field
    /// of one of the keys `fields`: its key line and the lines that continue
    /// it.
    ///
    /// `lines` are the lines of the file the block opens, split at its
    /// newlines, the block's own lines among them, as a caller reads or
    /// masks the file. The key lines a strict reader composes say which line
    /// opens a field where the block composes, and the line grammar says it
    /// otherwise.
    pub fn field_line_ranges(&self, lines: &[&str], fields: &[&str]) -> BTreeSet<usize> {
        let mut result = BTreeSet::new();
        let end = self.end_line_index();
        let key_at = self.key_at();
        let mut current = None;
        for (index, line) in lines.iter().enumerate().take(end).skip(1) {
            let line = text::lstrip_chars(line, "\u{feff}");
            let line_number = index + 1;
            let key = match &key_at {
                Some(key_at) => key_at.get(&index).copied(),
                None => grammar::key_of(line),
            };
            if let Some(key) = key {
                current = Some(key);
                if fields.contains(&key) {
                    result.insert(line_number);
                }
                continue;
            }
            // Under the line grammar a line at column 0 whose key is outside
            // the key grammar, such as one with spaces, still ends the field,
            // so its lines are not the field's above it, while a sequence item
            // (`- https://...`) or the rest of a flow collection
            // (`https://b]`) at column 0 continues it, colon and all: only a
            // colon a blank or the end follows opens a key.
            if key_at.is_none() {
                let dedented = !line.starts_with([' ', '\t']);
                let item = patterns::ITEM_LINE.match_start(line).is_some();
                if dedented && !text::strip(line).is_empty() && !line.starts_with('#') && !item {
                    current = None;
                    continue;
                }
            }
            if current.is_some_and(|key| fields.contains(&key)) {
                result.insert(line_number);
            }
        }
        result
    }

    /// Returns the key each key line of the block opens, by its block line,
    /// or `None` where the line grammar reads the keys.
    ///
    /// The key lines a strict reader composes are those of a mapping a
    /// writer can address. A block the reader rejects, and a mapping with no
    /// key line at column 0, are read by the line grammar, and a block that
    /// is no mapping has no key line at all.
    pub fn key_at(&self) -> Option<BTreeMap<usize, &str>> {
        let block = self.block();
        match block.kind {
            BlockKind::NonMapping => Some(BTreeMap::new()),
            BlockKind::Mapping if !block.keys.is_empty() => Some(
                block
                    .keys
                    .iter()
                    .filter_map(|key| Some((key.line, key.key.as_deref()?)))
                    .collect(),
            ),
            BlockKind::Mapping | BlockKind::Empty | BlockKind::Invalid => None,
        }
    }

    /// Returns the byte offset of the line before which fields are added:
    /// the line [`grammar::end_line`] names.
    pub fn block_end(&self) -> usize {
        self.line_starts()[self.end_line_index()]
    }

    /// Returns the bytes of the first field of `key`, or `None` where the
    /// block has no such field.
    ///
    /// A field is its key line and the lines up to the next key. The key
    /// lines a strict reader composes bound it where the block composes as
    /// a mapping a writer can address, so a quoted key, a quoted scalar
    /// continued at column 0 and a flow collection across lines each stay
    /// one field. Otherwise the line grammar bounds it: the key line and the
    /// lines of [`patterns::FIELD_EXTENT`] below it, or of
    /// [`patterns::VALUED_EXTENT`] where the key line holds a value, after
    /// which a sequence item at column 0 is text. The last field runs to the
    /// line [`grammar::end_line`] names.
    ///
    /// # Panics
    ///
    /// Panics where the line grammar bounds the field and the pattern built
    /// for `key` is past the gateway's size limit, as it is for a key of
    /// about 514,000 bytes or more.
    pub fn field_span(&self, key: &str) -> Option<Range<usize>> {
        let block = self.block();
        let text = self.as_str();
        if block.kind == BlockKind::Mapping && !block.keys.is_empty() {
            let keys = &block.keys;
            let position = keys
                .iter()
                .position(|line| line.key.as_deref() == Some(key))?;
            let end = keys
                .get(position + 1)
                .map_or_else(|| self.end_line_index(), |next| next.line);
            let starts = self.line_starts();
            let start = starts[keys[position].line];
            let end_offset = starts.get(end).copied().unwrap_or(text.len());
            return Some(start..end_offset);
        }
        // The extent patterns hold no lookaround, so the search of a whole
        // block runs on the automaton and cannot panic.
        let extent = patterns::field_extent(key);
        let matched = extent.search(text)?;
        // A sequence item at column 0 is the value of a key with none on its
        // line, but for node properties and a comment: after a value it is
        // text, outside the field.
        let value = matched
            .get(1)
            .expect("the value of a key line should be a group of every match");
        let value = grammar::uncommented(value, None);
        if patterns::PROPERTIES_THEN_SPACE_OR_END
            .sub_with(value, |_| "")
            .is_empty()
        {
            return Some(matched.range());
        }
        let valued = patterns::valued_extent(key);
        let matched = valued
            .search(text)
            .expect("the valued extent should match where the field extent does");
        Some(matched.range())
    }

    /// Returns the fields of the block, or `None` where the line grammar
    /// reads them.
    ///
    /// A block the reader rejects is read by the line grammar, so no reader
    /// fails on a block a writer edits. A body with no content, or one that is
    /// no mapping, has no field: a `key:` inside a list is text of the list.
    pub fn scalar_fields(&self) -> Option<&[Field]> {
        let block = self.block();
        match block.kind {
            BlockKind::Mapping => Some(&block.fields),
            BlockKind::Empty | BlockKind::NonMapping => Some(&[]),
            BlockKind::Invalid => None,
        }
    }

    /// Returns the value of `key` as the line grammar reads it, or `None`
    /// where the block has no such field.
    ///
    /// This is how [`Self::read_field`] reads a block a strict reader
    /// rejects. A plain `key: value` reads as its value stripped, and a value
    /// in quotes as its text. A block scalar (`|` or `>`, with any chomping
    /// or indentation indicators, as `|-`, `>+` or `|2`) reads as its body:
    /// a literal `|` keeps its line breaks, and a folded `>` joins the lines
    /// that hold text with a space, where a blank line breaks a paragraph.
    /// The text after the indicator on its line (`key: > one line.`) is the
    /// value where no indented body follows. A bare `key:` over an indented
    /// body is a plain scalar of several lines and folds as `>` does. An
    /// empty block body reads as the empty text.
    ///
    /// # Panics
    ///
    /// Panics where the pattern built for `key` is past the gateway's size
    /// limit, as it is for a key of about 514,000 bytes or more.
    pub fn read_field_lines(&self, key: &str) -> Option<String> {
        let block = self.unmarked();
        let frontmatter = block.as_str();
        // The key line: its colon followed by a blank or the end of the line,
        // as the whole line grammar has it.
        let key_value = patterns::key_value(key);
        let matched = key_value.search(frontmatter)?;
        let rest = matched
            .get(1)
            .expect("the rest of a key line should be a group of every match");
        // Node properties are not the value.
        let value = patterns::PROPERTIES_THEN_BLANK_OR_END.sub_with(text::strip(rest), |_| "");
        let lines: Vec<&str> = frontmatter.split('\n').collect();
        let first = frontmatter[..matched.start()].matches('\n').count() + 1;
        let below = lines
            .get(first..grammar::end_line(&lines))
            .unwrap_or_default();
        // A comment after a quoted value starts past its closing quote, and a
        // quote inside the text (an apostrophe) is text. A quote that closes on
        // a line below folds the lines up to it as a plain value's, and stops
        // at the next key line or the end of the block.
        if let Some(quote) = value.chars().next().and_then(Quote::of) {
            if let Some(close) = grammar::quote_close(&value) {
                return Some(scalar::unquote(&value[..=close]).into_owned());
            }
            let mut parts = vec![&*value];
            for line in below {
                if grammar::key_of(line).is_some() {
                    break;
                }
                let stripped = text::strip(line);
                // The quote put before the line is one byte, so a position in
                // the joined text is one past the same byte of the line: the
                // slice up to the close keeps the closing quote.
                if let Some(close) = grammar::quote_close(&format!("{}{stripped}", quote.as_char()))
                {
                    parts.push(&stripped[..close]);
                    break;
                }
                parts.push(stripped);
            }
            return Some(scalar::unquote(&grammar::fold_lines(&parts.join("\n"))).into_owned());
        }
        // A flow collection reads as its text up to the closing bracket: a
        // ` #` inside its quotes is kept, and a comment outside them dropped.
        // A bracket that never closes reads to the next key line or the end
        // of the block, where the line grammar places the lines.
        if value.starts_with(['[', '{']) {
            let mut walked = grammar::flow_depth(&value, FlowDepth::default());
            let mut parts = vec![grammar::uncommented(&value, None)];
            for line in below {
                if walked.depth == 0 || grammar::key_of(line).is_some() {
                    break;
                }
                parts.push(grammar::uncommented(line, walked.quote));
                walked = grammar::flow_depth(line, walked);
            }
            parts.retain(|part| !part.is_empty());
            return Some(parts.join(" "));
        }
        if !value.starts_with(['|', '>']) {
            return plain_value(frontmatter, key, &value);
        }
        block_value(frontmatter, key)
    }

    /// Returns whether `key` is absent or holds the plain `null` that unsets
    /// a field.
    ///
    /// A plain `null` in lower case, with a comment after it or none, is the
    /// one spelling that unsets a field, and a quoted or block `null` is text.
    /// The line grammar asks the repair's own test of no value of the field
    /// as written, since a value unquoted first would read an authored
    /// `'null'` as the word that unsets it.
    ///
    /// # Panics
    ///
    /// Panics where the line grammar reads the block and `key` holds a line
    /// break: the field's first line is then no key line, and a key line
    /// holds the colon after its key. Panics there too where the pattern
    /// built for `key` is past the gateway's size limit, as it is for a key
    /// of about 514,000 bytes or more.
    pub fn is_unset_field(&self, key: &str) -> bool {
        if let Some(fields) = self.scalar_fields() {
            return match field_of(fields, key) {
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

/// Returns the value a line of a block holds, for a search of one line.
///
/// Leading byte order marks are skipped as in [`Frontmatter::block`].
/// A key and its colon, the node properties after them and the quotes around
/// the value are stripped ([`scalar::unquote`]); a line that opens no key is
/// stripped of its white space alone. This is the reverse of the quoting a
/// writer does, kept beside it. Where [`Frontmatter::read_field`] reads the
/// value of a whole field, this reads one line, so a match keeps its line.
///
/// `key` is what the caller knows of the key the line opens, from
/// [`Frontmatter::line_keys`]: a key of the composed block opens the line in
/// any spelling, so a key outside the line grammar, one with spaces or one
/// whose quotes escape or double a quote, is stripped too. A key of the
/// composed block that is the empty text reads as [`LineKey::Unkeyed`], as
/// v1 reads the two alike.
pub fn field_value<'l>(line: &'l str, key: LineKey<'_>) -> Cow<'l, str> {
    let line = text::lstrip_chars(line, "\u{feff}");
    let opened = match key {
        LineKey::Unkeyed | LineKey::Composed("") => return Cow::Borrowed(text::strip(line)),
        LineKey::Grammar => None,
        LineKey::Composed(key) => Some(key),
    };
    let keyed_value = patterns::keyed_value(opened);
    let Some(matched) = keyed_value.match_start(line) else {
        return Cow::Borrowed(text::strip(line));
    };
    // A node property is not the value, and neither is a comment after it:
    // past the closing quote of a quoted one, from the ` #` of a plain one.
    let rest = text::strip(&line[matched.end()..]);
    match patterns::PROPERTIES_THEN_BLANK.sub_with(rest, |_| "") {
        Cow::Borrowed(value) => unquoted_value(value),
        Cow::Owned(value) => Cow::Owned(unquoted_value(&value).into_owned()),
    }
}

/// Returns `text` joined into one line: its lines stripped, with a space
/// between each two.
pub fn join_lines(text: &str) -> String {
    text::strip(text)
        .split('\n')
        .map(text::strip)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns the value of the field of `key` in `fields`, or `None` where none
/// has that key.
fn field_of<'f>(fields: &'f [Field], key: &str) -> Option<&'f FieldValue> {
    fields
        .iter()
        .find(|field| field.key == key)
        .map(|field| &field.value)
}

/// Returns `value` with each carriage return read as a line break and each
/// NUL dropped.
fn cleaned<'a>(value: Cow<'a, str>) -> Cow<'a, str> {
    if !value.contains(['\r', '\0']) {
        return value;
    }
    Cow::Owned(text::universal_newlines(&value).replace('\0', ""))
}

/// Returns the value [`field_value`] reads from the text after a key's colon
/// and the node properties: a quoted scalar unquoted, or a plain one without
/// its comment.
fn unquoted_value(value: &str) -> Cow<'_, str> {
    let Some(quote) = value
        .chars()
        .next()
        .filter(|&char| Quote::of(char).is_some())
    else {
        return scalar::unquote(grammar::uncommented(value, None));
    };
    // A quote that closes on a later line: the opening quote is no text of
    // the value, and a quote inside the text (an apostrophe) is text.
    match grammar::quote_close(value) {
        Some(close) => scalar::unquote(&value[..=close]),
        None => Cow::Owned(scalar::unquote(&format!("{value}{quote}")).into_owned()),
    }
}

/// Returns the value of a plain field of `key` as the line grammar reads it,
/// for [`Frontmatter::read_field_lines`]: `value`, the text on its key line,
/// and the lines that continue it, or `None` where they hold no text.
///
/// The lines fold as YAML folds a plain scalar, without the comment lines
/// and the ` #` comments outside quotes. A bare key's value is its body,
/// which takes the sequence items at column 0 too, as the composed block
/// reads them, and a bare key over a quoted body reads the quoted scalar, as
/// a quote on the key line does.
fn plain_value(frontmatter: &str, key: &str, value: &str) -> Option<String> {
    let plain_body = patterns::plain_body(key, value.is_empty());
    let body = plain_body.search(frontmatter).map_or("", |matched| {
        matched
            .get(2)
            .expect("the body of a field should be a group of every match")
    });
    let mut kept = Vec::new();
    // The quote a line leaves open: the lines up to its close are text.
    let mut quote = None;
    for line in iter::once(value).chain(body.split('\n')) {
        if quote.is_none() && text::lstrip(line).starts_with('#') {
            continue;
        }
        kept.push(grammar::uncommented(line, quote));
        quote = grammar::flow_depth(line, FlowDepth { depth: 0, quote }).quote;
    }
    let text = kept.join("\n");
    if text::strip(&text).is_empty() {
        return None;
    }
    let opened = text::lstrip(&text);
    let quote = if value.is_empty() {
        opened.chars().next().and_then(Quote::of)
    } else {
        None
    };
    let Some(quote) = quote else {
        return Some(grammar::fold_lines(&text));
    };
    // A quote closes only at the end of a line, so one inside the text, an
    // apostrophe, is text; the lines are walked one by one, as the quoted
    // value of a key line walks the lines below it.
    let mut parts = Vec::new();
    for (index, quoted) in opened.split('\n').enumerate() {
        let line = if index == 0 {
            Cow::Borrowed(quoted)
        } else {
            Cow::Owned(format!("{}{quoted}", quote.as_char()))
        };
        if let Some(close) = grammar::quote_close(&line) {
            parts.push(if index == 0 {
                &quoted[..=close]
            } else {
                &quoted[..close]
            });
            break;
        }
        parts.push(quoted);
    }
    Some(scalar::unquote(&grammar::fold_lines(&parts.join("\n"))).into_owned())
}

/// Returns the value of a field of `key` whose value is a block scalar as the
/// line grammar reads it, for [`Frontmatter::read_field_lines`], or `None`
/// where no key line of `key` holds a header the line grammar reads.
///
/// Any header is taken, node properties and the chomping and indentation
/// indicators among them, and text after it on its line. The body is the
/// indented lines below, blank lines inside it kept so a folded break
/// stays. It ends at the first line indented less than the indentation
/// indicator says, or less than its first line of text where there is none.
fn block_value(frontmatter: &str, key: &str) -> Option<String> {
    let block_body = patterns::block_body(key);
    let matched = block_body.search(frontmatter)?;
    let group = |group| {
        matched
            .get(group)
            .expect("each part of a block scalar's field should be a group of every match")
    };
    let (indicator, header, inline, body) = (group(1), group(2), group(3), group(4));
    // With no indented body, the text on the header's line is the value,
    // unless it is a comment.
    if body.is_empty() {
        let inline = text::strip(inline);
        return Some(if inline.starts_with('#') { "" } else { inline }.to_owned());
    }
    let lines: Vec<&str> = body.split('\n').collect();
    let indent = match patterns::INDENT_DIGIT.search(header) {
        Some(digit) => digit
            .as_str()
            .parse()
            .expect("the indentation indicator should be one digit"),
        None => lines
            .iter()
            .find(|line| !text::strip(line).is_empty())
            .map_or(0, |line| indentation(line)),
    };
    let mut kept = Vec::new();
    for line in &lines {
        if !text::strip(line).is_empty() && indentation(line) < indent {
            break;
        }
        kept.push(*line);
    }
    let body = text::dedent(&kept.join("\n"));
    if indicator == ">" {
        return Some(grammar::fold_lines(&body));
    }
    Some(text::strip(&body).to_owned())
}

/// Returns how wide the white space that opens `line` is, in code points.
fn indentation(line: &str) -> usize {
    text::len(line) - text::len(text::lstrip(line))
}
