//! Python's POSIX paths and their spelling in diagnostics.
//!
//! [`PurePath`] implements `pathlib`'s lexical rules for anchors, separators,
//! parents and suffixes. [`realpath`] follows symlinks on disk, preserving
//! missing components and the caller's capitalization.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fmt;
use std::fmt::Write as _;
use std::fs;
use std::iter;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::Path;
use std::path::PathBuf;

use crate::codec;
use crate::repr;

/// The separator of a path's parts.
const SEP: char = '/';

/// Resolves symlinks like non-strict `os.path.realpath`.
///
/// Resolution starts at `cwd` for relative paths. Each link target is
/// resolved relative to its containing folder or from the root if absolute.
/// A following `..` applies to the resolved target. Missing or unreadable
/// names and links that close a loop retain their original spelling.
///
/// # Errors
///
/// Returns [`RealpathError::EmbeddedNull`] for a path containing a NUL.
pub fn realpath(path: &Path, cwd: &Path) -> Result<PathBuf, RealpathError> {
    let filename = path.as_os_str().as_bytes();
    let mut pending: Vec<_> = pending_parts(filename).collect();
    let mut resolved = if filename.starts_with(b"/") {
        b"/".to_vec()
    } else {
        cwd.as_os_str().as_bytes().to_vec()
    };
    let mut seen: HashMap<Vec<u8>, Option<Vec<u8>>> = HashMap::new();
    while let Some(next) = pending.pop() {
        let name = match next {
            Pending::Part(name) => name,
            Pending::Resolved(link) => {
                seen.insert(link, Some(resolved.clone()));
                continue;
            }
        };
        if name.is_empty() || name == b"." {
            continue;
        }
        if name == b".." {
            let cut = resolved.iter().rposition(|&byte| byte == b'/').unwrap_or(0);
            resolved.truncate(cut);
            if resolved.is_empty() {
                resolved.push(b'/');
            }
            continue;
        }
        // Python rejects a NUL even in a missing component.
        if name.contains(&0) {
            return Err(RealpathError::EmbeddedNull);
        }
        let mut joined = resolved.clone();
        if joined != b"/" {
            joined.push(b'/');
        }
        joined.extend_from_slice(&name);
        // Like Python's lstat, this check precedes the cache lookup. A
        // failed read_link also covers files that are not links.
        let Ok(target) = fs::read_link(OsStr::from_bytes(&joined)) else {
            resolved = joined;
            continue;
        };
        if let Some(known) = seen.get(&joined) {
            // A link whose target is not resolved yet closes a loop.
            resolved = known.clone().unwrap_or(joined);
            continue;
        }
        let target = target.as_os_str().as_bytes();
        if target.starts_with(b"/") {
            resolved = b"/".to_vec();
        }
        seen.insert(joined.clone(), None);
        // Only cache a resolved target if another component can use it.
        // The in-progress entry above still detects a loop in the final link.
        if !pending.is_empty() {
            pending.push(Pending::Resolved(joined));
        }
        pending.extend(pending_parts(target));
    }
    Ok(PathBuf::from(OsString::from_vec(resolved)))
}

/// A failed [`realpath`].
#[derive(Debug, thiserror::Error)]
pub enum RealpathError {
    /// Python raises `ValueError` for a NUL in the path.
    #[error("lstat: embedded null character in path")]
    EmbeddedNull,
}

/// A step on the resolution stack.
enum Pending {
    /// A part of the path, or of a link's target.
    Part(Vec<u8>),
    /// Cache the link's target after resolving all the components above it.
    Resolved(Vec<u8>),
}

/// Components go on the stack in reverse so the leftmost resolves first.
fn pending_parts(path: &[u8]) -> impl Iterator<Item = Pending> {
    path.split(|&byte| byte == b'/')
        .rev()
        .map(|part| Pending::Part(part.to_vec()))
}

