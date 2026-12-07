//! A path below a wiki's root, as v1's walk spells it.

use std::fmt;

use wiki_pytext::repr;

/// A path below a wiki's root, as v1's `_relpath` spells a walked one: its
/// names joined with `/`, none of them empty, `.` or `..`, and no NUL in it.
/// The root's own path is empty.
///
/// A path of this type is joined onto a root and never leaves it, so the
/// walk takes its scope as one and a read takes its file as one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct RelativePath(String);

impl RelativePath {
    /// Returns the root's own path.
    pub fn root() -> Self {
        Self::default()
    }

    /// Returns `text` as a path below a wiki's root.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidRelativePathError`] where a name of `text` is empty,
    /// `.` or `..`, as in a path that opens or ends with `/`, or where it
    /// holds a NUL. The empty text is the root's path.
    pub fn new(text: impl Into<String>) -> Result<Self, InvalidRelativePathError> {
        let text = text.into();
        let plain = text.is_empty()
            || text
                .split('/')
                .all(|name| !(name.is_empty() || (name == ".") || (name == "..")));
        if plain && !text.contains('\0') {
            Ok(Self(text))
        } else {
            Err(InvalidRelativePathError(text))
        }
    }

    /// Returns the path a walk spells as `text`, which a listing's names
    /// make, so it needs no check outside a debug build: the walk makes one
    /// for each entry it keeps.
    pub(crate) fn walked(text: String) -> Self {
        debug_assert!(
            Self::new(text.as_str()).is_ok(),
            "{text:?} should be a path below a root"
        );
        Self(text)
    }

    /// Returns the path as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns whether the path is the root's own.
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for RelativePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A text that is no path below a wiki's root.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{} is no path below a wiki's root", repr::py_repr(.0))]
pub struct InvalidRelativePathError(String);
