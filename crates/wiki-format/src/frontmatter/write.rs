//! The writers of a frontmatter block, and the check that a repair keeps a
//! block whole.

use std::borrow::Cow;
use std::collections::HashSet;

use wiki_pytext::text;
use wiki_yaml::ScalarStyle;

use crate::frontmatter::Frontmatter;
use crate::frontmatter::block::BlockKind;
use crate::frontmatter::block::FieldValue;
use crate::frontmatter::grammar;
use crate::frontmatter::grammar::Comments;
use crate::frontmatter::grammar::FlowDepth;
use crate::frontmatter::grammar::Nulls;
use crate::frontmatter::grammar::Quote;
use crate::frontmatter::scalar;
use crate::patterns;

/// The keys a repair writes into every block: the name, the description and
/// the two stamps.
const WRITTEN: [&str; 4] = ["name", "desc", "created", "updated"];

/// The keys whose values the tool owns and a repair rewrites whole: the name
/// and the two stamps.
const OWNED: [&str; 3] = ["name", "created", "updated"];

/// The keys a repair removes where they are unset.
const REMOVED: [&str; 2] = ["title", "category"];

/// The keys [`Frontmatter::order`] puts first, in their order. Any other key
/// follows them, and then the stamps of [`STAMPS`].
const HEAD: [&str; 6] = ["name", "title", "desc", "category", "tags", "sources"];

/// The keys [`Frontmatter::order`] puts last, in their order: the stamps the
/// tool owns.
const STAMPS: [&str; 2] = ["created", "updated"];

/// What a repair of a block does beside what it always does.
///
/// Each is off by default, as a writer that only fills a block leaves it.
/// A planner turns each on.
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

/// Why a writer of a block, or the check of a repair, gives no answer
/// where v1 raises.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RepairError {
    /// The first line of the field of a key a writer edits, or the check of
    /// a repair reads, holds no colon, where v1 raises `IndexError`.
    ///
    /// The field spans no line where its key line is the last line of a
    /// block with no closing fence. It also starts a line early in a closed
    /// block a planner repairs, where the first line of the body opens with
    /// two byte order marks or more, so every key line the strict reader
    /// names is the line above it: the repair strips one mark and the reader
    /// one more, so a repaired block keeps the shift where the line opens
    /// with three or more.
    #[error("the field of {0:?} holds no key line")]
    NoKeyLine(String),
}

