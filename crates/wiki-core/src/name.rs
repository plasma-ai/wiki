//! Read keys, folder scopes and index link targets.
//!
//! Test existence on the literal path and containment on its resolved target.
//! A link through `missing/..` can resolve inside the wiki even though the
//! operating system cannot open it. Resolution preserves the typed case.
//! A scope also needs the spelling the walk will see on disk.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::str;

use wiki_format::Frontmatter;
use wiki_format::ReadFieldError;
use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::path::RealpathError;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::marker::DELIMITER;
use crate::notice::Notice;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::SETTINGS;
use crate::walk;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::PAGE_SUFFIX;
use crate::walk::Tree;
use crate::walk::WalkError;

/// A failure to resolve a read key or folder scope.
#[derive(Debug, thiserror::Error)]
pub enum ResolveNameError {
    /// No file matches the read key.
    #[error(
        "Wiki entry not found: {}{}",
        repr::py_repr(.name),
        .suggestion.as_ref().map_or_else(String::new, |key| {
            format!(" (did you mean {}?)", path::diagnostic(key))
        })
    )]
    EntryNotFound {
        /// The name as given.
        name: String,
        /// A suggested read key if exactly one page has the requested stem.
        suggestion: Option<String>,
    },
    /// The scope does not name a folder.
    #[error(
        "Wiki folder not found: {}{}",
        repr::py_repr(.name),
        .hint.as_ref().map_or_else(String::new, |hint| format!(" ({hint})"))
    )]
    FolderNotFound {
        /// The scope as given.
        name: String,
        /// A suggested correction, if any.
        hint: Option<String>,
    },
    /// A name resolves outside the root.
    #[error("Path is outside wiki root: {}", repr::py_repr(.name))]
    OutsideRoot {
        /// The name as given.
        name: String,
    },
    /// An exclude pattern matches the scope or one of its ancestors.
    #[error(
        "Path is inside an excluded directory: {} (excluded by exclude.patterns {} in {SETTINGS})",
        repr::py_repr(.name),
        repr::py_repr(.pattern)
    )]
    ExcludedByPattern {
        /// The scope as given.
        name: String,
        /// The pattern, as written.
        pattern: String,
    },
    /// The walk excludes the scope or an ancestor by name, link or git rule.
    #[error("Path is inside an excluded directory: {}", repr::py_repr(.name))]
    Excluded {
        /// The scope as given.
        name: String,
    },
    /// A name holds a NUL, which Python's `realpath` refuses.
    #[error(transparent)]
    Realpath(#[from] RealpathError),
    /// A listing, suggestion search, exclusion check or name decoding failed.
    #[error(transparent)]
    Walk(WalkError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(ResolveNameError, WalkError, Walk);

/// A scope crosses a declared wiki boundary.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RefuseNestedWikiError {
    /// A folder above the scope, below the root, declares a wiki of its own.
    #[error(
        "Path is inside the wiki at: {}; nested wikis are not supported.",
        path::diagnostic(.path)
    )]
    InsideWiki {
        /// The folder that declares it.
        path: PathBuf,
    },
    /// A folder reached by the walk declares a wiki of its own.
    #[error(
        "Path encloses the wiki at: {}; run the command from that declared root.",
        path::diagnostic(.path)
    )]
    EnclosesWiki {
        /// The folder that declares it.
        path: PathBuf,
    },
}

/// A failure to read the wiki's name from its index or root folder.
#[derive(Debug, thiserror::Error)]
pub enum ReadRootNameError {
    /// The root's index cannot be read.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The index's `name` cannot be read.
    #[error(transparent)]
    Field(#[from] ReadFieldError),
    /// The index gives no name, and the root folder's own is not UTF-8.
    #[error(
        "{}: the name of the wiki's folder is not valid UTF-8 at byte {at}; rename it in UTF-8",
        path::diagnostic(.path)
    )]
    NotUtf8 {
        /// The root.
        path: PathBuf,
        /// The byte offset of the first decoding error in the folder name.
        at: usize,
    },
}

