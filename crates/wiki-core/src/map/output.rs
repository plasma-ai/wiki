//! Formatting shared by the tree and its size summary.

use std::collections::HashMap;
use std::fmt::Write as _;

use wiki_pytext::float;
use wiki_pytext::text;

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

/// Defers the last row until its separator is known. This lets `splitlines`
/// recognize a trailing CR and the next separator as a single CRLF.
#[derive(Default)]
pub(super) struct Summary {
    pending: String,
    lines: usize,
    chars: usize,
    words: usize,
    has_row: bool,
}

impl Summary {
    fn count_pending(&mut self) {
        self.lines += text::splitlines(&self.pending).count();
        self.chars += text::len(&self.pending);
        self.words += text::split(&self.pending).count();
        self.pending.clear();
    }
}

impl Rows for Summary {
    type Output = MapStat;

    fn row(&mut self, write: impl FnOnce(&mut String)) {
        if self.has_row {
            self.pending.push('\n');
            self.count_pending();
        }
        write(&mut self.pending);
        self.has_row = true;
    }

    fn finish(mut self, markerless: bool) -> MapStat {
        self.count_pending();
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
                let _ = write!(
                    out,
                    " ({}/{})",
                    float::format_words(index),
                    float::format_words(tree)
                );
            }
            Target::File { page, .. } if self.options.words => {
                let words = page.as_deref().map_or(0, count);
                let _ = write!(out, " ({})", float::format_words(words));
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
