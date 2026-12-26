//! POSIX paths and their spelling in diagnostics.
//!
//! [`PurePath`] handles anchors, separators, parents and suffixes without
//! consulting the filesystem. [`realpath`] follows symlinks on disk.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fmt;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::Path;
use std::path::PathBuf;

use crate::codec;
use crate::repr;

/// The separator of a path's parts.
const SEP: char = '/';

/// Resolves symlinks without requiring every component to exist.
///
/// Resolution starts at `cwd` for relative paths. Each link target is
/// resolved relative to its containing folder or from the root if absolute.
/// A following `..` applies to the resolved target. Missing or unreadable
/// names and links that close a loop retain their original spelling.
///
/// # Errors
///
/// Returns [`RealpathError`] for a path containing a NUL.
pub fn realpath(path: &Path, cwd: &Path) -> Result<PathBuf, RealpathError> {
    let filename = path.as_os_str().as_bytes();
    if filename.contains(&0) {
        return Err(RealpathError);
    }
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
        let mut joined = resolved.clone();
        if joined != b"/" {
            joined.push(b'/');
        }
        joined.extend_from_slice(&name);
        // A repeated link can have become a regular file. Only reuse a
        // cached expansion while this name still refers to a link.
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

/// A NUL byte cannot occur in a Unix filename.
#[derive(Debug, thiserror::Error)]
#[error("path contains a NUL byte")]
pub struct RealpathError;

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
    repr::py_repr_bytes(path.as_os_str().as_bytes())
}

/// A normalized POSIX path.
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
    /// Keeps the POSIX anchor and parent components, skipping empty names and `.`.
    pub fn new(path: &str) -> Self {
        let (anchor, rest) = path.split_at(anchor_len(path.as_bytes()));
        let mut text = String::with_capacity(path.len());
        text.push_str(anchor);
        for name in rest.split(SEP) {
            if name.is_empty() || name == "." {
                continue;
            }
            if text.len() > anchor.len() {
                text.push(SEP);
            }
            text.push_str(name);
        }
        if text.is_empty() {
            text.push('.');
        }
        Self {
            text,
            anchor: anchor.len(),
        }
    }

    /// Returns the normalized path, using `.` for the current directory.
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

    /// Returns whether the path has an anchor.
    pub fn is_absolute(&self) -> bool {
        self.anchor > 0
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

/// Splits a POSIX path into its anchor and names without decoding it.
/// As in [`PurePath`], skip empty components and `.` but keep `..`.
pub fn parts(path: &[u8]) -> (&[u8], impl Iterator<Item = &[u8]>) {
    let (anchor, rest) = path.split_at(anchor_len(path));
    let names = rest
        .split(|&byte| byte == b'/')
        .filter(|name| !name.is_empty() && *name != b".");
    (anchor, names)
}

/// POSIX allows a distinct meaning for exactly two leading slashes.
fn anchor_len(path: &[u8]) -> usize {
    if path.starts_with(b"//") && !path.starts_with(b"///") {
        2
    } else if path.starts_with(b"/") {
        1
    } else {
        0
    }
}

fn split_suffix(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if !name[..dot].trim_start_matches('.').is_empty() => name.split_at(dot),
        _ => (name, ""),
    }
}
