//! Python's paths on a POSIX system, as v1 spells and resolves them:
//! `os.path.normpath` and `os.path.relpath` over text, `os.path.realpath`
//! over the file system, and the parsing of `pathlib`'s paths.
//!
//! Rust's own paths read a text otherwise: `std::path::Path` keeps a `.` that
//! opens a path, reads `//` as `/`, keeps the separators it was given when it
//! is written out, and splits a name such as `..md` at another dot. Its
//! `parent` of one name is empty and of `/` is `None`, its `strip_prefix` of
//! a path by itself is empty, and its `join("")` adds a separator, where
//! `pathlib` gives `.`, `/`, `.` and nothing, so the spelling of a page path
//! goes through [`PurePath`]. And `std::fs::canonicalize` fails where a part
//! of the path is missing and gives a name the case it has on the disk,
//! where Python resolves what is there and keeps the rest as it is typed.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fmt;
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

/// Returns `path` with its redundant separators and its `.` and `..` parts
/// taken out, as `os.path.normpath` does.
///
/// A `..` takes out the part before it, or is kept where nothing stands
/// before it in a relative path, and is dropped at the root of an absolute
/// one. The text is read alone, so a `..` after a link names the folder the
/// text names, not the one the link leads to. Two separators that open a
/// path are kept, and three or more are read as one. An empty path, and one
/// that comes to nothing, is `.`.
pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let (anchor, rest) = split_root(path);
    let mut kept: Vec<&str> = Vec::new();
    for part in rest.split(SEP) {
        if part.is_empty() || (part == ".") {
            continue;
        }
        if (part != "..") || (anchor.is_empty() && kept.is_empty()) || (kept.last() == Some(&".."))
        {
            kept.push(part);
        } else {
            kept.pop();
        }
    }
    let normal = format!("{anchor}{}", kept.join("/"));
    if normal.is_empty() {
        ".".to_owned()
    } else {
        normal
    }
}

/// Returns the path that leads from the folder `start` to `path`, as
/// `os.path.relpath` does: a `..` for each part of `start` past the parts
/// the two share, then the parts of `path` past them, or `.` where the two
/// are the same.
///
/// Each path is read as [`normpath`] reads it, so the text alone decides,
/// whatever links it passes through.
///
/// # Panics
///
/// Panics if `path` or `start` is relative: Python reads a relative path
/// from the working folder, and every path v1 gives it is absolute.
pub fn relpath(path: &str, start: &str) -> String {
    assert!(
        path.starts_with(SEP) && start.starts_with(SEP),
        "relpath takes absolute paths, and was given {path:?} from {start:?}"
    );
    let path = normpath(path);
    let start = normpath(start);
    let path: Vec<&str> = names(path.trim_start_matches(SEP)).collect();
    let start: Vec<&str> = names(start.trim_start_matches(SEP)).collect();
    let shared = path
        .iter()
        .zip(&start)
        .take_while(|(theirs, ours)| theirs == ours)
        .count();
    let climbs = iter::repeat_n("..", start.len() - shared);
    let relative: Vec<&str> = climbs.chain(path[shared..].iter().copied()).collect();
    if relative.is_empty() {
        ".".to_owned()
    } else {
        relative.join("/")
    }
}

