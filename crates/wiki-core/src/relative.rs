//! Root-relative paths used by the wiki walk and managed file operations.

use std::fmt;

use wiki_pytext::repr;

/// A sequence of plain names separated by `/`. The empty path names the root.
///
/// Validation is lexical. Callers that follow symlinks must also check the
/// destination.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct RelativePath(String);

impl RelativePath {
    /// Returns the root's own path.
    pub fn root() -> Self {
        Self::default()
    }

    /// Validates a path relative to the wiki root.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidRelativePathError`] for a NUL or an empty, `.` or
    /// `..` component, including a leading, trailing or repeated slash.
    /// The empty string is valid.
    pub fn new(text: impl Into<String>) -> Result<Self, InvalidRelativePathError> {
        let text = text.into();
        if Self::is_valid(&text) {
            Ok(Self(text))
        } else {
            Err(InvalidRelativePathError(text))
        }
    }

    fn is_valid(text: &str) -> bool {
        text.is_empty()
            || (!text.contains('\0')
                && text.split('/').all(|name| !matches!(name, "" | "." | "..")))
    }

    /// A walk builds paths from directory entries, which already satisfy
    /// the name rules. Check that invariant in debug builds.
    pub(crate) fn walked(text: String) -> Self {
        debug_assert!(
            Self::is_valid(&text),
            "{text:?} should be a path below a root"
        );
        Self(text)
    }

    /// Returns the path as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the owned path as text.
    pub(crate) fn into_string(self) -> String {
        self.0
    }

    /// Returns whether the path is the root's own.
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// The root has no parent. A top-level entry has the empty root path.
    pub(crate) fn parent(&self) -> Option<&str> {
        if self.is_root() {
            return None;
        }
        Some(self.0.rsplit_once('/').map_or("", |(parent, _)| parent))
    }
}

impl fmt::Display for RelativePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A path rejected by [`RelativePath::new`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{} is no path below a wiki's root", repr::py_repr(.0))]
pub struct InvalidRelativePathError(String);