impl Frontmatter {
    /// Returns the block without the blank lines that are no content of a
    /// value.
    ///
    /// A blank line between fields of one line is never structure, so the
    /// strays go. Inside a value of several lines it is content: a break
    /// between paragraphs of a block scalar (`|`, `>`), of a plain scalar or
    /// of a quoted one. So a run of blank lines is kept where the value goes
    /// on after it, as where the next line is indented or a quoted scalar or
    /// a flow collection is still open, and at the end of a block scalar
    /// that keeps its last newlines (`|+`, `>+`), whose newlines are its
    /// value, at any depth, so a `- k: |+` item keeps its blank lines too. A
    /// line of white space inside a block scalar that is indented past its
    /// body is content, its spaces past the body's indentation. Every line
    /// kept is written as it was.
    #[must_use = "a writer returns the block it writes and leaves this one as it is"]
    pub fn strip_blank_lines(&self) -> Self {
        if self
            .as_str()
            .split('\n')
            .all(|line| !text::strip(line).is_empty())
        {
            return self.clone();
        }
        let lines: Vec<&str> = self.as_str().split('\n').collect();
        let mut result = Vec::with_capacity(lines.len());
        // Blank lines are held until the line after them shows what they are.
        let mut pending = Vec::new();
        let mut in_block = false;
        let mut header_indent = 0;
        // The indentation of the open block scalar's body, once a line sets it.
        let mut block_indent = None;
        let mut keep_chomp = false;
        let mut quote: Option<Quote> = None;
        let mut flow = FlowDepth::default();
        for line in lines {
            // Every line of an open quoted scalar or flow collection is
            // content up to the line that closes it, or, for a bracket never
            // closed, up to the key line the line grammar reads next.
            if let Some(open) = quote {
                result.append(&mut pending);
                result.push(line);
                if grammar::quote_close(&format!("{}{line}", open.as_char())).is_some() {
                    quote = None;
                }
                continue;
            }
            if flow.depth > 0 && grammar::key_of(line).is_none() {
                if text::strip(line).is_empty() {
                    pending.push(line);
                    continue;
                }
                result.append(&mut pending);
                result.push(line);
                flow = grammar::flow_depth(line, flow);
                continue;
            }
            flow = FlowDepth::default();
            if text::strip(line).is_empty() {
                if in_block && block_indent.is_some_and(|indent| text::len(line) > indent) {
                    result.append(&mut pending);
                    result.push(line);
                } else {
                    pending.push(line);
                }
                continue;
            }
            // An indented line goes on with a value, so the blank lines before
            // it break a paragraph, and a block scalar that keeps its last
            // newlines keeps them before the field that ends it.
            let indent = text::len(line) - text::len(text::lstrip(line));
            if indent > 0 || keep_chomp {
                result.append(&mut pending);
            }
            pending.clear();
            result.push(line);
            if in_block && indent > header_indent {
                block_indent.get_or_insert(indent);
                continue;
            }
            // Every other line ends the block scalar, and may open another, a
            // quoted scalar or a flow collection, at any depth; a line that
            // goes on with a plain value opens nothing.
            in_block = false;
            keep_chomp = false;
            let value = grammar::line_value(line);
            let value = patterns::PROPERTIES_THEN_SPACE.sub_with(&value, |_| "");
            let opens = indent == 0 || value != text::strip(line);
            let header = patterns::BLOCK_HEADER.fullmatch(&value);
            if !opens {
                continue;
            }
            if let Some(header) = header {
                in_block = true;
                header_indent = indent;
                let indicators = header
                    .get(1)
                    .expect("the indicators should be a group of every match");
                keep_chomp = indicators.contains('+');
                block_indent = header.get(2).map(|digit| {
                    let width: usize = digit
                        .parse()
                        .expect("an indentation digit should read as a number");
                    header_indent + width
                });
            } else if value.starts_with(['"', '\'']) && grammar::quote_close(&value).is_none() {
                quote = value.chars().next().and_then(Quote::of);
            } else if value.starts_with(['[', '{']) {
                flow = grammar::flow_depth(&value, FlowDepth::default());
            }
        }
        // Blank lines past the closing fence lie outside the block.
        result.append(&mut pending);
        self.rewritten(&result.join("\n"))
    }