/// Resolves a read key to a file inside the wiki.
///
/// Tries a folder's index first, then a literal file, then the name with
/// trailing slashes removed and `.md` appended. On a miss, walks the tree
/// for a unique page whose stem matches the last component of `name`.
///
/// # Errors
///
/// Returns [`ResolveNameError::EntryNotFound`] for a blank name and a miss,
/// [`ResolveNameError::OutsideRoot`] for a name that resolves outside the
/// root, and [`ResolveNameError::Realpath`] for a NUL. A failed suggestion
/// search returns [`ResolveNameError::Walk`] or
/// [`ResolveNameError::Interrupted`]. Walk notices stay in the [`Run`].
pub fn resolve_path(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
) -> Run<PathBuf, ResolveNameError> {
    Run::collect(|notices| {
        if text::strip(name).is_empty() {
            return Err(ResolveNameError::EntryNotFound {
                name: name.to_owned(),
                suggestion: None,
            });
        }
        let root = listing.root();
        let literal = joined(root, name);
        let target = resolve_inside(root, &literal, name)?;
        if literal.is_dir() {
            let index = target.join(INDEX);
            if index.is_file() {
                return resolve_inside(root, &index, name);
            }
        }
        if literal.is_file() {
            return Ok(target);
        }
        // Append the suffix to the typed name. A link at the stem may point
        // to a folder elsewhere, with a different page beside it.
        let stem = text::rstrip_chars(name, "/");
        let page = joined(root, &format!("{stem}{PAGE_SUFFIX}"));
        let target = resolve_inside(root, &page, name)?;
        if page.is_file() {
            return Ok(target);
        }
        let suggestion = suggest_leaf_match(listing, name, context, notices)?;
        Err(ResolveNameError::EntryNotFound {
            name: name.to_owned(),
            suggestion,
        })
    })
}

/// Reports a candidate outside the root under the original read key.
fn resolve_inside(root: &Path, path: &Path, name: &str) -> Result<PathBuf, ResolveNameError> {
    let target = path::realpath(path, root)?;
    if !inside_root(root, &target) {
        return Err(ResolveNameError::OutsideRoot {
            name: name.to_owned(),
        });
    }
    Ok(target)
}

