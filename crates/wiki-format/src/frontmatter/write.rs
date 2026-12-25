//! Creating, repairing and checking frontmatter fields.

use std::borrow::Cow;
use std::collections::HashSet;

use wiki_pytext::text;
use wiki_yaml::ScalarStyle;

use crate::PLACEHOLDER;
use crate::frontmatter::BYTE_ORDER_MARK;
use crate::frontmatter::FENCE;
use crate::frontmatter::Frontmatter;
use crate::frontmatter::block::BlockKind;
use crate::frontmatter::block::FieldValue;
use crate::frontmatter::grammar;
use crate::frontmatter::grammar::Nulls;
use crate::frontmatter::grammar::Quote;
use crate::frontmatter::scalar;
use crate::patterns;

/// A literal description starts two columns past its field name's indentation.
const DESC_INDENT: &str = "  ";

/// The keys whose values the tool owns and a repair rewrites whole: the name
/// and the two stamps.
const OWNED: [&str; 3] = ["name", "created", "updated"];

/// The keys a repair removes where they are unset.
const REMOVED: [&str; 2] = ["title", "category"];

/// Optional steps in a frontmatter repair.
///
/// By default a repair fills required fields and leaves the field order,
/// title and category alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RepairOptions {
    /// Removes a `title` field that holds no value, or the word `null`.
    pub title: bool,
    /// Removes a `category` field that holds no value, or the word `null`.
    pub category: bool,
    /// Puts the fields in the order of the schema once the rest is done
    /// ([`Frontmatter::order`]).
    pub order: bool,
}

/// An error editing a frontmatter field or checking a proposed repair.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RepairError {
    /// The field has no key line with a separating colon. This can happen
    /// when the last line of an unclosed block is itself the key line.
    #[error("the field of {0:?} holds no key line")]
    NoKeyLine(String),
}

impl Frontmatter {
    /// Refreshes the name and fills missing or blank descriptions and stamps.
    ///
    /// The repair removes byte order marks at line starts and stray blank
    /// lines ([`Self::strip_blank_lines`]). It replaces the whole `name` field,
    /// fills a blank `desc` with `...` (inserting it after the name if absent),
    /// then fills `created` before `updated` with `now` ([`Self::fill_stamp`]).
    /// Edits preserve the spelling, tags and anchors of keys and retain
    /// comments outside quoted values and block scalar bodies.
    ///
    /// If requested, the repair removes leading unset `category` fields,
    /// then unset `title` fields, keeping their comments at column zero.
    /// Quoted and block scalar spellings of `null` are values ([`Nulls::Null`]).
    /// Optional schema ordering ([`Self::order`]) runs last, followed by a
    /// second pass over blanks that the move may have exposed.
    ///
    /// # Errors
    ///
    /// Returns [`RepairError::NoKeyLine`] if the key of a field the repair
    /// edits is the last line of a block with no closing fence.
    pub fn repair(
        &self,
        name: &str,
        now: &str,
        options: RepairOptions,
    ) -> Result<Self, RepairError> {
        let block = self.unmarked().strip_blank_lines();
        let (mut block, name_end) = block.refresh_name(name)?;
        block = block.fill_blank("desc", PLACEHOLDER, || name_end)?;
        block = block.fill_stamp("created", now, Some("updated"))?;
        block = block.fill_stamp("updated", now, None)?;
        if options.category {
            block = block.remove_unset("category")?;
        }
        if options.title {
            block = block.remove_unset("title")?;
        }
        if options.order {
            block = block.order().strip_blank_lines();
        }
        Ok(block)
    }

    /// Keep the insertion point. Replacing a name that closed an earlier
    /// quote can change how the line grammar reads the new field.
    fn refresh_name(&self, name: &str) -> Result<(Self, usize), RepairError> {
        let (span, fresh) = if let Some(span) = self.field_span("name") {
            let (spelling, indicator, body) = key_line(&self.as_str()[span.clone()], "name")?;
            let (tail, lines) = self.field_comments("name", indicator, body);
            (
                span,
                format!("{spelling}: {}{tail}\n{lines}", scalar::quote(name)),
            )
        } else {
            let at = self.block_end();
            (at..at, format!("name: {}\n", scalar::quote(name)))
        };
        let name_end = span.start + fresh.len();
        Ok((self.splice(span, &fresh), name_end))
    }

