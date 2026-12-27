//! Formatting shared by the tree and its size summary.

use std::collections::HashMap;
use std::fmt::Write as _;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::counts;
use crate::counts::Counts;
use crate::map::DescLimit;
use crate::map::Map;
use crate::map::MapOptions;
use crate::map::MapStat;
use crate::map::row::Row;
use crate::map::row::Target;
use crate::settings::MapPolicy;
use crate::walk;

/// Receives each visible row in tree order.
pub(super) trait Rows: Default {
    type Output;

    fn row(&mut self, write: impl FnOnce(&mut String));
    fn finish(self, markerless: bool) -> Self::Output;
}

#[derive(Default)]
pub(super) struct Text {
    text: String,
}

impl Rows for Text {
    type Output = Map;

    fn row(&mut self, write: impl FnOnce(&mut String)) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        write(&mut self.text);
    }

    fn finish(self, markerless: bool) -> Map {
        Map {
            text: self.text,
            markerless,
        }
    }
}

/// Counts the displayed text a row at a time, including separators between rows.
#[derive(Default)]
pub(super) struct Summary {
    buffer: String,
    lines: usize,
    chars: usize,
    words: usize,
    last: Option<char>,
}

impl Rows for Summary {
    type Output = MapStat;

    fn row(&mut self, write: impl FnOnce(&mut String)) {
        self.buffer.clear();
        if self.last.is_some() {
            self.buffer.push('\n');
        }
        write(&mut self.buffer);
        self.words += text::split(&self.buffer).count();
        for c in self.buffer.chars() {
            // A CR at the end of the truncation mark can pair with the row separator.
            let crlf = c == '\n' && self.last == Some('\r');
            if !crlf && unicode::LINE_BREAK.contains(c) {
                self.lines += 1;
            }
            self.chars += 1;
            self.last = Some(c);
        }
    }

    fn finish(mut self, markerless: bool) -> MapStat {
        if self.last.is_some_and(|c| !unicode::LINE_BREAK.contains(c)) {
            self.lines += 1;
        }
        MapStat {
            lines: self.lines,
            chars: self.chars,
            words: self.words,
            markerless,
        }
    }
}

pub(super) struct View<'a> {
    pub(super) options: &'a MapOptions,
    pub(super) policy: &'a MapPolicy,
    desc_limit: Option<usize>,
    counts: &'a Counts,
    folder_words: HashMap<&'a str, u64>,
}

impl<'a> View<'a> {
    pub(super) fn new(options: &'a MapOptions, policy: &'a MapPolicy, counts: &'a Counts) -> Self {
        // A limit larger than any addressable text cannot truncate a row.
        let desc_limit = match options.desc_limit {
            Some(DescLimit::Uncut) => None,
            Some(DescLimit::At(count)) => usize::try_from(count).ok(),
            None => policy
                .desc_limit
                .as_ref()
                .and_then(|count| count.as_str().parse().ok()),
        };
        Self {
            options,
            policy,
            desc_limit,
            counts,
            folder_words: counts::folder_words(counts),
        }
    }

    pub(super) fn write_row(&self, out: &mut String, indent: &str, row: &Row) {
        out.push_str(indent);
        out.push_str(&row.label);
        let count = |key: &str| self.counts.get(key).copied().unwrap_or_default();
        match &row.target {
            Target::Folder(None) | Target::File { broken: true, .. } => out.push_str(" (broken)"),
            Target::Folder(Some(child)) if !child.has_index => out.push_str(" (unindexed)"),
            Target::Folder(Some(child)) if self.options.words => {
                let index = count(&walk::index_path(&child.path));
                let tree = self
                    .folder_words
                    .get(child.path.as_ref())
                    .copied()
                    .unwrap_or_default();
                let _ = write!(out, " ({}/{})", word_count(index), word_count(tree));
            }
            Target::File { page, .. } if self.options.words => {
                let words = page.as_deref().map_or(0, count);
                let _ = write!(out, " ({})", word_count(words));
            }
            _ => {}
        }
        if self.options.desc {
            self.write_description(out, &row.desc);
        }
    }

    /// Folds whitespace before counting characters. A truncation mark must
    /// leave room for at least one character of the description.
    fn write_description(&self, out: &mut String, desc: &str) {
        if self.desc_limit == Some(0) {
            return;
        }
        let mut words = text::split(desc).peekable();
        let Some(first) = words.next() else {
            return;
        };
        if first == wiki_format::PLACEHOLDER && words.peek().is_none() {
            return;
        }
        out.push_str(": ");
        let start = out.len();
        out.push_str(first);
        for word in words {
            out.push(' ');
            out.push_str(word);
        }
        let Some(limit) = self.desc_limit else {
            return;
        };
        if text::len(&out[start..]) <= limit {
            return;
        }
        let mark = self.policy.ellipsis.as_str();
        let mark_len = text::len(mark);
        let (keep, mark) = if limit > mark_len {
            (limit - mark_len, mark)
        } else {
            (limit, "")
        };
        out.truncate(start + text::offset(&out[start..], keep));
        out.push_str(mark);
    }
}

/// Abbreviates word counts to the nearest tenth, rounding halfway up.
/// Round from the original count at each scale so that 999,950 becomes
/// `1.0m` without rounding a second time from thousands.
fn word_count(words: u64) -> String {
    const STEP: u128 = 1_000;
    const TENTHS: u128 = 10;

    let raw = u128::from(words) * TENTHS;
    let mut rounded = raw;
    let mut scale = 1;
    let mut suffix = "";
    for unit in ["k", "m", "b", "t"] {
        if rounded < STEP * TENTHS {
            break;
        }
        suffix = unit;
        scale *= STEP;
        rounded = (raw + scale / 2) / scale;
    }
    if suffix.is_empty() {
        words.to_string()
    } else {
        format!("{}.{}{suffix}", rounded / TENTHS, rounded % TENTHS)
    }
}
