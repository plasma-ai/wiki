//! Fallback field values for blocks the YAML reader rejects.

use std::iter;

use wiki_pytext::text;

use crate::frontmatter::Frontmatter;
use crate::frontmatter::grammar;
use crate::frontmatter::grammar::FlowDepth;
use crate::frontmatter::grammar::Quote;
use crate::frontmatter::scalar;
use crate::patterns;

impl Frontmatter {
    /// Reads `key` using the line grammar, returning `None` if it is absent.
    ///
    /// [`Self::read_field`] uses this path when strict YAML parsing fails.
    /// The reader strips plain values, decodes quoted text and joins flow
    /// collections across lines. A literal `|` keeps line breaks. A folded
    /// `>` or a bare key above indented text joins lines with spaces and
    /// preserves paragraph breaks.
    ///
    /// Block headers accept chomping and indentation indicators (`|-`, `>+`,
    /// `|2`). With no indented body, text after the header supplies the value
    /// (`key: > one line.`). An empty block scalar reads as empty text.
    ///
    /// # Panics
    ///
    /// Panics where the pattern built for `key` is past the gateway's size
    /// limit, as it is for a key of about 514,000 bytes or more.
    pub fn read_field_lines(&self, key: &str) -> Option<String> {
        let block = self.unmarked();
        let frontmatter = block.as_str();
        let key_value = patterns::key_value(key);
        let matched = key_value.search(frontmatter)?;
        let rest = matched
            .get(1)
            .expect("the rest of a key line should be a group of every match");
        // Node properties are not the value.
        let value = patterns::PROPERTIES_THEN_BLANK_OR_END.sub_with(text::strip(rest), |_| "");
        // Neither an unmatched quote nor a missing bracket can claim the
        // next key. Stop at the end of the document even if neither closes.
        let below = || {
            frontmatter
                .get(matched.start()..block.block_end())
                .unwrap_or_default()
                .split_terminator('\n')
                .skip(1)
                .take_while(|line| grammar::key_of(line).is_none())
        };
        if let Some(quote) = value.chars().next().and_then(Quote::of) {
            return Some(quoted_value(&value, quote, below()));
        }
        if value.starts_with(['[', '{']) {
            let mut flow = FlowDepth::default();
            let mut parts = Vec::new();
            for line in iter::once(&*value).chain(below()) {
                parts.push(grammar::line_content(line, &mut flow));
                if flow.depth == 0 {
                    break;
                }
            }
            parts.retain(|part| !part.is_empty());
            return Some(parts.join(" "));
        }
        if value.starts_with(['|', '>']) {
            return block_value(frontmatter, key);
        }
        plain_value(frontmatter, key, &value)
    }
}

/// A quoted value can start on the key line or below a bare key.
fn quoted_value<'a>(value: &'a str, quote: Quote, below: impl Iterator<Item = &'a str>) -> String {
    if let Some(close) = grammar::quote_close(value) {
        return scalar::unquote(&value[..=close]).into_owned();
    }
    let mut parts = vec![value];
    for line in below.map(text::strip) {
        if let Some(end) = grammar::scalar_end(line, quote.as_char()) {
            parts.push(&line[..end]);
            break;
        }
        parts.push(line);
    }
    scalar::unquote(&grammar::fold_lines(&parts.join("\n"))).into_owned()
}

/// A bare key also owns sequence items at column zero. Strip comments
/// before folding, carrying quotes across lines to protect literal hashes.
fn plain_value(frontmatter: &str, key: &str, value: &str) -> Option<String> {
    let plain_body = patterns::plain_body(key, value.is_empty());
    let body = plain_body.search(frontmatter).map_or("", |matched| {
        matched
            .get(2)
            .expect("the body of a field should be a group of every match")
    });
    let mut kept = Vec::new();
    let mut flow = FlowDepth::default();
    for line in iter::once(value).chain(body.split('\n')) {
        if flow.quote.is_none() && text::lstrip(line).starts_with('#') {
            continue;
        }
        kept.push(grammar::line_content(line, &mut flow));
    }
    let text = kept.join("\n");
    let opened = text::lstrip(&text);
    if opened.is_empty() {
        return None;
    }
    if value.is_empty()
        && let Some(quote) = opened.chars().next().and_then(Quote::of)
    {
        let mut lines = opened.split('\n');
        let first = lines
            .next()
            .expect("a quoted value should have an opening line");
        return Some(quoted_value(first, quote, lines));
    }
    Some(grammar::fold_lines(&text))
}

/// A block scalar ends at the first nonblank line that falls short of
/// the explicit indentation or that of its first nonblank line.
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
    let lines = body.split('\n');
    let indent = match patterns::INDENT_DIGIT.search(header) {
        Some(digit) => digit
            .as_str()
            .parse()
            .expect("the indentation indicator should be one digit"),
        None => lines
            .clone()
            .find(|line| !text::strip(line).is_empty())
            .map_or(0, indentation),
    };
    let kept: Vec<_> = lines
        .take_while(|line| text::strip(line).is_empty() || indentation(line) >= indent)
        .collect();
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
