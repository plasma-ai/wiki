//! Whitespace and field order in the original source.

use wiki_pytext::text;

use crate::frontmatter::Frontmatter;
use crate::frontmatter::grammar;
use crate::frontmatter::grammar::BlockScalar;
use crate::frontmatter::grammar::FlowDepth;
use crate::frontmatter::grammar::Quote;
use crate::patterns;

/// The keys [`Frontmatter::order`] puts first, in their order. Any other key
/// follows them, and then the stamps of [`STAMPS`].
const HEAD: [&str; 6] = ["name", "title", "desc", "category", "tags", "sources"];

/// The keys [`Frontmatter::order`] puts last, in their order: the stamps the
/// tool owns.
const STAMPS: [&str; 2] = ["created", "updated"];

impl Frontmatter {
    /// Removes blank lines between fields, preserving every other line verbatim.
    ///
    /// Blank lines within a value can separate paragraphs or contribute to
    /// a quoted scalar or flow collection. At any depth, a block scalar
    /// with `|+` or `>+` keeps trailing blank lines, and spaces beyond the
    /// scalar's indentation count as content.
    #[must_use = "a writer returns the block it writes and leaves this one as it is"]
    pub fn strip_blank_lines(&self) -> Self {
        if self
            .as_str()
            .split('\n')
            .all(|line| !text::strip(line).is_empty())
        {
            return self.clone();
        }
        let mut result = Vec::new();
        let mut pending = Vec::new();
        let mut value = OpenValue::default();
        for line in self.as_str().split('\n') {
            // The line after a run of blanks determines whether they are
            // part of a value or separate two fields.
            match value.read(line) {
                Blanks::Pending => {
                    pending.push(line);
                    continue;
                }
                Blanks::Keep => result.append(&mut pending),
                Blanks::Drop => pending.clear(),
            }
            result.push(line);
        }
        // Blank lines past the closing fence lie outside the block.
        result.append(&mut pending);
        self.rewritten(result.join("\n"))
    }

    /// Returns the block with its fields in the order of the schema.
    ///
    /// Moves whole fields, including multiline scalars and collections.
    /// A field starts at a key recognized by [`Self::key_at`] or the fallback
    /// line grammar. Keys outside the grammar, such as a key containing a
    /// space, stay with the preceding field.
    ///
    /// The order is `name`, `title`, `desc`, `category`, `tags`, `sources`, custom
    /// fields, `created`, `updated`. Custom fields and repeated keys keep their
    /// relative order, so the first value still wins. The preamble and the
    /// document tail from [`grammar::end_line`] stay in place.
    ///
    /// Blocks with aliases stay in source order to keep anchors before uses.
    /// In a one-line input the same line serves as both fences and appears twice.
    #[must_use = "a writer returns the block it writes and leaves this one as it is"]
    pub fn order(&self) -> Self {
        let block = self.block();
        if block.aliased {
            return self.clone();
        }
        let end = self.end_line_index();
        if end == 0 {
            let line = self.as_str();
            return Self::new(format!("{line}\n{line}"));
        }
        let Some(keys) = block.key_lines() else {
            let fields = self
                .as_str()
                .split('\n')
                .enumerate()
                .take(end)
                .skip(1)
                .filter_map(|(index, line)| Some((index, slot(grammar::key_of(line)?))));
            return self.reorder(fields, end);
        };
        let fields = keys
            .iter()
            .filter(|key| (1..end).contains(&key.line))
            .filter_map(|key| Some((key.line, key.key.as_deref()?)))
            .filter(|(_, key)| patterns::GRAMMAR_KEY.fullmatch(key).is_some())
            .map(|(line, key)| (line, slot(key)));
        // Most blocks need neither a sort nor a copy.
        if fields.clone().map(|(_, slot)| slot).is_sorted() {
            return self.clone();
        }
        self.reorder(fields, end)
    }