    /// Readers use the first occurrence. Stop as soon as that value is set.
    fn remove_unset(mut self, key: &str) -> Result<Self, RepairError> {
        while let Some(span) = self.field_span(key) {
            let (_, indicator, body) = key_line(&self.as_str()[span.clone()], key)?;
            if !grammar::is_valueless(indicator, body, Nulls::Null) {
                break;
            }
            let (tail, comments) = self.field_comments(key, indicator, body);
            let tail = (!tail.is_empty()).then(|| text::strip(&tail));
            let lines = comments.split('\n').filter(|line| !line.is_empty());
            let kept: String = tail
                .into_iter()
                .chain(lines.map(text::lstrip))
                .map(|line| format!("{line}\n"))
                .collect();
            self = self.splice(span, &kept);
        }
        Ok(self)
    }

    /// Inserts an authored title if the block has no `title` field.
    ///
    /// The field goes immediately after `name`, or at [`Self::block_end`]
    /// when the name is absent. The title uses [`scalar::quote`] and also
    /// quotes the word `null` to distinguish it from a placeholder.
    #[must_use = "a writer returns the block it writes and leaves this one as it is"]
    pub fn seed_title(&self, title: &str) -> Self {
        if self.field_span("title").is_some() {
            return self.clone();
        }
        let value = if title == "null" {
            Cow::Borrowed("'null'")
        } else {
            scalar::quote(title)
        };
        self.seeded_title(&value)
    }

    /// Inserts `title: null` in the same place as [`Self::seed_title`] if absent.
    #[must_use = "a writer returns the block it writes and leaves this one as it is"]
    pub fn seed_title_placeholder(&self) -> Self {
        if self.field_span("title").is_some() {
            return self.clone();
        }
        self.seeded_title("null")
    }

    /// Sets the `updated` stamp to `now`.
    ///
    /// # Errors
    ///
    /// Returns [`RepairError::NoKeyLine`] where [`Self::restamp`] does.
    pub fn restamp_updated(&self, now: &str) -> Result<Self, RepairError> {
        self.restamp("updated", now)
    }

    /// Replaces the entire stamp field named `key` with `now`.
    ///
    /// Replacing the whole [`Self::field_span`] removes stale continuation
    /// lines. The replacement preserves the key spelling, both key and value
    /// properties, the key line's line ending and all comments. A missing
    /// stamp is added as in [`Self::fill_stamp`].
    ///
    /// [`scalar::quote`] protects the timestamp text, including any literal
    /// backslashes in the format.
    ///
    /// # Errors
    ///
    /// Returns [`RepairError::NoKeyLine`] where the first line of the field
    /// of `key` has no separating colon, as in an unclosed block whose
    /// final line is the key line.
    ///
    /// # Panics
    ///
    /// Panics where [`Self::field_span`] does on `key`.
    pub fn restamp(&self, key: &str, now: &str) -> Result<Self, RepairError> {
        let Some(span) = self.field_span(key) else {
            return self.fill_stamp(key, now, None);
        };
        let field = &self.as_str()[span.clone()];
        let (spelling, indicator, body) = key_line(field, key)?;
        // A block of CRLF lines, as the merge driver reads a file, keeps its
        // line ending.
        let (indicator, eol) = indicator
            .strip_suffix('\r')
            .map_or((indicator, "\n"), |indicator| (indicator, "\r\n"));
        let (tail, comments) = self.field_comments(key, indicator, body);
        // A tag or anchor may follow the key on a later line, even past a
        // comment. Read the properties before discarding the continuation.
        let properties = if body.is_empty() {
            grammar::properties(indicator)
        } else {
            let lines = text::split_lines(&field[spelling.len()..])
                .map(|line| grammar::uncommented(line, None));
            grammar::properties(&lines.collect::<Vec<_>>().join(" "))
        };
        let now = scalar::quote(now);
        let spelling = text::lstrip_chars(spelling, BYTE_ORDER_MARK);
        let stamp = format!("{spelling}: {properties}{now}{tail}{eol}{comments}");
        Ok(self.splice(span, &stamp))
    }

