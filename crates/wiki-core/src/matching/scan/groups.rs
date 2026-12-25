//! Date filtering, per-file limits and context windows for `wiki match`.

use std::cmp::Reverse;
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::Arc;

use wiki_format::Frontmatter;

use crate::evidence::HeadingRecord;
use crate::evidence::HeadingTracker;
use crate::evidence::PageMeta;
use crate::matching::ContextLine;
use crate::matching::MatchError;
use crate::matching::MatchGroup;
use crate::matching::MatchOptions;
use crate::matching::MatchSort;
use crate::matching::scan::FileSearch;
use crate::matching::scan::SourceLine;
use crate::matching::scan::body_lines;
use crate::relative::RelativePath;
use crate::search::page_meta;
use crate::settings::TimestampPolicy;
use crate::temporal::format_date;

/// One file's context groups and remaining allowance of matching lines.
pub(super) struct Groups<'a> {
    file: &'a FileSearch<'a>,
    path: Arc<RelativePath>,
    options: &'a MatchOptions,
    meta: Option<Arc<PageMeta>>,
    pub(super) remaining: usize,
    pub(super) matches: Vec<MatchGroup>,
}

impl<'a> Groups<'a> {
    pub(super) fn new(
        file: &'a FileSearch<'a>,
        frontmatter: Option<&Frontmatter>,
        options: &'a MatchOptions,
        policy: &TimestampPolicy,
    ) -> Self {
        let meta = (file.is_page && options.needs_metadata())
            .then(|| Arc::new(page_meta(file.path.as_str(), frontmatter, policy)));
        Self {
            file,
            path: Arc::new(file.path.clone()),
            options,
            meta,
            remaining: options.max_count.map_or(usize::MAX, NonZeroUsize::get),
            matches: Vec::new(),
        }
    }

    /// Splits a page at headings only when the heading or its date matters.
    pub(super) fn body(&mut self, body: &str, first_line: usize) -> Result<(), MatchError> {
        let mut sections = Vec::new();
        let mut heading = None;
        let mut start = 0;
        if self.file.is_page && (self.options.with_heading || self.meta.is_some()) {
            let mut tracker = HeadingTracker::default();
            for line in body_lines(body, first_line) {
                self.file.context.check_interrupt()?;
                if let Some(record) = tracker.visit(line.number, line.text) {
                    let offset = body
                        .substr_range(line.text)
                        .expect("each heading comes from the body")
                        .start;
                    sections.push((heading, &body[start..offset]));
                    heading = Some(record);
                    start = offset;
                }
            }
        }
        sections.push((heading, &body[start..]));

        // Apply a per-file limit to the newest sections first. The stable sort
        // leaves sections with the same timestamp in source order.
        if self.options.sort == MatchSort::Recent && self.options.max_count.is_some() {
            sections.sort_by_key(|(heading, _)| Reverse(self.timestamp(heading.as_ref())));
        }
        for (heading, section) in sections {
            let first = heading.as_ref().map_or(first_line, |h| h.line_number);
            self.section(heading, body_lines(section, first))?;
            if self.remaining == 0 {
                break;
            }
        }
        Ok(())
    }

    /// Merges adjacent or overlapping windows within one section or field.
    pub(super) fn section<'l>(
        &mut self,
        heading: Option<HeadingRecord>,
        lines: impl Iterator<Item = SourceLine<'l>>,
    ) -> Result<(), MatchError> {
        let options = self.options;
        let event_at = self.timestamp(heading.as_ref());
        if !options.time.matches(event_at) {
            return Ok(());
        }
        // Disjoint groups can share a long heading and page title.
        let heading = heading
            .filter(|_| options.with_heading)
            .map(|h| Arc::new((h.line_number, h.text)));
        let mut before: VecDeque<(usize, &str)> = VecDeque::new();
        let mut after = 0;
        let mut group = None;
        for line in lines {
            self.file.context.check_interrupt()?;
            // Finish trailing context after the last allowed hit, without
            // testing those lines against the pattern.
            if self.remaining == 0 && after == 0 {
                break;
            }
            let matched = self.remaining > 0 && self.file.is_match(&line.value())?;
            if !matched && after == 0 {
                // Once a leading line falls out of the window there is a gap
                // between this group and the next, even with no leading context.
                if before.len() == options.before {
                    self.matches.extend(group.take());
                    before.pop_front();
                }
                if options.before > 0 {
                    before.push_back((line.number, line.text));
                }
                continue;
            }
            let group = group.get_or_insert_with(|| MatchGroup {
                path: Arc::clone(&self.path),
                event_date: event_at.and_then(format_date),
                event_at,
                meta: self.meta.as_ref().filter(|_| options.show_meta).cloned(),
                heading: heading.clone(),
                lines: Vec::new(),
            });
            for (number, text) in before.drain(..) {
                group.lines.push(ContextLine {
                    number,
                    text: text.to_owned(),
                    matched: false,
                });
            }
            group.lines.push(ContextLine {
                number: line.number,
                text: line.text.to_owned(),
                matched,
            });
            if matched {
                self.remaining -= 1;
                after = options.after;
            } else {
                after -= 1;
            }
        }
        self.matches.extend(group);
        Ok(())
    }

    /// Sorting and filtering both give a dated heading precedence over the page.
    fn timestamp(&self, heading: Option<&HeadingRecord>) -> Option<i64> {
        heading
            .and_then(HeadingRecord::timestamp)
            .or_else(|| self.meta.as_deref().and_then(PageMeta::timestamp))
    }
}