    /// Each field occupies the original bytes up to the next key or the tail.
    fn reorder(&self, fields: impl Iterator<Item = (usize, usize)>, end: usize) -> Self {
        let mut fields = fields.peekable();
        let Some(&(first, _)) = fields.peek() else {
            return self.clone();
        };
        let text = self.as_str();
        let starts = self.line_starts();
        let mut spans = Vec::new();
        while let Some((line, slot)) = fields.next() {
            let next = fields.peek().map_or(end, |&(next, _)| next);
            spans.push((slot, &text[starts[line]..starts[next]]));
        }
        spans.sort_by_key(|&(slot, _)| slot);
        let mut result = String::with_capacity(text.len());
        result.push_str(&text[..starts[first]]);
        for (_, field) in spans {
            result.push_str(field);
        }
        result.push_str(&text[starts[end]..]);
        self.rewritten(result)
    }

    fn rewritten(&self, text: String) -> Self {
        if text == self.as_str() {
            self.clone()
        } else {
            Self::new(text)
        }
    }
}

/// How to handle the blank lines preceding the current line.
enum Blanks {
    Pending,
    Keep,
    Drop,
}

/// A field can continue below its key in several ways.
#[derive(Default)]
struct OpenValue {
    bare_key: Option<usize>,
    block: Option<BlockScalar>,
    quote: Option<Quote>,
    flow: FlowDepth,
}

impl OpenValue {
    fn read(&mut self, line: &str) -> Blanks {
        if let Some(quote) = self.quote {
            if grammar::scalar_end(line, quote.as_char()).is_some() {
                self.quote = None;
            }
            return Blanks::Keep;
        }
        // A missing bracket cannot extend a flow collection past the next key.
        if self.flow.depth > 0 && grammar::key_of(line).is_none() {
            if text::strip(line).is_empty() {
                return Blanks::Pending;
            }
            self.flow = grammar::flow_depth(line, self.flow);
            return Blanks::Keep;
        }
        self.flow = FlowDepth::default();
        let content = line.strip_suffix('\r').unwrap_or(line);
        let indent = grammar::indentation(content);
        if indent == content.len() {
            let width = self.block.and_then(|block| block.indent);
            return if width.is_some_and(|width| indent > width) {
                Blanks::Keep
            } else {
                Blanks::Pending
            };
        }
        let blanks = if indent > 0 || self.block.is_some_and(|block| block.keep_breaks) {
            Blanks::Keep
        } else {
            Blanks::Drop
        };
        // A sibling key after a sequence item's scalar can be indented
        // past the dash but fall short of the scalar's body.
        if self
            .block
            .as_mut()
            .is_some_and(|block| block.continues(indent))
        {
            return blanks;
        }
        self.block = None;
        self.open(text::strip(line), indent);
        blanks
    }

    fn open(&mut self, line: &str, indent: usize) {
        if line.starts_with('#') {
            return;
        }
        // A bare key can have its scalar header below intervening comments.
        let parent = self.bare_key.take();
        let (offset, value) = grammar::line_parts(line);
        let key_indent = indent + offset;
        let keyed = value.len() < line.len();
        let value = grammar::without_properties(value);
        if indent > 0 && parent.is_none() && value == line {
            return;
        }
        if value.is_empty() || value.starts_with('#') || value == "-" {
            self.bare_key = Some(key_indent);
        } else if let Some(quote) = value.chars().next().and_then(Quote::of) {
            if grammar::quote_close(value).is_none() {
                self.quote = Some(quote);
            }
        } else if value.starts_with(['[', '{']) {
            self.flow = grammar::flow_depth(value, FlowDepth::default());
        } else {
            let parent = if keyed {
                key_indent
            } else {
                parent.unwrap_or(indent)
            };
            self.block = BlockScalar::open(value, parent);
        }
    }
}

/// Custom keys share a slot between [`HEAD`] and [`STAMPS`] so the stable
/// sort preserves their source order.
fn slot(key: &str) -> usize {
    if let Some(place) = HEAD.iter().position(|head| *head == key) {
        return place;
    }
    STAMPS
        .iter()
        .position(|stamp| *stamp == key)
        .map_or(HEAD.len(), |place| HEAD.len() + 1 + place)
}