/// Suggests a read key only for a unique visible page with this stem.
fn suggest_leaf_match(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Option<String>, ResolveNameError> {
    let requested = PurePath::new(name);
    let leaf = requested.name();
    let tree = listing
        .walk(&RelativePath::root(), context)
        .into_result(notices)?;
    let mut matches = tree
        .folders
        .iter()
        .flat_map(|folder| &folder.files)
        .filter(|page| {
            let path = page.as_str();
            walk::is_page(path) && PurePath::stem_of(path) == leaf
        });
    let (Some(page), None) = (matches.next(), matches.next()) else {
        return Ok(None);
    };
    // A hint must read this page. Keep its on-disk spelling and include
    // the suffix where the bare stem could resolve to another entry.
    let stem = link_target(page).expect("a page should be below the root");
    if fs::symlink_metadata(listing.root().join(&stem)).is_ok() {
        return Ok(Some(page.as_str().to_owned()));
    }
    Ok(Some(stem))
}

/// With no folder argument, commands start at the root without probing the disk.
pub(crate) fn resolve_scope(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<RelativePath, ResolveNameError> {
    if name.is_empty() {
        return Ok(RelativePath::root());
    }
    resolve_folder(listing, name, context).into_result(notices)
}

/// Resolves a scope to a folder the walk can reach, using its on-disk spelling.
///
/// # Errors
///
/// Returns [`ResolveNameError::FolderNotFound`] for a path that names no folder,
/// [`ResolveNameError::OutsideRoot`] for a folder outside the root, and
/// [`ResolveNameError::ExcludedByPattern`] or [`ResolveNameError::Excluded`]
/// for a folder excluded from the walk. A NUL returns
/// [`ResolveNameError::Realpath`]. Listing, exclusion and UTF-8 errors return
/// [`ResolveNameError::Walk`], and cancellation returns
/// [`ResolveNameError::Interrupted`]. Notices stay in the [`Run`].
pub fn resolve_folder(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
) -> Run<RelativePath, ResolveNameError> {
    Run::collect(|notices| {
        let root = listing.root();
        let literal = joined(root, name);
        let target = path::realpath(&literal, root)?;
        if !literal.is_dir() {
            let hint = suggest_scope(listing, name, context, notices)?;
            return Err(ResolveNameError::FolderNotFound {
                name: name.to_owned(),
                hint,
            });
        }
        if !inside_root(root, &target) {
            return Err(ResolveNameError::OutsideRoot {
                name: name.to_owned(),
            });
        }
        let relative = relpath(root, &target);
        let relative = true_case(listing, relative.as_bytes(), context)?;
        // Check the scope before its parents. A matching pattern gets a more
        // specific diagnostic than the walk's general exclusion.
        let mut ancestor = relative.as_slice();
        while !ancestor.is_empty() {
            if let Some(pattern) = listing.excluded_by(ancestor)? {
                return Err(ResolveNameError::ExcludedByPattern {
                    name: name.to_owned(),
                    pattern: pattern.to_owned(),
                });
            }
            if listing.is_excluded_dir(ancestor, context, notices)? {
                return Err(ResolveNameError::Excluded {
                    name: name.to_owned(),
                });
            }
            ancestor = walk::parent(ancestor);
        }
        let text = String::from_utf8(relative).map_err(|error| {
            let at = error.utf8_error().valid_up_to();
            WalkError::NotUtf8 {
                path: PathBuf::from(OsString::from_vec(error.into_bytes())),
                at,
            }
        })?;
        Ok(RelativePath::new(text)
            .expect("a resolved folder inside the root should be a path below it"))
    })
}

/// Suggests a page's parent or a scope without a repeated wiki name.
/// Every suggested folder must itself be a usable scope.
fn suggest_scope(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Option<String>, ResolveNameError> {
    let requested = PurePath::new(name);
    if requested.is_absolute() {
        return Ok(None);
    }
    let root = listing.root();
    let page = if requested.suffix() == PAGE_SUFFIX {
        joined(root, requested.as_str())
    } else {
        joined(root, &format!("{requested}{PAGE_SUFFIX}"))
    };
    let target = path::realpath(&page, root)?;
    if inside_root(root, &target) && page.is_file() {
        if requested.parts().count() == 1 {
            return Ok(Some(
                "a scope is a folder and this is a page in the wiki root".to_owned(),
            ));
        }
        let folder = requested.parent();
        if is_scope(listing, folder.as_str(), context, notices)? {
            return Ok(Some(format!(
                "a scope is a folder and this is a page; did you mean {}?",
                path::diagnostic(folder.as_str())
            )));
        }
        return Ok(None);
    }
    if let Some((first, rest)) = requested.as_str().split_once('/')
        && root.file_name() == Some(OsStr::new(first))
        && is_scope(listing, rest, context, notices)?
    {
        return Ok(Some(format!("did you mean {}?", path::diagnostic(rest))));
    }
    Ok(None)
}

/// Rejects an unusable hint. A failed listing or interruption still fails
/// the operation.
fn is_scope(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<bool, ResolveNameError> {
    // NOTE: Reject a miss here to avoid asking for a hint for the hint.
    if !joined(listing.root(), name).is_dir() {
        return Ok(false);
    }
    match resolve_folder(listing, name, context).into_result(notices) {
        Ok(_) => Ok(true),
        // These are the ValueErrors the Python resolver suppresses.
        Err(
            ResolveNameError::OutsideRoot { .. }
            | ResolveNameError::ExcludedByPattern { .. }
            | ResolveNameError::Excluded { .. }
            | ResolveNameError::Realpath(_)
            | ResolveNameError::Walk(WalkError::Settings(_)),
        ) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Keeps exact matches. For any other component, uses the on-disk
/// spelling only when a single name matches after canonical case folding.
/// This also handles composed and decomposed accents on APFS.
pub(crate) fn true_case(
    listing: &mut Listing<'_>,
    relative: &[u8],
    context: Context<'_>,
) -> Result<Vec<u8>, WalkError> {
    let mut current = Vec::new();
    if relative.is_empty() {
        return Ok(current);
    }
    for part in relative.split(|&byte| byte == b'/') {
        context.check_interrupt()?;
        let chosen = disk_spelling(part, listing.names(&current)?);
        current = walk::joined(&current, chosen);
    }
    Ok(current)
}

fn disk_spelling<'a>(part: &'a [u8], entries: impl Iterator<Item = &'a [u8]> + Clone) -> &'a [u8] {
    if entries.clone().any(|name| name == part) {
        return part;
    }
    let folded = casefolded(part);
    let mut matches = entries.filter(|name| casefolded(name) == folded);
    match (matches.next(), matches.next()) {
        (Some(only), None) => only,
        _ => part,
    }
}

/// Applies Unicode canonical caseless matching to each UTF-8 run.
/// Undecodable bytes become surrogates, which neither fold nor combine.
pub(crate) fn casefolded(name: &[u8]) -> Vec<u32> {
    let mut folded = Vec::with_capacity(name.len());
    for chunk in name.utf8_chunks() {
        let text = text::casefold(&unicode::nfd(chunk.valid()));
        folded.extend(unicode::nfd(&text).chars().map(u32::from));
        folded.extend(codec::decode_surrogateescape(chunk.invalid()));
    }
    folded
}

/// Refuses a scope nested inside another wiki below `root`.
///
/// # Errors
///
/// Returns [`RefuseNestedWikiError::InsideWiki`] for the nearest declared
/// ancestor strictly between `folder` and `root`.
pub fn refuse_enclosing_wiki(
    root: &Path,
    folder: &RelativePath,
) -> Result<(), RefuseNestedWikiError> {
    refuse_enclosing_path(root, folder.as_str())
}

/// Checks the normalized path before `new` validates its names. A component
/// containing a NUL cannot name a wiki, but a parent above it still can.
pub(crate) fn refuse_enclosing_path(
    root: &Path,
    mut folder: &str,
) -> Result<(), RefuseNestedWikiError> {
    while let Some((ancestor, _)) = folder.rsplit_once('/') {
        let path = root.join(ancestor);
        if path.join(SETTINGS).is_file() {
            return Err(RefuseNestedWikiError::InsideWiki { path });
        }
        folder = ancestor;
    }
    Ok(())
}

/// Refuses a walk that would include another wiki below `root`.
///
/// # Errors
///
/// Returns [`RefuseNestedWikiError::EnclosesWiki`], which names the first such
/// folder in the walk's order.
pub fn refuse_enclosed_wiki(root: &Path, tree: &Tree) -> Result<(), RefuseNestedWikiError> {
    for folder in &tree.folders {
        if folder.path.is_root() {
            continue;
        }
        let path = root.join(folder.path.as_str());
        if path.join(SETTINGS).is_file() {
            return Err(RefuseNestedWikiError::EnclosesWiki { path });
        }
    }
    Ok(())
}

/// Returns the wiki's name for the root, or the entry name for a folder or page.
///
/// # Errors
///
/// Returns [`ReadRootNameError`] if the index or folder name is unreadable.
pub fn path_to_name(root: &Path, path: &RelativePath) -> Result<String, ReadRootNameError> {
    if path.is_root() {
        return root_name(root);
    }
    Ok(entry_name(root, path))
}

/// Returns the NFC spelling of a folder or page, stripping a file's last suffix.
pub fn entry_name(root: &Path, path: &RelativePath) -> String {
    let mut spelled = PurePath::new(path.as_str());
    if root.join(path.as_str()).is_file()
        && let Some(stem) = spelled.with_suffix("")
    {
        spelled = stem;
    }
    unicode::nfc(spelled.as_str()).into_owned()
}

/// A missing index allows a fallback to the folder name. A damaged one fails.
fn root_name(root: &Path) -> Result<String, ReadRootNameError> {
    let frontmatter = if root.join(INDEX).exists() {
        let index =
            RelativePath::new(INDEX).expect("an index's name should be a path below a root");
        let text = read::read_text(root, &index)?;
        wiki_format::parse_index(&text, DELIMITER).frontmatter
    } else {
        None
    };
    root_name_from(root, frontmatter.as_ref())
}

/// Uses the index's nonempty `name` before decoding the root folder's name.
pub(crate) fn root_name_from(
    root: &Path,
    frontmatter: Option<&Frontmatter>,
) -> Result<String, ReadRootNameError> {
    if let Some(frontmatter) = frontmatter
        && let Some(name) = frontmatter.name()?
        && !name.is_empty()
    {
        return Ok(name);
    }
    let folder = root.file_name().unwrap_or_default().as_bytes();
    str::from_utf8(folder)
        .map(str::to_owned)
        .map_err(|error| ReadRootNameError::NotUtf8 {
            path: root.to_path_buf(),
            at: error.valid_up_to(),
        })
}

/// Returns the path without its last suffix, or `None` for the root.
pub fn link_target(path: &RelativePath) -> Option<String> {
    PurePath::new(path.as_str())
        .with_suffix("")
        .map(|target| target.as_str().to_owned())
}

/// Returns the Markdown page an index row names, if any.
///
/// A literal file takes precedence, even if it is an attachment. Otherwise
/// tries the target with `.md` appended. This lookup preserves absolute
/// paths and `..` components and does not check containment.
pub fn target_page(root: &Path, target: &str) -> Option<PathBuf> {
    let literal = joined(root, target);
    if literal.is_file() {
        // An index may spell a target with a trailing slash or dot component.
        return (PurePath::new(target).suffix() == PAGE_SUFFIX).then_some(literal);
    }
    let page = joined(root, &format!("{target}{PAGE_SUFFIX}"));
    page.is_file().then_some(page)
}

/// Returns whether a row can omit the suffix without naming another file.
pub fn links_by_stem(root: &Path, page: &RelativePath) -> bool {
    let path = page.as_str();
    if !walk::is_page(path) {
        return false;
    }
    let stem = &path[..path.len() - PAGE_SUFFIX.len()];
    !root.join(stem).is_file()
}

/// Checks the path prefix by component, keeping `//` distinct from `/`.
///
/// This is a lexical check. Resolve links and `..` before checking a target.
pub fn inside_root(root: &Path, path: &Path) -> bool {
    let (root_anchor, mut root_names) = parts(root.as_os_str().as_bytes());
    let (anchor, mut names) = parts(path.as_os_str().as_bytes());
    anchor == root_anchor && root_names.all(|name| names.next() == Some(name))
}

/// Returns the bytes after `root` and its separator, empty for the root.
///
/// The caller supplies a path spelled from `root`. This preserves the exact
/// spelling of the tail, including dot components and non-UTF-8 names.
pub fn relpath<'p>(root: &Path, path: &'p Path) -> &'p OsStr {
    let prefix = root.as_os_str().as_bytes();
    let prefix = prefix.strip_suffix(b"/").unwrap_or(prefix);
    let spelled = path.as_os_str().as_bytes();
    OsStr::from_bytes(spelled.get(prefix.len() + 1..).unwrap_or_default())
}

/// Joins a typed name to a resolved root, following `pathlib` spelling rules.
fn joined(root: &Path, name: &str) -> PathBuf {
    let (anchor, names) = parts(name.as_bytes());
    let mut joined = if anchor.is_empty() {
        root.as_os_str().as_bytes().to_vec()
    } else {
        anchor.to_vec()
    };
    for name in names {
        if !joined.ends_with(b"/") {
            joined.push(b'/');
        }
        joined.extend_from_slice(name);
    }
    PathBuf::from(OsString::from_vec(joined))
}

/// Splits a POSIX path into its anchor and names, skipping empty and dot
/// components. Exactly two leading slashes form a distinct anchor.
pub(crate) fn parts(path: &[u8]) -> (&[u8], impl Iterator<Item = &[u8]>) {
    let anchor = if path.starts_with(b"//") && !path.starts_with(b"///") {
        &path[..2]
    } else if path.starts_with(b"/") {
        &path[..1]
    } else {
        &path[..0]
    };
    let names = path[anchor.len()..]
        .split(|&byte| byte == b'/')
        .filter(|name| !name.is_empty() && *name != b".");
    (anchor, names)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::exclusion::Exclusions;
    use crate::git::Git;
    use crate::walk::PatternSource;

    /// Checks that a scope takes only a unique spelling, including on a
    /// volume where the typed path itself cannot be opened.
    #[test]
    fn scope_spelling_uses_only_unique_matches() -> anyhow::Result<()> {
        static RUNNING: AtomicBool = AtomicBool::new(false);
        let temp = tempfile::tempdir()?;
        let stored = "team/Cafe\u{301}/Straße";
        fs::create_dir_all(temp.path().join(stored))?;
        #[cfg(target_os = "linux")]
        for name in [b"Twin".as_slice(), b"twin", b"A\xff"] {
            fs::create_dir(temp.path().join(OsStr::from_bytes(name)))?;
        }
        let exclusions = Exclusions::new(Vec::new());
        let git = Git::new([]);
        let mut listing = Listing::new(
            temp.path().to_path_buf(),
            PatternSource::Patterns(&exclusions),
            &git,
        );
        let mut lookup = |name: &[u8]| true_case(&mut listing, name, Context::new(&RUNNING));
        assert_eq!(lookup("TEAM/CAFÉ/STRASSE".as_bytes())?, stored.as_bytes());
        assert_eq!(lookup(b"TEAM/Missing/Next")?, b"team/Missing/Next");
        #[cfg(target_os = "linux")]
        {
            assert_eq!(lookup(b"TWIN")?, b"TWIN");
            assert_eq!(lookup(b"a\xff")?, b"A\xff");
            assert_eq!(lookup(b"a\xfe")?, b"a\xfe");
        }
        Ok(())
    }
}
