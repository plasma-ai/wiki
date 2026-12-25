//! Parallel scans of page bodies and selected frontmatter fields.

use std::borrow::Cow;
use std::io;
use std::path::Path;

use wiki_format::Frontmatter;
use wiki_format::LineKey;
use wiki_pytext::re::LineSearch;
use wiki_pytext::text;

use crate::context::Context;
use crate::matching::MatchError;
use crate::matching::MatchGroup;
use crate::matching::MatchMode;
use crate::matching::scan::groups::Groups;
use crate::parallel;
use crate::read::ReadBuffer;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::timing::Stage;
use crate::walk;

mod groups;

/// One worker's result, without copying the path of every file.
pub(super) enum ScanResult {
    /// The file is gone or none of its lines matched.
    NoMatch,
    /// At least one line matched under [`MatchMode::Paths`].
    Matched,
    /// Matching 1-based line numbers under [`MatchMode::LineNumbers`].
    LineNumbers(Vec<usize>),
    /// The lines found, by their number and their text, under [`MatchMode::Lines`].
    Lines(Vec<(usize, String)>),
    /// Matching lines grouped with their leading and trailing context.
    Groups(Vec<MatchGroup>),
    /// The page is not UTF-8 and needs a warning.
    UndecodedPage,
}

/// Keeps failures in place so collection can report earlier notices even
/// if another worker reached a later failure first.
pub(super) fn files(
    root: &Path,
    files: &[RelativePath],
    search: &LineSearch,
    fields: Option<&[String]>,
    mode: MatchMode<'_>,
    context: Context<'_>,
) -> Vec<Result<ScanResult, MatchError>> {
    let fields: Option<Vec<&str>> =
        fields.map(|fields| fields.iter().map(String::as_str).collect());
    let scan = |buffer: &mut ReadBuffer, path: &RelativePath| {
        let file = FileSearch {
            path,
            search,
            mode: &mode,
            context,
            is_page: walk::is_page(path.as_str()),
        };
        file.scan(root, buffer, fields.as_deref())
    };
    context.time(
        || Stage::Read,
        || parallel::map_with_scratch(files, context, ReadBuffer::default, scan),
    )
}

/// The pattern and output mode shared by all sections of one file.
struct FileSearch<'a> {
    path: &'a RelativePath,
    search: &'a LineSearch,
    mode: &'a MatchMode<'a>,
    context: Context<'a>,
    is_page: bool,
}