    /// Returns the block repaired as a planner writes it: its name refreshed
    /// to `name`, and its description and stamps filled where it lacks them
    /// or they hold no value.
    ///
    /// The steps run in this order. A byte order mark at the start of a line
    /// goes, since no field's text holds one and a line test would read a
    /// comment behind one as content. Stray blank lines go
    /// ([`Self::strip_blank_lines`]). The field of `name` is written again
    /// whole, so no line of the stale value is left as a line of the fresh
    /// one: a comment at the end of its key line stays, and so do the
    /// comment lines below it, all of them beside a plain or quoted value
    /// and those at column 0 beside a block scalar, whose indented lines are
    /// content. A block with no name gains one. A `desc` that holds no value
    /// ([`Nulls::Blank`]) takes the placeholder `...`, with its node
    /// properties and comments; a block with none gains one after the name.
    /// `created` and `updated` are filled where they hold no value, or added
    /// with the stamp `now`, `created` before `updated`
    /// ([`Self::fill_stamp`]). Then, as `options` asks, the first `category`
    /// field and the first `title` field go where they hold no value
    /// ([`Nulls::Null`]), their comments left at column 0, and so does each
    /// field of the key after them, up to the first that holds a value,
    /// since a reader reads the first field of a key; a `null` that is
    /// quoted, or the text of a block scalar, is a value. Last, as `options`
    /// asks, the fields are put in the order of the schema
    /// ([`Self::order`]), and a blank line an open quote kept, which the move
    /// may leave a stray, goes.
    ///
    /// A block whose body opens with a line of three byte order marks or
    /// more still opens with one once the repair and the strict reader have
    /// each stripped one, so the reader names every key line at the line
    /// above it, as v1 does. Where that line holds a colon, the repair
    /// writes over the field above the one it edits, as v1 does.
    ///
    /// # Errors
    ///
    /// Returns [`RepairError::NoKeyLine`] where the field of a key the
    /// repair edits holds no colon on its first line: in a block with no
    /// closing fence, and in a closed block whose body a line of marks
    /// opens. A planner turns it into the `IndexError` with which v1 ends
    /// the command, and never unwraps it.
    pub fn repair(
        &self,
        name: &str,
        now: &str,
        options: RepairOptions,
    ) -> Result<Self, RepairError> {
        let mut block = if self.as_str().contains('\u{feff}') {
            let unmarked = patterns::LINE_BOM.sub_with(self.as_str(), |_| "");
            self.rewritten(&unmarked).strip_blank_lines()
        } else {
            self.strip_blank_lines()
        };
        // The name is written again with its whole field, so no line of the
        // stale value is left behind it.
        let (span, fresh) = if let Some(span) = block.field_span("name") {
            let (indicator, body) = key_line(&block.as_str()[span.clone()], "name")?;
            let value = grammar::uncommented(grammar::after_colon(indicator), None);
            let value = patterns::PROPERTIES_THEN_SPACE.sub_with(value, |_| "");
            let comments = if value.starts_with(['|', '>']) {
                Comments::Unindented
            } else {
                Comments::Any
            };
            let (tail, _) = grammar::field_comments(indicator, "");
            let lines = grammar::comment_lines(body, comments);
            (
                span,
                format!("name: {}{tail}\n{lines}", scalar::quote(name)),
            )
        } else {
            let at = block.block_end();
            (at..at, format!("name: {}\n", scalar::quote(name)))
        };
        let name_end = span.start + fresh.len();
        block = block.splice(span, &fresh);
        // The span of the name just written is not read again: a value it
        // replaced may have closed a quote left open above it.
        if let Some(span) = block.field_span("desc") {
            let (indicator, body) = key_line(&block.as_str()[span.clone()], "desc")?;
            if grammar::is_valueless(indicator, body, Nulls::Blank) {
                let (tail, comments) = grammar::field_comments(indicator, body);
                let properties = grammar::properties(indicator);
                let placeholder = format!("desc: {properties}...{tail}\n{comments}");
                block = block.splice(span, &placeholder);
            }
        } else {
            block = block.splice(name_end..name_end, "desc: ...\n");
        }
        for (key, before) in [("created", Some("updated")), ("updated", None)] {
            block = block.fill_stamp(key, now, before)?;
        }
        for (key, unset) in [("category", options.category), ("title", options.title)] {
            if !unset {
                continue;
            }
            while let Some(span) = block.field_span(key) {
                let (indicator, body) = key_line(&block.as_str()[span.clone()], key)?;
                if !grammar::is_valueless(indicator, body, Nulls::Null) {
                    break;
                }
                let (tail, comments) = grammar::field_comments(indicator, body);
                let tail = (!tail.is_empty()).then(|| text::strip(&tail));
                let lines = comments.split('\n').filter(|line| !line.is_empty());
                let kept: String = tail
                    .into_iter()
                    .chain(lines.map(text::lstrip))
                    .map(|line| format!("{line}\n"))
                    .collect();
                block = block.splice(span, &kept);
            }
        }
        if options.order {
            block = block.order().strip_blank_lines();
        }
        Ok(block)
    }