    /// Writes `now` only if the stamp field named `key` is missing or blank.
    ///
    /// A blank field ([`Nulls::Blank`]) keeps its key and comments. A missing
    /// field goes before `before` if that key exists, otherwise at
    /// [`Self::block_end`]. Timestamps use the same quoting as [`Self::restamp`].
    /// Any existing value, including a multiline scalar or a sequence, stays
    /// untouched for lint to check.
    ///
    /// # Errors
    ///
    /// Returns [`RepairError::NoKeyLine`] where the first line of the field
    /// of `key` holds no colon, as [`Self::restamp`] does.
    ///
    /// # Panics
    ///
    /// Panics where [`Self::field_span`] does on `key` or `before`.
    pub fn fill_stamp(
        &self,
        key: &str,
        now: &str,
        before: Option<&str>,
    ) -> Result<Self, RepairError> {
        self.fill_blank(key, now, || {
            before
                .and_then(|before| self.field_span(before))
                .map_or_else(|| self.block_end(), |span| span.start)
        })
    }

    /// Only look for an insertion point when the field is missing.
    fn fill_blank(
        &self,
        key: &str,
        value: &str,
        insert_at: impl FnOnce() -> usize,
    ) -> Result<Self, RepairError> {
        let Some(span) = self.field_span(key) else {
            let at = insert_at();
            let value = scalar::quote(value);
            return Ok(self.splice(at..at, &format!("{key}: {value}\n")));
        };
        let (spelling, indicator, body) = key_line(&self.as_str()[span.clone()], key)?;
        if !grammar::is_valueless(indicator, body, Nulls::Blank) {
            return Ok(self.clone());
        }
        let (tail, comments) = self.field_comments(key, indicator, body);
        let properties = grammar::properties(indicator);
        let value = scalar::quote(value);
        let field = format!("{spelling}: {properties}{value}{tail}\n{comments}");
        Ok(self.splice(span, &field))
    }

    /// Reads comments using the scalar style the composer found, where it has one.
    fn field_comments(&self, key: &str, indicator: &str, body: &str) -> (String, String) {
        match self.block().field(key) {
            Some(FieldValue::Scalar(scalar)) if scalar.style == ScalarStyle::Plain => {
                grammar::plain_comments(indicator, body)
            }
            _ => grammar::field_comments(indicator, body),
        }
    }

    /// Returns the block with the field `title: value` on the line after the
    /// field of `name`, or on the line [`Self::block_end`] names.
    fn seeded_title(&self, value: &str) -> Self {
        let at = self
            .field_span("name")
            .map_or_else(|| self.block_end(), |span| span.end);
        self.splice(at..at, &format!("title: {value}\n"))
    }
}

/// Creates a page's frontmatter with empty tags and sources.
///
/// Values use [`scalar::quote`]. Multiline descriptions use a literal block
/// unless a character requires a double-quoted escape. Supply `...` as the
/// placeholder when there is no description.
pub fn build_frontmatter(name: &str, created: &str, updated: &str, desc: &str) -> Frontmatter {
    let name = scalar::quote(name);
    let desc = description(desc);
    let created = scalar::quote(created);
    let updated = scalar::quote(updated);
    Frontmatter::new(format!(
        "{FENCE}\n\
         name: {name}\n\
         desc: {desc}\n\
         tags: []\n\
         sources: []\n\
         created: {created}\n\
         updated: {updated}\n\
         {FENCE}"
    ))
}

fn description(desc: &str) -> Cow<'_, str> {
    if !desc.contains('\n')
        || patterns::ESCAPED_CHARS
            .search(&desc.replace('\n', ""))
            .is_some()
    {
        return scalar::quote(desc);
    }
    // Without an explicit indentation indicator, YAML can absorb leading
    // spaces on the first content line into the indent or reject a tab.
    let first = desc.split('\n').find(|line| !text::strip(line).is_empty());
    let mut literal = String::from("|");
    if first.is_some_and(|line| line.starts_with([' ', '\t'])) {
        literal.push_str(&DESC_INDENT.len().to_string());
    }
    for line in desc.split('\n').map(text::rstrip) {
        literal.push('\n');
        if !line.is_empty() {
            literal.push_str(DESC_INDENT);
            literal.push_str(line);
        }
    }
    Cow::Owned(literal)
}