/// Returns the path `path` names with every link on it resolved, as
/// `os.path.realpath` does when it is not strict.
///
/// The parts are read from the left. A part that is a link is replaced by
/// its target, read from the folder the link is in, or from the root where
/// the target is absolute. A part that is no link is kept as it is typed,
/// in the case it is typed in, whatever case the file system gives the name
/// it finds, and so is a part that cannot be read, a missing one among
/// them, with the parts after it read on from there. A `..` takes out the
/// part before it, once the links before it are resolved. A link met again
/// before its own target is resolved closes a loop, and is kept as it is. A
/// relative path is read from `cwd`, the working folder, which Python reads
/// with `os.getcwd()`: the caller reads it, and only a relative path needs
/// it.
///
/// `pathlib`'s `Path.resolve` gives this path too: in the oracle's
/// interpreter it is `realpath` of the text of the path, which holds no `.`
/// part, no `..` part and no doubled separator, so it is already the text
/// of a `pathlib` path.
///
/// # Errors
///
/// Returns [`RealpathError::EmbeddedNull`] for a path that holds a NUL,
/// which Python refuses with a `ValueError`.
pub fn realpath(path: &Path, cwd: &Path) -> Result<PathBuf, RealpathError> {
    let filename = path.as_os_str().as_bytes();
    let mut rest: Vec<Pending> = filename
        .split(|&byte| byte == b'/')
        .rev()
        .map(|part| Pending::Part(part.to_vec()))
        .collect();
    let mut parts = rest.len();
    let mut resolved = if filename.starts_with(b"/") {
        b"/".to_vec()
    } else {
        cwd.as_os_str().as_bytes().to_vec()
    };
    let mut seen: HashMap<Vec<u8>, Option<Vec<u8>>> = HashMap::new();
    while parts > 0
        && let Some(pending) = rest.pop()
    {
        let name = match pending {
            Pending::Part(name) => name,
            Pending::Resolved(link) => {
                seen.insert(link, Some(resolved.clone()));
                continue;
            }
        };
        parts -= 1;
        if name.is_empty() || (name == b".") {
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
        // NOTE: Python's lstat refuses a NUL, and Rust's `read_link` reads it
        // as a failed call, which this function reads as a missing part.
        if name.contains(&0) {
            return Err(RealpathError::EmbeddedNull);
        }
        let mut joined = resolved.clone();
        if joined != b"/" {
            joined.push(b'/');
        }
        joined.extend_from_slice(&name);
        // NOTE: Python calls `lstat` before it looks a link up among those
        // it has met and `readlink` after; `read_link` fails wherever either
        // fails or the part is no link, so one call does for both.
        let Ok(target) = fs::read_link(OsStr::from_bytes(&joined)) else {
            resolved = joined;
            continue;
        };
        if let Some(known) = seen.get(&joined) {
            // A link whose target is not resolved yet closes a loop.
            resolved = known.clone().unwrap_or(joined);
            continue;
        }
        let target = target.into_os_string().into_vec();
        if target.starts_with(b"/") {
            resolved = b"/".to_vec();
        }
        seen.insert(joined.clone(), None);
        rest.push(Pending::Resolved(joined));
        let before = rest.len();
        rest.extend(
            target
                .split(|&byte| byte == b'/')
                .rev()
                .map(|part| Pending::Part(part.to_vec())),
        );
        parts += rest.len() - before;
    }
    Ok(PathBuf::from(OsString::from_vec(resolved)))
}

/// A failed [`realpath`].
#[derive(Debug, thiserror::Error)]
pub enum RealpathError {
    /// The path holds a NUL, which no call of the operating system takes.
    /// The message is that of the `ValueError` Python raises.
    #[error("lstat: embedded null character in path")]
    EmbeddedNull,
}

/// What [`realpath`] has still to read, last first.
enum Pending {
    /// A part of the path, or of a link's target.
    Part(Vec<u8>),
    /// The link whose target is resolved once the parts above this are read.
    Resolved(Vec<u8>),
}

/// Returns the text Python writes on stderr for the `str` of `path`: a byte
/// that is no UTF-8 is the surrogate `os.fsdecode` reads it as, which
/// stderr's `backslashreplace` writes as `\udcXX`.
pub fn py_display(path: &Path) -> String {
    let mut text = String::with_capacity(path.as_os_str().len());
    for point in codec::decode_surrogateescape(path.as_os_str().as_bytes()) {
        match char::from_u32(point) {
            Some(c) => text.push(c),
            // A surrogate is no char: Python's escape names its code point.
            None => text.push_str(&format!(r"\u{point:04x}")),
        }
    }
    text
}

/// Returns the code points of the `str` that [`py_display`] writes as
/// `text`: each escape `\udcXX` it writes for a surrogate of
/// `surrogateescape` is that surrogate again.
///
/// `text` that held such an escape of its own reads as the surrogate too:
/// the display keeps no trace of which it was.
pub fn py_display_points(text: &str) -> Vec<u32> {
    let mut points = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let escaped = rest
            .strip_prefix(r"\udc")
            .and_then(|after| after.get(..2))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            .filter(|&byte| byte >= 0x80);
        match escaped {
            Some(byte) => {
                points.push(0xDC00 + u32::from(byte));
                rest = &rest[r"\udcXX".len()..];
            }
            None => {
                points.push(u32::from(c));
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    points
}

/// Returns the text Python's `repr` writes for the `str` of `path`, in which
/// a byte that is no UTF-8 is the surrogate `os.fsdecode` reads it as.
pub fn py_repr(path: &Path) -> String {
    repr::py_repr_code_points(codec::decode_surrogateescape(path.as_os_str().as_bytes()))
}

/// A path as `pathlib` parses it on a POSIX system: the pure path that
/// stands behind each of v1's `pathlib.Path` values, and its
/// `pathlib.PurePosixPath`.
///
/// A path is its anchor, `/`, `//` or nothing, and the names after it. The
/// text it is made from is read once: empty parts and `.` parts are dropped,
/// a `..` part is kept, and two separators that open the text are an anchor
/// of their own, where one or three or more are `/`. Two paths are equal
/// where their texts are, case and all.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PurePath {
    /// The path as `str` writes it: the anchor, then the names joined by
    /// `/`, or `.` for a path of no anchor and no name.
    text: String,
    /// The length of the anchor in bytes: 0, 1 or 2.
    anchor: usize,
}

impl PurePath {
    /// Returns the path `pathlib` reads from `path`.
    pub fn new(path: &str) -> Self {
        let (anchor, rest) = split_root(path);
        let names: Vec<&str> = rest
            .split(SEP)
            .filter(|name| !name.is_empty() && (*name != "."))
            .collect();
        Self::formatted(anchor, &names.join("/"))
    }

    /// Returns the path as `str` and `as_posix` write it.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns the anchor, then each name, as `parts` gives them.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        let anchor = self.anchor_text();
        iter::once(anchor)
            .filter(|anchor| !anchor.is_empty())
            .chain(names(self.tail()))
    }

    /// Returns the last name, or nothing for a path of none, as `name` does.
    pub fn name(&self) -> &str {
        let tail = self.tail();
        tail.rsplit_once(SEP).map_or(tail, |(_, name)| name)
    }

    /// Returns the last name less its suffix, as `stem` does: the name
    /// where no dot past the dots that open it splits it, or where the stem
    /// would be dots alone.
    pub fn stem(&self) -> &str {
        let name = self.name();
        match name.rfind('.') {
            Some(dot) if !name[..dot].trim_start_matches('.').is_empty() => &name[..dot],
            _ => name,
        }
    }

    /// Returns the suffix of the last name, as `suffix` does: from its last
    /// dot, unless that dot is among the dots that open it. A name that ends
    /// in a dot has the suffix `.`.
    pub fn suffix(&self) -> &str {
        let name = self.name().trim_start_matches('.');
        name.rfind('.').map_or("", |dot| &name[dot..])
    }

    /// Returns the path less its last name, as `parent` does: the path
    /// itself where it has no name.
    #[must_use]
    pub fn parent(&self) -> Self {
        let tail = self.tail();
        if tail.is_empty() {
            return self.clone();
        }
        let rest = tail.rsplit_once(SEP).map_or("", |(rest, _)| rest);
        Self::formatted(self.anchor_text(), rest)
    }

    /// Returns each path above this one, the nearest first, down to the
    /// anchor alone, as `parents` gives them.
    pub fn parents(&self) -> impl Iterator<Item = Self> {
        let mut current = self.clone();
        iter::from_fn(move || {
            if current.tail().is_empty() {
                return None;
            }
            current = current.parent();
            Some(current.clone())
        })
    }

    /// Returns whether the path has an anchor, as `is_absolute` does.
    pub fn is_absolute(&self) -> bool {
        self.anchor > 0
    }

    /// Returns `other` read from this path, as the `/` operator and
    /// `joinpath` give it: `other` itself where it is absolute.
    #[must_use]
    pub fn joinpath(&self, other: &str) -> Self {
        if other.starts_with(SEP) {
            return Self::new(other);
        }
        let mut joined = self.text.clone();
        if !joined.ends_with(SEP) {
            joined.push(SEP);
        }
        joined.push_str(other);
        Self::new(&joined)
    }

    /// Returns the names of this path past those of `other`, as
    /// `relative_to` does: `other` must be this path, or one of its
    /// [`Self::parents`]. `None` where it is not, where Python raises a
    /// `ValueError`.
    pub fn relative_to(&self, other: &Self) -> Option<Self> {
        if self.anchor_text() != other.anchor_text() {
            return None;
        }
        let mut ours = names(self.tail());
        for theirs in names(other.tail()) {
            if ours.next() != Some(theirs) {
                return None;
            }
        }
        let rest: Vec<&str> = ours.collect();
        Some(Self::formatted("", &rest.join("/")))
    }

    /// Returns whether `other` is this path or one of its [`Self::parents`],
    /// as `is_relative_to` does.
    pub fn is_relative_to(&self, other: &Self) -> bool {
        self.relative_to(other).is_some()
    }

    /// Returns the path with its last name replaced by `name`, as
    /// `with_name` does. `None` where Python raises a `ValueError`: `name` is
    /// empty, `.` or holds a separator, or the path has no name.
    #[must_use]
    pub fn with_name(&self, name: &str) -> Option<Self> {
        if name.is_empty() || name.contains(SEP) || (name == ".") {
            return None;
        }
        let tail = self.tail();
        if tail.is_empty() {
            return None;
        }
        let rest = tail.rsplit_once(SEP).map_or("", |(rest, _)| rest);
        let tail = if rest.is_empty() {
            name.to_owned()
        } else {
            format!("{rest}/{name}")
        };
        Some(Self::formatted(self.anchor_text(), &tail))
    }

    /// Returns the path with the suffix of its last name replaced by
    /// `suffix`, or taken off where `suffix` is empty, as `with_suffix` does.
    /// `None` where Python raises a `ValueError`: the path has no name,
    /// `suffix` opens with no dot, or the name it makes is no name.
    #[must_use]
    pub fn with_suffix(&self, suffix: &str) -> Option<Self> {
        let stem = self.stem();
        if stem.is_empty() || (!suffix.is_empty() && !suffix.starts_with('.')) {
            return None;
        }
        self.with_name(&format!("{stem}{suffix}"))
    }

    /// Returns the path of the anchor `anchor` and the names `tail` holds,
    /// joined by `/`.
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

    /// Returns the names, joined by `/`: empty for a path of none.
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

/// Splits `path` into its anchor and the rest, as `posixpath.splitroot`
/// does: two separators that open it are its anchor, and one, or three or
/// more, are `/`, the rest keeping those past the first.
fn split_root(path: &str) -> (&str, &str) {
    if !path.starts_with(SEP) {
        ("", path)
    } else if path.starts_with("//") && !path.starts_with("///") {
        path.split_at(2)
    } else {
        path.split_at(1)
    }
}

/// Returns the names `tail` joins with `/`: none for an empty text.
fn names(tail: &str) -> impl Iterator<Item = &str> {
    (!tail.is_empty())
        .then(|| tail.split(SEP))
        .into_iter()
        .flatten()
}