    /// Returns the block with its fields in the order of the schema.
    ///
    /// The fields go `name`, `title`, `desc`, `category`, `tags`, `sources`,
    /// then every other key in the order it had, then the stamps `created`
    /// and `updated`. Each field moves whole, its key line and every line up
    /// to the next key ([`Self::key_at`], or the line grammar where that
    /// reads the keys), byte for byte, so the lines that go on with a block
    /// scalar, a quoted scalar continued at column 0 or a flow collection
    /// across lines move with it. Fields of one key stay together in the
    /// order they had, so a reader of the first reads the same value after
    /// the move. A key outside the line grammar's spelling, such as one with
    /// a space, moves with the field above it. The lines above the first key
    /// stay there, and so do the lines from the one before which fields are
    /// added ([`grammar::end_line`]) on. A block that holds an alias is
    /// returned as it is: an alias follows its anchor, and a move of either
    /// would break the block.
    ///
    /// `self` is a block of more than one line, as a page's block is. A text
    /// of one line is that line twice, as v1 writes it.
    #[must_use = "a writer returns the block it writes and leaves this one as it is"]
    pub fn order(&self) -> Self {
        if self.block().aliased {
            return self.clone();
        }
        let starts = self.line_starts();
        if starts.len() > 1 {
            let end = self.end_line_index();
            let block = self.block();
            if block.kind == BlockKind::Mapping && !block.keys.is_empty() {
                let mut prev_slot: Option<usize> = None;
                let mut ordered = true;
                for key_line in &block.keys {
                    if key_line.line == 0 || key_line.line >= end {
                        continue;
                    }
                    if let Some(key) = key_line
                        .key
                        .as_deref()
                        .filter(|k| patterns::GRAMMAR_KEY.fullmatch(k).is_some())
                    {
                        let current = slot(key);
                        if prev_slot.is_some_and(|prev| current < prev) {
                            ordered = false;
                            break;
                        }
                        prev_slot = Some(current);
                    }
                }
                if ordered {
                    return self.clone();
                }
            }
        }
        let lines: Vec<&str> = self.as_str().split('\n').collect();
        let end = grammar::end_line(&lines);
        let key_at = self.key_at();
        let mut fields: Vec<(&str, Vec<&str>)> = Vec::new();
        let mut preamble = Vec::new();
        for (index, line) in lines.iter().copied().enumerate().take(end).skip(1) {
            let key = match &key_at {
                Some(key_at) => key_at
                    .get(&index)
                    .copied()
                    .filter(|key| patterns::GRAMMAR_KEY.fullmatch(key).is_some()),
                None => grammar::key_of(line),
            };
            if let Some(key) = key {
                fields.push((key, vec![line]));
            } else if let Some((_, field)) = fields.last_mut() {
                field.push(line);
            } else {
                preamble.push(line);
            }
        }
        // The sort is stable, so fields of one key, and the other keys, keep
        // their order.
        fields.sort_by_key(|&(key, _)| slot(key));
        let mut result = vec![lines[0]];
        result.extend(preamble);
        result.extend(fields.into_iter().flat_map(|(_, field)| field));
        result.extend(&lines[end..]);
        self.rewritten(&result.join("\n"))
    }

    /// Returns the block with a `title` field of the text `title` under its
    /// name, where it has no `title` field.
    ///
    /// The value is quoted where a plain scalar would read it otherwise
    /// ([`scalar::quote`]), and the word `null` is quoted too, so a heading that
    /// reads `null` is text and no placeholder. The field goes on the line after
    /// the field of `name`, or where the block has none on the line
    /// [`Self::block_end`] names. A block with a `title` field is returned as it
    /// is, since a written title is never replaced.
    ///
    /// Together with [`Self::seed_title_placeholder`] it ports v1's
    /// `seed_frontmatter_title`, whose title is optional.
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

