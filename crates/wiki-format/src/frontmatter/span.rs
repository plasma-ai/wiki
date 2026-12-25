//! Field boundaries in the original source, including comments and continuations.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ops::Range;

use wiki_pytext::text;

use crate::frontmatter::BYTE_ORDER_MARK;
use crate::frontmatter::Frontmatter;
use crate::frontmatter::block::BlockKind;
use crate::frontmatter::grammar;
use crate::patterns;

impl Frontmatter {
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

    /// Maps one-based file line numbers to keys in the composed block.
    ///
    /// The result is empty if the line grammar must locate the keys.
    pub fn line_keys(&self) -> BTreeMap<usize, &str> {
        self.key_map(1).unwrap_or_default()
    }

    /// Returns the one-based file lines occupied by the selected fields.
    ///
    /// Each field includes its key and continuation lines. `lines` contains
    /// the file split at newlines, including the block's own lines. A caller
    /// can pass masked lines or a prefix of the file.
    pub fn field_line_ranges(&self, lines: &[&str], fields: &[&str]) -> BTreeSet<usize> {
        let mut result = BTreeSet::new();
        let end = self.end_line_index();
        let key_at = self.key_at();
        let mut selected = false;
        for (index, line) in lines.iter().enumerate().take(end).skip(1) {
            let line = text::lstrip_chars(line, BYTE_ORDER_MARK);
            let key = match &key_at {
                Some(keys) => keys.get(&index).copied(),
                None => grammar::key_of(line),
            };
            if let Some(key) = key {
                selected = fields.contains(&key);
            } else if key_at.is_none()
                && !line.starts_with([' ', '\t', '#'])
                && !text::strip(line).is_empty()
                && patterns::ITEM_LINE.match_start(line).is_none()
            {
                // A dedented line can start a key outside the line grammar.
                // Sequence items such as `- https://example.com` still belong
                // to the preceding field.
                selected = false;
            }
            if selected {
                result.insert(index + 1);
            }
        }
        result
    }

    /// Maps zero-based block lines to keys, or returns `None` to use the line grammar.
    ///
    /// Invalid blocks and mappings without editable key lines use the line
    /// grammar. A valid non-mapping has an empty map.
    pub fn key_at(&self) -> Option<BTreeMap<usize, &str>> {
        self.key_map(0)
    }

    /// Block lines start at zero. File lines start at one.
    fn key_map(&self, first_line: usize) -> Option<BTreeMap<usize, &str>> {
        let keys = self.block().key_lines()?;
        Some(
            keys.iter()
                .filter_map(|key| Some((key.line + first_line, key.key.as_deref()?)))
                .collect(),
        )
    }

    /// Returns the byte offset of the line before which fields are added:
    /// the line [`grammar::end_line`] names.
    pub fn block_end(&self) -> usize {
        self.line_starts()[self.end_line_index()]
    }

    /// Returns the byte range of the first field named `key`, if present.
    ///
    /// In an editable mapping a field runs to the next composed key or
    /// [`grammar::end_line`]. A quoted key, multiline flow collection or
    /// quoted value continued at column zero stays intact.
    ///
    /// Otherwise the line grammar uses [`patterns::FIELD_EXTENT`] for a
    /// bare key and [`patterns::VALUED_EXTENT`] for a key with a value.
    /// Only a bare key includes sequence items at column zero.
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
        // A key with only node properties or a comment still counts as bare.
        let value = matched
            .get(1)
            .expect("the value of a key line should be a group of every match");
        let value = grammar::uncommented(value, None);
        if grammar::without_properties(value).is_empty() {
            return Some(matched.range());
        }
        let valued = patterns::valued_extent(key);
        let matched = valued
            .search(text)
            .expect("the valued extent should match where the field extent does");
        Some(matched.range())
    }
}