/// Quotes the entire name with Python's `repr` if it could start a line,
/// control the terminal, reorder text or lose an invalid UTF-8 byte.
pub fn diagnostic<T: AsRef<OsStr> + ?Sized>(name: &T) -> Cow<'_, str> {
    let name = name.as_ref();
    if let Some(text) = name.to_str()
        && !text.chars().any(needs_quoting)
    {
        return Cow::Borrowed(text);
    }
    Cow::Owned(py_repr(Path::new(name)))
}

fn needs_quoting(c: char) -> bool {
    matches!(
        c,
        '\0'..='\x1f'
            | '\x7f'..='\u{9f}'
            | '\u{061c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// Displays a path as Python does on stderr, writing each invalid UTF-8
/// byte as its `os.fsdecode` surrogate escape `\udcXX`.
pub fn py_display(path: &Path) -> String {
    let mut text = String::with_capacity(path.as_os_str().len());
    for point in codec::decode_surrogateescape(path.as_os_str().as_bytes()) {
        match char::from_u32(point) {
            Some(c) => text.push(c),
            None => {
                let _ = write!(text, r"\u{point:04x}");
            }
        }
    }
    text
}

/// Quotes a path like Python's `repr(os.fsdecode(path))`.
pub fn py_repr(path: &Path) -> String {
    repr::py_repr_code_points(codec::decode_surrogateescape(path.as_os_str().as_bytes()))
}

/// A POSIX path normalized by `pathlib`'s lexical rules.
///
/// Exactly two leading slashes form the distinct anchor `//`. Any other
/// positive number becomes `/`. Empty components and `.` disappear, but
/// `..` survives. Equality compares the normalized spelling, including case.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PurePath {
    /// A relative path with no names is written as `.`.
    text: String,
    /// The length of the anchor in bytes: 0, 1 or 2.
    anchor: usize,
}

impl PurePath {
    /// Returns the path `pathlib` reads from `path`.
    pub fn new(path: &str) -> Self {
        let (anchor, rest) = split_root(path);
        let mut path = Self::formatted(anchor, "");
        path.push_names(rest);
        path
    }

    /// Returns the path as `str` and `as_posix` write it.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns the anchor, then each name, as `parts` gives them.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        self.is_absolute()
            .then(|| self.anchor_text())
            .into_iter()
            .chain(self.tail().split_terminator(SEP))
    }

    /// Returns the last name, or an empty string for a path with no names.
    pub fn name(&self) -> &str {
        Self::name_of(self.tail())
    }

    /// Returns the last name without its [`suffix`](Self::suffix).
    pub fn stem(&self) -> &str {
        Self::stem_of(self.tail())
    }

    /// Returns the suffix starting at the last dot, ignoring leading dots.
    ///
    /// The suffix of `page.` is `.` and that of `..md` is empty.
    pub fn suffix(&self) -> &str {
        Self::suffix_of(self.tail())
    }

    /// Borrows the last name of a normalized relative path with at least one name.
    pub fn name_of(path: &str) -> &str {
        path.rsplit_once(SEP).map_or(path, |(_, name)| name)
    }

    /// Returns [`Self::suffix`] directly from a normalized relative path.
    pub fn suffix_of(path: &str) -> &str {
        split_suffix(Self::name_of(path)).1
    }

    /// Borrows the stem of a normalized relative path with at least one name.
    pub fn stem_of(path: &str) -> &str {
        split_suffix(Self::name_of(path)).0
    }

    /// Returns [`Self::parent`] directly from a normalized relative path,
    /// using `.` for the parent of a single name.
    pub fn parent_of(path: &str) -> &str {
        path.rsplit_once(SEP).map_or(".", |(parent, _)| parent)
    }

    /// Returns the path without its last name, or itself if it has no names.
    #[must_use]
    pub fn parent(&self) -> Self {
        let parent = self
            .tail()
            .rsplit_once(SEP)
            .map_or("", |(parent, _)| parent);
        Self::formatted(self.anchor_text(), parent)
    }

    /// Returns ancestors in order from the immediate parent to the anchor.
    pub fn parents(&self) -> impl Iterator<Item = Self> {
        iter::successors(Some(self.clone()), |path| {
            (!path.tail().is_empty()).then(|| path.parent())
        })
        .skip(1)
    }

    /// Returns whether the path has an anchor, as `is_absolute` does.
    pub fn is_absolute(&self) -> bool {
        self.anchor > 0
    }

    /// Joins `other` to this path. An absolute `other` replaces it.
    #[must_use]
    pub fn joinpath(&self, other: &str) -> Self {
        if other.starts_with(SEP) {
            return Self::new(other);
        }
        let mut joined = self.clone();
        joined.push_names(other);
        joined
    }

    fn push_names(&mut self, path: &str) {
        for name in path.split(SEP) {
            if name.is_empty() || name == "." {
                continue;
            }
            if self.text == "." {
                self.text.clear();
            } else if self.text.len() > self.anchor {
                self.text.push(SEP);
            }
            self.text.push_str(name);
        }
    }

    /// Returns the path relative to `other`, or `None` if `other` is neither
    /// this path nor an ancestor.
    pub fn relative_to(&self, other: &Self) -> Option<Self> {
        self.relative_tail(other)
            .map(|tail| Self::formatted("", tail))
    }

    /// Returns whether `other` is this path or one of its [`Self::parents`].
    pub fn is_relative_to(&self, other: &Self) -> bool {
        self.relative_tail(other).is_some()
    }

    /// A prefix must match both the anchor and whole components.
    fn relative_tail(&self, other: &Self) -> Option<&str> {
        if self.anchor != other.anchor {
            return None;
        }
        let base = other.tail();
        let rest = self.tail().strip_prefix(base)?;
        if base.is_empty() || rest.is_empty() {
            Some(rest)
        } else {
            rest.strip_prefix(SEP)
        }
    }

    /// Replaces the last name. Returns `None` if there is no name to replace
    /// or if `name` is empty, is `.` or contains a separator.
    #[must_use]
    pub fn with_name(&self, name: &str) -> Option<Self> {
        let current = self.name();
        if current.is_empty() || name.is_empty() || name.contains(SEP) || name == "." {
            return None;
        }
        let mut path = self.clone();
        path.text.truncate(path.text.len() - current.len());
        path.text.push_str(name);
        Some(path)
    }

    /// Replaces the suffix, removing it if `suffix` is empty. Returns `None`
    /// if a nonempty suffix lacks a leading dot or [`Self::with_name`] fails.
    #[must_use]
    pub fn with_suffix(&self, suffix: &str) -> Option<Self> {
        let stem = self.stem();
        if stem.is_empty() || (!suffix.is_empty() && !suffix.starts_with('.')) {
            return None;
        }
        self.with_name(&format!("{stem}{suffix}"))
    }

    /// Combines an anchor and a normalized tail.
    fn formatted(anchor: &str, tail: &str) -> Self {
        let text = if anchor.is_empty() && tail.is_empty() {
            ".".to_owned()
        } else {
            format!("{anchor}{tail}")
        };
        Self {
            text,
            anchor: anchor.len(),
        }
    }

    /// Returns the anchor.
    fn anchor_text(&self) -> &str {
        &self.text[..self.anchor]
    }

    /// Returns names joined by `/`, treating `.` as an empty tail.
    fn tail(&self) -> &str {
        let tail = &self.text[self.anchor..];
        if tail == "." { "" } else { tail }
    }
}

impl fmt::Display for PurePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

/// Splits off the POSIX anchor, preserving exactly two leading slashes.
fn split_root(path: &str) -> (&str, &str) {
    if !path.starts_with(SEP) {
        ("", path)
    } else if path.starts_with("//") && !path.starts_with("///") {
        path.split_at(2)
    } else {
        path.split_at(1)
    }
}

fn split_suffix(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if !name[..dot].trim_start_matches('.').is_empty() => name.split_at(dot),
        _ => (name, ""),
    }
}
