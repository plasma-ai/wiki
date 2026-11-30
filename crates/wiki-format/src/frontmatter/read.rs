//! The readers of a frontmatter block.

use std::collections::BTreeMap;
use std::ops::Range;

use wiki_pytext::re::SearchError;

use crate::frontmatter::Frontmatter;
use crate::frontmatter::block::BlockIssue;
use crate::frontmatter::block::BlockKind;
use crate::frontmatter::grammar;
use crate::patterns;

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
    /// # Errors
    ///
    /// Returns [`SearchError`] where [`Self::field_span`] does.
    pub fn field_text(&self, key: &str) -> Result<Option<&str>, SearchError> {
        let span = self.field_span(key)?;
        Ok(span.map(|span| &self.as_str()[span]))
    }

    /// Returns the line of the file the first field of `key` opens on,
    /// counted from 1, or `None` where the block has no such field.
    ///
    /// The field is the one [`Self::field_span`] bounds. The block opens the
    /// file, so a line of the block is a line of the file.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where [`Self::field_span`] does.
    pub fn field_line(&self, key: &str) -> Result<Option<usize>, SearchError> {
        let span = self.field_span(key)?;
        Ok(span.map(|span| self.as_str()[..span.start].matches('\n').count() + 1))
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
        let lines: Vec<&str> = self.as_str().split('\n').collect();
        line_start(&lines, grammar::end_line(&lines))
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
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack on the line grammar's pattern, which the whole block is given:
    /// a line of some hundred thousand node properties does that.
    pub fn field_span(&self, key: &str) -> Result<Option<Range<usize>>, SearchError> {
        let block = self.block();
        let text = self.as_str();
        if block.kind == BlockKind::Mapping && !block.keys.is_empty() {
            let lines: Vec<&str> = text.split('\n').collect();
            let keys = &block.keys;
            let Some(position) = keys
                .iter()
                .position(|line| line.key.as_deref() == Some(key))
            else {
                return Ok(None);
            };
            let end = keys
                .get(position + 1)
                .map_or_else(|| grammar::end_line(&lines), |next| next.line);
            let start = line_start(&lines, keys[position].line);
            return Ok(Some(start..line_start(&lines, end)));
        }
        let extent = patterns::field_extent(key);
        let Some(matched) = extent.try_search(text)? else {
            return Ok(None);
        };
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
            return Ok(Some(matched.range()));
        }
        let valued = patterns::valued_extent(key);
        let matched = valued
            .try_search(text)?
            .expect("the valued extent should match where the field extent does");
        Ok(Some(matched.range()))
    }
}

/// Returns the byte offset of the line `line` of a text split at its
/// newlines into `lines`.
fn line_start(lines: &[&str], line: usize) -> usize {
    lines[..line].iter().map(|text| text.len() + 1).sum()
}