    /// Returns the block with the placeholder `title: null` under its name,
    /// where it has no `title` field, as [`Self::seed_title`] writes a title.
    #[must_use = "a writer returns the block it writes and leaves this one as it is"]
    pub fn seed_title_placeholder(&self) -> Self {
        if self.field_span("title").is_some() {
            return self.clone();
        }
        self.seeded_title("null")
    }

    /// Returns the block with its `updated` stamp written as `now`, as
    /// [`Self::restamp`] writes a stamp.
    ///
    /// # Errors
    ///
    /// Returns [`RepairError::NoKeyLine`] where [`Self::restamp`] does.
    pub fn restamp_updated(&self, now: &str) -> Result<Self, RepairError> {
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
    /// ([`scalar::quote`]), and is written as it stands, so a backslash a timestamp
    /// format holds is written as one.
    ///
    /// # Errors
    ///
    /// Returns [`RepairError::NoKeyLine`] where the first line of the field
    /// of `key` holds no colon, as v1 raises `IndexError`: a field whose key
    /// line is the last line of a block with no closing fence, which spans
    /// no line, and a field of a closed block whose body a line of byte
    /// order marks opens ([`Self::repair`]), which a planner restamps once
    /// it has repaired it.
    ///
    /// # Panics
    ///
    /// Panics where [`Self::field_span`] does on `key`.
    pub fn restamp(&self, key: &str, now: &str) -> Result<Self, RepairError> {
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
            return Err(RepairError::NoKeyLine(key.to_owned()));
        }
        let (tail, comments) = grammar::field_comments(indicator, body);
        let properties = grammar::properties(indicator);
        let now = scalar::quote(now);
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
        if let Some(span) = self.field_span(key) {
            let (indicator, body) = key_line(&self.as_str()[span.clone()], key)?;
            if !grammar::is_valueless(indicator, body, Nulls::Blank) {
                return Ok(self.clone());
            }
            let (tail, comments) = grammar::field_comments(indicator, body);
            let properties = grammar::properties(indicator);
            let now = scalar::quote(now);
            let stamp = format!("{key}: {properties}{now}{tail}\n{comments}");
            return Ok(self.splice(span, &stamp));
        }
        let at = before
            .and_then(|before| self.field_span(before))
            .map_or_else(|| self.block_end(), |span| span.start);
        let now = scalar::quote(now);
        Ok(self.splice(at..at, &format!("{key}: {now}\n")))
    }

    /// Returns the block with the field `title: value` on the line after the
    /// field of `name`, or on the line [`Self::block_end`] names.
    fn seeded_title(&self, value: &str) -> Self {
        let at = self
            .field_span("name")
            .map_or_else(|| self.block_end(), |span| span.end);
        self.splice(at..at, &format!("title: {value}\n"))
    }

    /// Returns the block of the text `text`, which a writer builds from the
    /// lines of this one: this value where no byte changed.
    fn rewritten(&self, text: &str) -> Self {
        self.splice(0..self.as_str().len(), text)
    }
}