/// Checks whether a proposed repair would break the block or lose fields.
///
/// The planner calls this on closed blocks, excluding non-mappings and
/// mappings without editable keys. A repair must not introduce the first
/// YAML issue, invalidate a readable mapping, or absorb any generated
/// field into a scalar. A quoted field owned by the tool may itself
/// contain what looks like a key or sequence item ([`folds_structure`]).
/// Replacing the field would erase that line.
///
/// When repairing malformed input, the output must retain every key the
/// line grammar recognized except `title` and `category`, which can be reset.
///
/// # Errors
///
/// Returns [`RepairError::NoKeyLine`] if a quoted field being checked lacks
/// a separating colon. Checks stop at the first unsafe edit.
pub fn repair_breaks_frontmatter(
    before: &Frontmatter,
    after: &Frontmatter,
) -> Result<bool, RepairError> {
    let read = before.block();
    let written = after.block();
    if !written.issues.is_empty() && read.issues.is_empty() {
        return Ok(true);
    }
    if written.kind == BlockKind::Invalid {
        // A duplicate key can draw an issue in a readable mapping. Losing
        // the mapping itself (for example, by orphaning an alias) is worse.
        return Ok(read.kind == BlockKind::Mapping);
    }
    if read.kind == BlockKind::Mapping {
        for key in OWNED {
            let quoted = matches!(
                read.field(key),
                Some(FieldValue::Scalar(scalar))
                    if matches!(scalar.style, ScalarStyle::DoubleQuoted | ScalarStyle::SingleQuoted)
            );
            if quoted && folds_structure(key, before.field_text(key).unwrap_or_default())? {
                return Ok(true);
            }
        }
    }
    // Index the written keys once. A damaged block can have many custom fields.
    let present: HashSet<&str> = written
        .fields
        .iter()
        .map(|field| field.key.as_str())
        .collect();
    if !present.contains("desc") || OWNED.iter().any(|key| !present.contains(key)) {
        return Ok(true);
    }
    if read.kind == BlockKind::Mapping {
        return Ok(false);
    }
    let mut keys = before.as_str().split('\n').filter_map(grammar::key_of);
    Ok(keys.any(|key| !REMOVED.contains(&key) && !present.contains(key)))
}

/// Checks whether a multiline quoted value includes a key or sequence item.
///
/// `field` includes the key line and its continuations, as returned by
/// [`Frontmatter::field_text`]. Lines after the closing quote do not count.
///
/// # Errors
///
/// Returns [`RepairError::NoKeyLine`] if the key line has no separating colon.
pub fn folds_structure(key: &str, field: &str) -> Result<bool, RepairError> {
    let (_, indicator, body) = key_line(field, key)?;
    let after_colon = grammar::after_colon(indicator);
    let value = grammar::without_properties(text::strip(after_colon));
    let Some(quote) = value.chars().next().and_then(Quote::of) else {
        return Ok(false);
    };
    if grammar::quote_close(value).is_some() {
        return Ok(false);
    }
    for line in body.split('\n') {
        let keyed = patterns::KEYED_LINE.match_start(line).is_some();
        let item = patterns::ITEM_LINE.match_start(line).is_some();
        if keyed || item {
            return Ok(true);
        }
        if grammar::scalar_end(text::strip(line), quote.as_char()).is_some() {
            break;
        }
    }
    Ok(false)
}

/// Returns the key as written, the rest of its line starting at the colon,
/// and the lines below it.
///
/// # Errors
///
/// Returns [`RepairError::NoKeyLine`] where the first line of `field` holds
/// no separating colon.
fn key_line<'f>(field: &'f str, key: &str) -> Result<(&'f str, &'f str, &'f str), RepairError> {
    let (line, body) = field.split_once('\n').unwrap_or((field, ""));
    // A key can have its own anchor and tag. A colon in a tag is
    // not the one that separates the key from its value.
    let Some(prefix) = patterns::KEYED_LINE.match_start(line.strip_suffix('\r').unwrap_or(line))
    else {
        return Err(RepairError::NoKeyLine(key.to_owned()));
    };
    let colon = text::rstrip_chars(prefix.as_str(), " \t").len() - 1;
    let (spelling, indicator) = line.split_at(colon);
    Ok((spelling, indicator, body))
}