impl FileSearch<'_> {
    fn scan(
        &self,
        root: &Path,
        buffer: &mut ReadBuffer,
        fields: Option<&[&str]>,
    ) -> Result<ScanResult, MatchError> {
        let text = match buffer.read_text(root, self.path) {
            Ok(text) => text,
            // A fresh walk would also skip the link and everything below it.
            Err(ReadError::Os { error, .. })
                if error.kind() == io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(libc::ELOOP) =>
            {
                return Ok(ScanResult::NoMatch);
            }
            // Binary attachments are expected under `--all`.
            Err(ReadError::Decode { .. }) if self.is_page => return Ok(ScanResult::UndecodedPage),
            Err(ReadError::Decode { .. }) => return Ok(ScanResult::NoMatch),
            Err(error) => return Err(MatchError::Read(error)),
        };
        // A leading pair of fences in an attachment is ordinary body text.
        let (frontmatter, body) = if self.is_page {
            wiki_format::split_page(&text)
        } else {
            (None, text.as_ref())
        };
        match (fields, frontmatter) {
            (Some(fields), Some((block, _))) => self.fields(block, fields),
            (Some(_), None) => Ok(ScanResult::NoMatch),
            (None, _) => self.body(frontmatter, body),
        }
    }

    fn body(
        &self,
        frontmatter: Option<(&str, usize)>,
        body: &str,
    ) -> Result<ScanResult, MatchError> {
        // A miss on the entire body rules out every line. Escapes can
        // change a field's value, so this shortcut applies only to bodies.
        let matched = self.search.text_match(body);
        self.context.check_interrupt()?;
        match matched {
            Some(false) => return Ok(ScanResult::NoMatch),
            Some(true) if matches!(self.mode, MatchMode::Paths) => return Ok(ScanResult::Matched),
            Some(true) | None => {}
        }

        let first_line = frontmatter.map_or(1, |(_, count)| count + 1);
        if let MatchMode::Context(options, policy) = self.mode {
            let frontmatter = frontmatter
                .filter(|_| options.needs_metadata())
                .map(|(block, _)| Frontmatter::new(block));
            let mut groups = Groups::new(self, frontmatter.as_ref(), options, policy);
            groups.body(body, first_line)?;
            return Ok(ScanResult::Groups(groups.matches));
        }

        // A path hit must not hide a backtracking failure on a later line.
        let stop_at_hit =
            matches!(self.mode, MatchMode::Paths) && self.search.is_infallible_for_text(body);
        self.lines(body_lines(body, first_line), stop_at_hit)
    }

    fn fields(&self, block: &str, fields: &[&str]) -> Result<ScanResult, MatchError> {
        let frontmatter = Frontmatter::new(block);
        let lines: Vec<_> = text::split_lines(block).collect();
        // When YAML identifies key lines, a key-shaped continuation is
        // still part of its field. Otherwise use the line grammar.
        let keys = frontmatter.line_keys();
        let key = |number: usize| match keys.get(&number) {
            Some(key) => LineKey::Composed(key),
            None if keys.is_empty() => LineKey::Grammar,
            None => LineKey::Unkeyed,
        };
        let source = |number| SourceLine {
            number,
            text: lines[number - 1],
            field: Some(key(number)),
        };
        let selected = frontmatter.field_line_ranges(&lines, fields);
        let MatchMode::Context(options, policy) = self.mode else {
            return self.lines(selected.into_iter().map(source), false);
        };

        // Context stops at a new key, even when both fields were selected.
        let continuation = |number| match key(number) {
            LineKey::Composed(_) => false,
            LineKey::Unkeyed => true,
            LineKey::Grammar => {
                let line = text::lstrip_chars(lines[number - 1], "\u{feff}");
                wiki_format::key_of(line).is_none()
            }
        };
        let mut groups = Groups::new(self, Some(&frontmatter), options, policy);
        let selected: Vec<_> = selected.into_iter().collect();
        for field in selected.chunk_by(|&a, &b| b == a + 1 && continuation(b)) {
            groups.section(None, field.iter().copied().map(source))?;
            if groups.remaining == 0 {
                break;
            }
        }
        Ok(ScanResult::Groups(groups.matches))
    }

    /// Retains only the detail requested for a search without context.
    fn lines<'l>(
        &self,
        lines: impl Iterator<Item = SourceLine<'l>>,
        stop_at_hit: bool,
    ) -> Result<ScanResult, MatchError> {
        let mut matched = false;
        let mut numbers = Vec::new();
        let mut hits = Vec::new();
        for line in lines {
            let value = line.value();
            self.context.check_interrupt()?;
            if !self.is_match(&value)? {
                continue;
            }
            matched = true;
            match self.mode {
                MatchMode::Paths if stop_at_hit => break,
                MatchMode::Paths => {}
                MatchMode::LineNumbers => numbers.push(line.number),
                MatchMode::Lines => hits.push((line.number, line.text.to_owned())),
                MatchMode::Context(..) => unreachable!("context scans a section at a time"),
            }
        }
        if !matched {
            return Ok(ScanResult::NoMatch);
        }
        Ok(match self.mode {
            MatchMode::Paths => ScanResult::Matched,
            MatchMode::LineNumbers => ScanResult::LineNumbers(numbers),
            MatchMode::Lines => ScanResult::Lines(hits),
            MatchMode::Context(..) => unreachable!("context returns groups directly"),
        })
    }

    /// Also checks for interruption between backtracking rounds on a long line.
    fn is_match(&self, value: &str) -> Result<bool, MatchError> {
        self.search
            .try_is_match_checking(value, || self.context.check_interrupt())?
            .map_err(|error| MatchError::Search {
                pattern: self.search.pattern().as_str().to_owned(),
                path: self.path.clone(),
                error,
            })
    }
}

/// A physical line and, for a field search, the key used to decode its value.
struct SourceLine<'a> {
    number: usize,
    text: &'a str,
    field: Option<LineKey<'a>>,
}

impl SourceLine<'_> {
    fn value(&self) -> Cow<'_, str> {
        match self.field {
            Some(key) => wiki_format::field_value(self.text, key),
            None => Cow::Borrowed(self.text),
        }
    }
}

fn body_lines(body: &str, first_line: usize) -> impl Iterator<Item = SourceLine<'_>> {
    text::split_lines(body)
        .enumerate()
        .map(move |(index, text)| SourceLine {
            number: first_line + index,
            text,
            field: None,
        })
}