/// Returns the block of a new page: its name, its description, no tags and
/// no sources, and its two stamps.
///
/// Each value is quoted where a plain scalar would read it otherwise
/// ([`scalar::quote`]). A description of several lines is written as a literal
/// block scalar, unless a line of it holds a character no block scalar may
/// carry, which only a double-quoted scalar escapes. A first line of content
/// that opens with white space would set the indentation libyaml detects past
/// the two spaces the lines take (a space) or be refused (a tab), so such a
/// block states its indentation. A caller with no description gives `...`, the
/// placeholder lint holds open until one is written.
pub fn build_frontmatter(name: &str, created: &str, updated: &str, desc: &str) -> Frontmatter {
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
        vec![format!("desc: {}", scalar::quote(desc))]
    };
    let mut lines = vec!["---".to_owned(), format!("name: {}", scalar::quote(name))];
    lines.extend(desc_lines);
    lines.extend([
        "tags: []".to_owned(),
        "sources: []".to_owned(),
        format!("created: {}", scalar::quote(created)),
        format!("updated: {}", scalar::quote(updated)),
        "---".to_owned(),
    ]);
    Frontmatter::new(lines.join("\n"))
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
/// is no mapping, which a planner keeps as it is written.
///
/// # Errors
///
/// Returns [`RepairError::NoKeyLine`] where the check reads the field of a
/// quoted value the tool owns whose first line holds no colon, before a
/// value it reads earlier folds a line in, as v1 raises `IndexError`. It
/// does so in a block no planner repairs, and in one a planner does: one
/// whose body opens with a line of two byte order marks or more, where the
/// strict reader names each key line of `before` at the line above it, as
/// with a quoted `name` below a line of two marks.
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
            if quoted && folds_structure(key, before.field_text(key).unwrap_or_default())? {
                return Ok(true);
            }
        }
    } else {
        // Every key the line grammar reads must stay, but an unset title and
        // category, which the repair removes.
        let read_keys = before.as_str().split('\n').filter_map(grammar::key_of);
        required.extend(read_keys.filter(|key| !REMOVED.contains(key)));
    }
    // A set of the written keys keeps the check linear in a block of many
    // keys the line grammar reads.
    let present: HashSet<&str> = written
        .fields
        .iter()
        .map(|field| field.key.as_str())
        .collect();
    Ok(required.iter().any(|key| !present.contains(key)))
}

/// Returns whether the quoted value a field opens on its key line, left
/// open there, folds a line shaped as a key or as a sequence item into
/// itself before a line closes it.
///
/// `field` is the text of the field of `key`, its key line and the lines
/// below it, such as [`Frontmatter::field_text`] gives.
///
/// # Errors
///
/// Returns [`RepairError::NoKeyLine`] where the key line holds no colon, as
/// v1 raises `IndexError`.
pub fn folds_structure(key: &str, field: &str) -> Result<bool, RepairError> {
    let mut lines = field.split('\n');
    let key_line = lines.next().unwrap_or_default();
    let Some((_, after_colon)) = key_line.split_once(':') else {
        return Err(RepairError::NoKeyLine(key.to_owned()));
    };
    let value = patterns::PROPERTIES_THEN_SPACE_OR_END.sub_with(text::strip(after_colon), |_| "");
    let Some(quote) = value
        .chars()
        .next()
        .filter(|char| matches!(char, '"' | '\''))
    else {
        return Ok(false);
    };
    if grammar::quote_close(&value).is_some() {
        return Ok(false);
    }
    for line in lines {
        let keyed = patterns::KEYED_LINE.match_start(line).is_some();
        let item = patterns::ITEM_LINE.match_start(line).is_some();
        if keyed || item {
            return Ok(true);
        }
        if grammar::quote_close(&format!("{quote}{}", text::strip(line))).is_some() {
            break;
        }
    }
    Ok(false)
}

/// Returns the key line of `field`, the field of `key`, and the lines below
/// it.
///
/// # Errors
///
/// Returns [`RepairError::NoKeyLine`] where the first line of `field` holds
/// no colon.
fn key_line<'f>(field: &'f str, key: &str) -> Result<(&'f str, &'f str), RepairError> {
    let (indicator, body) = field.split_once('\n').unwrap_or((field, ""));
    if !indicator.contains(':') {
        return Err(RepairError::NoKeyLine(key.to_owned()));
    }
    Ok((indicator, body))
}

/// Returns where [`Frontmatter::order`] puts the field of `key`: the place
/// of its key in [`HEAD`], the place after those for any other key, or a
/// place after that for a stamp of [`STAMPS`].
fn slot(key: &str) -> usize {
    if let Some(place) = HEAD.iter().position(|head| *head == key) {
        return place;
    }
    STAMPS
        .iter()
        .position(|stamp| *stamp == key)
        .map_or(HEAD.len(), |place| HEAD.len() + 1 + place)
}
