//! Exclusion globs and external link folders. Both use slash-separated
//! segments, but only a link folder can climb above the wiki root.

use std::fmt;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::json::Value;
use wiki_pytext::text;

use crate::exclusion::Exclusions;
use crate::settings;
use crate::settings::CheckSettingsError;

static EMPTY_LIST: Value = Value::List(Vec::new());

/// The wiki's indexing exclusions.
#[derive(Debug)]
pub struct ExcludePolicy {
    /// Patterns in file order, including duplicates.
    pub patterns: Vec<String>,
    /// The compiled path matcher.
    pub exclusions: Exclusions,
}

impl ExcludePolicy {
    pub(super) fn parse(block: &[(String, Value)]) -> Result<Self, CheckSettingsError> {
        let value = settings::get(block, "patterns").unwrap_or(&EMPTY_LIST);
        let entries = settings::list(value, "exclude.patterns", "be a list of glob strings")?;
        let mut patterns = Vec::new();
        for entry in entries {
            let pattern = settings::string(entry, "exclude.patterns entry")?;
            check_pattern(pattern).map_err(|reason| CheckSettingsError::ExcludePattern {
                pattern: pattern.to_owned(),
                reason,
            })?;
            patterns.push(pattern.to_owned());
        }
        let exclusions = Exclusions::new(patterns.clone());
        Ok(Self {
            patterns,
            exclusions,
        })
    }
}

fn check_pattern(pattern: &str) -> Result<(), ExcludeReason> {
    // The matcher drops one trailing slash. A leading slash anchors the
    // pattern at the wiki root and does not start an empty segment.
    let stripped = pattern.strip_suffix('/').unwrap_or(pattern);
    if text::strip(stripped).is_empty() {
        return Err(ExcludeReason::Empty);
    }
    if pattern.starts_with('!') {
        return Err(ExcludeReason::Negation);
    }
    if pattern.contains('\\') {
        return Err(ExcludeReason::Backslash);
    }
    if pattern.contains("[^") {
        return Err(ExcludeReason::CaretClass);
    }
    let body = stripped.strip_prefix('/').unwrap_or(stripped);
    let mut segments = body.split('/');
    if segments.clone().any(str::is_empty) {
        return Err(ExcludeReason::EmptySegment);
    }
    if segments.any(|segment| matches!(segment, "." | "..")) {
        return Err(ExcludeReason::DotSegment);
    }
    Ok(())
}

/// Reasons to reject an exclusion glob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExcludeReason {
    /// The pattern is empty or contains only whitespace.
    Empty,
    /// The pattern starts with `!`.
    Negation,
    /// The pattern contains a backslash.
    Backslash,
    /// The pattern uses `[^` to open a character class.
    CaretClass,
    /// A segment is empty.
    EmptySegment,
    /// A segment is `.` or `..`.
    DotSegment,
}

impl fmt::Display for ExcludeReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "empty or whitespace-only pattern",
            Self::Negation => "negation ('!') is not supported",
            Self::Backslash => r"use '/' as the separator (no '\')",
            Self::CaretClass => "'[^' does not negate a class (use '[!...]')",
            Self::EmptySegment => "empty segment ('//')",
            Self::DotSegment => "'.' and '..' segments are not allowed",
        })
    }
}

/// A folder listed in `links.external`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkFolder {
    /// The first spelling of the folder in the file, used in diagnostics.
    pub folder: String,
    /// The folder joined to the wiki root without following symlinks.
    pub joined: PathBuf,
}

pub(super) fn links(
    block: &[(String, Value)],
    root: &Path,
) -> Result<Vec<LinkFolder>, CheckSettingsError> {
    let value = settings::get(block, "external").unwrap_or(&EMPTY_LIST);
    let entries = settings::list(value, "links.external", "be a list of folder paths")?;
    let mut folders: Vec<LinkFolder> = Vec::new();
    for entry in entries {
        let folder = settings::string(entry, "links.external entry")?;
        let joined =
            external_path(folder, root).map_err(|reason| CheckSettingsError::LinkFolder {
                folder: folder.to_owned(),
                reason,
            })?;
        if !folders.iter().any(|seen| seen.joined == joined) {
            folders.push(LinkFolder {
                folder: folder.to_owned(),
                joined,
            });
        }
    }
    Ok(folders)
}

/// Checks the path as written. Only `init` and `lint` check where symlinks lead.
fn external_path(folder: &str, root: &Path) -> Result<PathBuf, LinkReason> {
    let stripped = folder.strip_suffix('/').unwrap_or(folder);
    if text::strip(stripped).is_empty() {
        return Err(LinkReason::Empty);
    }
    if stripped.starts_with(['/', '~']) {
        return Err(LinkReason::Absolute);
    }
    if folder.contains('\\') {
        return Err(LinkReason::Backslash);
    }
    if folder.contains(['#', '|', '[', ']', '\0']) {
        return Err(LinkReason::Unlinkable);
    }
    let mut segments = stripped.split('/').peekable();
    if segments.clone().any(str::is_empty) {
        return Err(LinkReason::EmptySegment);
    }
    if segments.clone().any(|segment| segment == ".") {
        return Err(LinkReason::DotSegment);
    }

    // Popping at the filesystem root leaves it there, even with more `..` to go.
    let mut joined = root.to_path_buf();
    while segments.next_if_eq(&"..").is_some() {
        joined.pop();
    }
    for segment in segments {
        if segment == ".." {
            return Err(LinkReason::LateClimb);
        }
        joined.push(segment);
    }
    if joined.parent().is_none() {
        return Err(LinkReason::Filesystem);
    }
    if joined.starts_with(root) {
        return Err(LinkReason::Inside);
    }
    Ok(joined)
}

/// Reasons to reject an external link folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkReason {
    /// The path is empty or contains only whitespace.
    Empty,
    /// The path starts with `/` or `~`.
    Absolute,
    /// The path contains a backslash.
    Backslash,
    /// The path contains a character forbidden in wikilink targets.
    Unlinkable,
    /// A segment is empty.
    EmptySegment,
    /// A segment is `.`.
    DotSegment,
    /// A `..` segment follows a name.
    LateClimb,
    /// The path names the filesystem root.
    Filesystem,
    /// The path names a folder within the wiki root.
    Inside,
    /// A symlink on the path leads into the wiki root.
    Alias,
}

impl fmt::Display for LinkReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "empty or whitespace-only path",
            Self::Absolute => {
                "absolute and '~' paths are not allowed (use a path relative to the wiki root)"
            }
            Self::Backslash => r"use '/' as the separator (no '\')",
            Self::Unlinkable => {
                "contains '#', '|', '[', ']', or a NUL character, which no wikilink target can carry"
            }
            Self::EmptySegment => "empty segment ('//')",
            Self::DotSegment => "'.' segments are not allowed",
            Self::LateClimb => "'..' segments are allowed only at the start",
            Self::Filesystem => "names the whole filesystem",
            Self::Inside => "inside the wiki root (in-wiki links need no allowlist)",
            Self::Alias => "resolves inside the wiki root through an alias",
        })
    }
}
