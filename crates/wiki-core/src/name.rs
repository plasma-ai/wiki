//! The names of a wiki's entries, as v1's `Wiki` reads them: how a name a
//! user typed becomes a file or a folder (`_resolve_path`, `_resolve_folder`
//! and the functions they call), the refusals of a scope inside or around
//! another wiki, and the name, the link target and the page of a path
//! (`_path_to_name`, `_link_target`, `_target_page` and `_links_by_stem`).
//!
//! A typed name is joined onto the root and resolved through `realpath`,
//! which keeps the case a name is typed in, never through `canonicalize`.
//! The file system is then asked the questions v1 asks, in v1's order,
//! since its answers follow the volume's rules of case and normalization.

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
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::path::RealpathError;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::context::Context;
use crate::context::Interrupted;
use crate::notice::Notice;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::SETTINGS;
use crate::walk;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::Tree;
use crate::walk::WalkError;

/// The line that ends an index's rows, v1's `index_delimiter`.
const DELIMITER: &str = "***";

/// The failure of [`resolve_path`] and [`resolve_folder`], in v1's words.
#[derive(Debug, thiserror::Error)]
pub enum ResolveNameError {
    /// No file answers to a name `read` is given, as v1's `_entry_not_found`
    /// words it, with the read key of the one page whose stem is the name's
    /// last part, where one page alone has it. v1 raises it as a
    /// `FileNotFoundError`.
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
        /// The read key of the page the name may mean.
        suggestion: Option<String>,
    },
    /// No folder answers to a scope, with the fix the tree can name, where
    /// it can name one. v1 raises it as a `FileNotFoundError`.
    #[error(
        "Wiki folder not found: {}{}",
        repr::py_repr(.name),
        .hint.as_ref().map_or_else(String::new, |hint| format!(" ({hint})"))
    )]
    FolderNotFound {
        /// The scope as given.
        name: String,
        /// The fix.
        hint: Option<String>,
    },
    /// A name resolves outside the root, as v1's `_outside_root` words it.
    /// v1 raises it as a `ValueError`.
    #[error("Path is outside wiki root: {}", repr::py_repr(.name))]
    OutsideRoot {
        /// The name as given.
        name: String,
    },
    /// A scope is, or is below, a folder an exclude pattern takes out. v1
    /// raises it as a `ValueError`.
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
    /// A scope is, or is below, a folder the walk takes out by its name, as
    /// a link or by the fence. v1 raises it as a `ValueError`.
    #[error("Path is inside an excluded directory: {}", repr::py_repr(.name))]
    Excluded {
        /// The scope as given.
        name: String,
    },
    /// A name holds a NUL, which Python's `realpath` refuses.
    #[error(transparent)]
    Realpath(#[from] RealpathError),
    /// A listing, the walk of a miss or the fence fails, or a scope's folder
    /// is a name the walk refuses.
    #[error(transparent)]
    Walk(WalkError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for ResolveNameError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

/// The refusal of a scope that another wiki holds or that holds another
/// wiki, in v1's words. v1 raises each as a `ValueError`.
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
    /// A folder the walk of the scope reaches declares a wiki of its own,
    /// as v1's `_encloses_wiki_error` words it, which a caller tells from
    /// other failures by its opening words.
    #[error(
        "Path encloses the wiki at: {}; run the command from that declared root.",
        path::diagnostic(.path)
    )]
    EnclosesWiki {
        /// The folder that declares it.
        path: PathBuf,
    },
}

/// The failure to read the name of a wiki's root.
#[derive(Debug, thiserror::Error)]
pub enum ReadRootNameError {
    /// The root's index cannot be read.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The index's `name` cannot be read, where v1 raises.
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
        /// Where in its name the first byte that does not decode is.
        at: usize,
    },
}

/// Resolves `name`, the name `read` is given, to the file it names, as v1's
/// `_resolve_path` does: the index of a folder, a file, or else the file the
/// name names with `.md` added.
///
/// That last file is joined from the name as typed, less any `/` it ends
/// with, never from the resolved path, which may lead through a link of the
/// same stem to another folder. On a miss the whole tree is walked for the
/// one page whose stem is the name's last part. The path returned is the
/// resolved file, below the listing's root.
///
/// # Errors
///
/// Returns [`ResolveNameError::EntryNotFound`] for a blank name and a miss,
/// [`ResolveNameError::OutsideRoot`] for a name that resolves outside the
/// root, [`ResolveNameError::Realpath`] for a name that holds a NUL, and the
/// walk's errors on a miss. The notices of that walk stay in the [`Run`].
pub fn resolve_path(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
) -> Run<PathBuf, ResolveNameError> {
    let mut notices = Vec::new();
    let result = resolved_path(listing, name, context, &mut notices);
    Run { result, notices }
}

/// Resolves `name`, the scope a command is given, to the folder it names,
/// as v1's `_resolve_folder` does: a folder below the root, each of its
/// names as the disk spells it where only the case differs, and no folder
/// on its way down a pattern, a dot, a link or the fence takes out.
///
/// A scope that reaches no folder fails with the fix the tree can name:
/// the folder of a page the scope names, or the scope less a first name
/// that is the root's own.
///
/// # Errors
///
/// Returns [`ResolveNameError::FolderNotFound`],
/// [`ResolveNameError::OutsideRoot`], [`ResolveNameError::ExcludedByPattern`]
/// and [`ResolveNameError::Excluded`] where v1 raises them,
/// [`ResolveNameError::Realpath`] for a scope that holds a NUL, and the
/// errors of a listing and of the fence. A folder whose path is not UTF-8,
/// which only a link can lead to, is refused as the walk refuses such a
/// name. The notices of the fence stay in the [`Run`].
pub fn resolve_folder(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
) -> Run<RelativePath, ResolveNameError> {
    let mut notices = Vec::new();
    let result = resolved_folder(listing, name, context, &mut notices);
    Run { result, notices }
}

/// Refuses the scope `folder` where a folder above it, below the wiki's
/// root `root`, declares a wiki of its own, as v1's `_refuse_enclosing_wiki`
/// does: a command run there would name that wiki's paths from the outer
/// root.
///
/// # Errors
///
/// Returns [`RefuseNestedWikiError::InsideWiki`], which names the nearest such
/// folder.
pub fn refuse_enclosing_wiki(
    root: &Path,
    folder: &RelativePath,
) -> Result<(), RefuseNestedWikiError> {
    let mut ancestor = walk::parent(folder.as_str().as_bytes());
    while !ancestor.is_empty() {
        let path = root.join(OsStr::from_bytes(ancestor));
        if is_file(&path.join(SETTINGS)) {
            return Err(RefuseNestedWikiError::InsideWiki { path });
        }
        ancestor = walk::parent(ancestor);
    }
    Ok(())
}

/// Refuses the walk `tree` of the wiki at `root` where a folder it reaches
/// below the root declares a wiki of its own, as `update`, `lint` and `new`
/// do in v1: a run across it would take that wiki in.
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
        if is_file(&path.join(SETTINGS)) {
            return Err(RefuseNestedWikiError::EnclosesWiki { path });
        }
    }
    Ok(())
}

/// Returns the name of the folder or page `path` below the wiki's root
/// `root`, as v1's `_path_to_name` does: the root's own name for the root,
/// and otherwise the path less the suffix of a file, in NFC.
///
/// # Errors
///
/// Returns the errors of `root_name` for the root.
pub fn path_to_name(root: &Path, path: &RelativePath) -> Result<String, ReadRootNameError> {
    if path.is_root() {
        return root_name(root);
    }
    Ok(entry_name(root, path))
}

/// Returns the name of the wiki at `root`, as v1's `_root_name` reads it:
/// the `name` its index gives, or else the name of its folder.
///
/// # Errors
///
/// Returns [`ReadRootNameError::Read`] for an index that cannot be read,
/// [`ReadRootNameError::Field`] where its `name` cannot be read, and
/// [`ReadRootNameError::NotUtf8`] for a folder whose name is not UTF-8 where it
/// is the name.
fn root_name(root: &Path) -> Result<String, ReadRootNameError> {
    if root.join(INDEX).exists() {
        let index =
            RelativePath::new(INDEX).expect("an index's name should be a path below a root");
        let text = read::read_text(root, &index)?;
        let frontmatter = wiki_format::parse_index(&text, DELIMITER).frontmatter;
        return root_name_from(root, frontmatter.as_ref());
    }
    root_name_from(root, None)
}

/// Returns the name of the wiki at `root` given `frontmatter`, the block of
/// its index as read, or `None` where the index is not there or holds no
/// block: the `name` the block gives, or else the name of its folder, as
/// [`root_name`] reads it.
///
/// # Errors
///
/// Returns [`ReadRootNameError::Field`] where the block's `name` cannot be
/// read, and [`ReadRootNameError::NotUtf8`] for a folder whose name is not
/// UTF-8 where it is the name.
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

/// Returns the target a row links the folder or page `path` by, as v1's
/// `_link_target` does: the path less the suffix of its last name. `None`
/// for the root, which no row links, and where v1 raises.
pub fn link_target(path: &RelativePath) -> Option<String> {
    PurePath::new(path.as_str())
        .with_suffix("")
        .map(|target| target.as_str().to_owned())
}

/// Returns the Markdown page the link target `target` names below the wiki's
/// root `root`, as v1's `_target_page` does: the file the target names where
/// it is one, if it is a page, or else the page the target names with `.md`
/// added. `None` where neither is a page.
///
/// The target is joined onto the root by its text and never resolved, so a
/// target that climbs out of the root, or is absolute, is looked for there.
pub fn target_page(root: &Path, target: &str) -> Option<PathBuf> {
    let literal = joined(root, target);
    if is_file(&literal) {
        // An index may spell a target with a trailing slash or dot component.
        if PurePath::new(target).suffix() == ".md" {
            return Some(literal);
        }
        return None;
    }
    let page = joined(root, &format!("{target}.md"));
    is_file(&page).then_some(page)
}

/// Returns whether the page `path` below the wiki's root `root` is linked by
/// its stem, as v1's `_links_by_stem` decides: a Markdown file is, unless the
/// file its stem names is there too, which then takes the stem, and the page
/// is linked by its whole name.
pub fn links_by_stem(root: &Path, page: &RelativePath) -> bool {
    let path = page.as_str();
    if PurePath::suffix_of(path) != ".md" {
        return false;
    }
    let stem = &path[..path.len() - 3];
    !is_file(&root.join(stem))
}

/// Returns whether the absolute path `path` lies under the wiki's root
/// `root`, as v1's `_inside_root` decides: whether the parts of `path` open
/// with those of the root, as `pathlib` parses both.
pub fn inside_root(root: &Path, path: &Path) -> bool {
    let (root_anchor, root_names) = parts(root.as_os_str().as_bytes());
    let (anchor, names) = parts(path.as_os_str().as_bytes());
    (anchor == root_anchor) && names.starts_with(&root_names)
}

/// Returns the path `path` below the wiki's root `root`, as v1's `_relpath`
/// spells it: the text past the root and the separator after it, empty for
/// the root itself. `path` is the root or a path below it, spelled from it.
pub fn relpath<'p>(root: &Path, path: &'p Path) -> &'p OsStr {
    let prefix = root.as_os_str().as_bytes();
    let prefix = prefix.strip_suffix(b"/").unwrap_or(prefix);
    let spelled = path.as_os_str().as_bytes();
    OsStr::from_bytes(spelled.get(prefix.len() + 1..).unwrap_or_default())
}

/// Resolves `name` as [`resolve_path`] does, and pushes the notices of the
/// walk of a miss onto `notices`.
fn resolved_path(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<PathBuf, ResolveNameError> {
    if text::strip(name).is_empty() {
        return Err(ResolveNameError::EntryNotFound {
            name: name.to_owned(),
            suggestion: None,
        });
    }
    let root = listing.root().to_path_buf();
    let (literal, path) = resolved(&root, name)?;
    if !inside_root(&root, &path) {
        return Err(ResolveNameError::OutsideRoot {
            name: name.to_owned(),
        });
    }
    if is_dir(&literal) && is_file(&path.join(INDEX)) {
        let index = path::realpath(&path.join(INDEX), &root)?;
        if !inside_root(&root, &index) {
            return Err(ResolveNameError::OutsideRoot {
                name: name.to_owned(),
            });
        }
        return Ok(index);
    }
    if is_file(&literal) {
        return Ok(path);
    }
    let requested = text::rstrip_chars(name, "/");
    let (page, result) = resolved(&root, &format!("{requested}.md"))?;
    if inside_root(&root, &result) && is_file(&page) {
        return Ok(result);
    }
    let suggestion = suggest_leaf_match(listing, name, context, notices)?;
    Err(ResolveNameError::EntryNotFound {
        name: name.to_owned(),
        suggestion,
    })
}

/// Returns the read key of the one page whose stem is the last part of
/// `name`, as v1's `_suggest_leaf_match` finds it: `None` where no page or
/// several have it. The whole tree is walked, and the walk's notices are
/// pushed onto `notices`.
fn suggest_leaf_match(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Option<String>, ResolveNameError> {
    let requested = PurePath::new(name);
    let leaf = requested.name();
    let Run {
        result,
        notices: walked,
    } = listing.walk(&RelativePath::root(), context);
    notices.extend(walked);
    let tree = result?;
    let mut matches = tree
        .folders
        .iter()
        .flat_map(|folder| &folder.files)
        .filter(|page| {
            let path = page.as_str();
            (PurePath::suffix_of(path) == ".md") && (PurePath::stem_of(path) == leaf)
        });
    match (matches.next(), matches.next()) {
        (Some(page), None) => Ok(Some(entry_name(listing.root(), page))),
        _ => Ok(None),
    }
}

/// Resolves `name` as [`resolve_folder`] does, and pushes the notices of
/// the fence onto `notices`.
fn resolved_folder(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<RelativePath, ResolveNameError> {
    let root = listing.root().to_path_buf();
    let (literal, resolved) = resolved(&root, name)?;
    if !is_dir(&literal) {
        let hint = suggest_scope(listing, name, context, notices)?;
        return Err(ResolveNameError::FolderNotFound {
            name: name.to_owned(),
            hint,
        });
    }
    if !inside_root(&root, &resolved) {
        return Err(ResolveNameError::OutsideRoot {
            name: name.to_owned(),
        });
    }
    let relative = true_case(listing, relpath(&root, &resolved).as_bytes(), context)?;
    // The scope and each folder above it, below the root, are tested as the
    // walk tests a folder: first by the patterns, which the message names,
    // then by a dot, a link, the patterns and the fence.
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
    match String::from_utf8(relative) {
        // The path is spelled from a resolved folder inside the root, so it
        // has no empty name, `.` or `..`.
        Ok(text) => Ok(RelativePath::new(text)
            .expect("a resolved folder inside the root should be a path below it")),
        Err(error) => {
            let at = error.utf8_error().valid_up_to();
            Err(ResolveNameError::Walk(WalkError::NotUtf8 {
                path: PathBuf::from(OsString::from_vec(error.into_bytes())),
                at,
            }))
        }
    }
}

/// Returns the fix the tree can name for `name`, a scope that reaches no
/// folder, as v1's `_suggest_scope` does: the folder of the page the scope
/// names, as typed or with `.md` added, where that folder resolves as a
/// scope, or the scope less its first name, where that name is the root's
/// own and the rest resolves as a scope. `None` for an absolute scope and
/// any other miss.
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
    let root = listing.root().to_path_buf();
    // A page: the name as typed, or with the `.md` a read adds.
    let page = if requested.suffix() == ".md" {
        requested.as_str().to_owned()
    } else {
        format!("{requested}.md")
    };
    let (page, target) = resolved(&root, &page)?;
    let names: Vec<&str> = requested.parts().collect();
    if inside_root(&root, &target) && is_file(&page) {
        if names.len() == 1 {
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
    // The root's own folder name, then a folder below the root.
    let own = root.file_name().unwrap_or_default().as_bytes();
    if let [first, rest @ ..] = names.as_slice()
        && !rest.is_empty()
        && (first.as_bytes() == own)
    {
        let rest = rest.join("/");
        if is_scope(listing, &rest, context, notices)? {
            return Ok(Some(format!("did you mean {}?", path::diagnostic(&rest))));
        }
    }
    Ok(None)
}

/// Returns whether `name` resolves as a scope, as v1's `_is_scope` decides:
/// it reaches a folder, and [`resolved_folder`] refuses it with no error v1
/// raises as a `ValueError`.
fn is_scope(
    listing: &mut Listing<'_>,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<bool, ResolveNameError> {
    let root = listing.root().to_path_buf();
    // NOTE: a miss is answered here, since resolving it would look for a
    // hint of its own, one level deeper for each leading root name.
    if !is_dir(&joined(&root, name)) {
        return Ok(false);
    }
    match resolved_folder(listing, name, context, notices) {
        Ok(_) => Ok(true),
        // Each error v1 raises as a `ValueError`, which it catches here: a
        // check of the exclude block among them.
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

/// Returns `relative`, a folder below the listing's root, with each name in
/// the spelling the disk gives it where only the case and the composition of
/// accents differ, as v1's `_true_case` does.
///
/// A name the folder above it holds as spelled is kept. Otherwise the one
/// name of that folder whose canonical caseless form is the same takes its
/// place; where none is, or several are, it is kept as typed. The forms
/// ignore composition because a file system that folds case (APFS) also takes
/// a composed and a decomposed accent as one name.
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
        let entries = listing.names(&current)?;
        let mut chosen = part;
        if !entries.iter().any(|entry| entry.as_bytes() == part) {
            let folded = casefolded(part);
            let matches: Vec<&OsString> = entries
                .iter()
                .filter(|entry| casefolded(entry.as_bytes()) == folded)
                .collect();
            if let [only] = matches.as_slice() {
                chosen = only.as_bytes();
            }
        }
        current = walk::joined(&current, chosen);
    }
    Ok(current)
}

/// Returns the code points of `name`'s canonical caseless form,
/// `NFD(casefold(NFD(name)))`, as v1 forms it from the name `os.fsdecode`
/// reads: a byte that is not UTF-8 is its surrogate, which neither form
/// changes and no mark combines with.
fn casefolded(name: &[u8]) -> Vec<u32> {
    let mut folded = Vec::with_capacity(name.len());
    let mut run = String::new();
    for point in wiki_pytext::codec::decode_surrogateescape(name) {
        match char::from_u32(point) {
            Some(character) => run.push(character),
            None => {
                extend_caseless(&mut folded, &run);
                run.clear();
                folded.push(point);
            }
        }
    }
    extend_caseless(&mut folded, &run);
    folded
}

/// Adds the code points of `NFD(casefold(NFD(text)))` to `folded`.
fn extend_caseless(folded: &mut Vec<u32>, text: &str) {
    folded.extend(
        unicode::nfd(&text::casefold(&unicode::nfd(text)))
            .chars()
            .map(u32::from),
    );
}

/// Returns the name of `path`, a folder or page below the wiki's root
/// `root`, as [`path_to_name`] gives it for any path but the root's.
pub fn entry_name(root: &Path, path: &RelativePath) -> String {
    let mut spelled = PurePath::new(path.as_str());
    if is_file(&root.join(path.as_str()))
        && let Some(stem) = spelled.with_suffix("")
    {
        spelled = stem;
    }
    unicode::nfc(spelled.as_str()).into_owned()
}

/// Returns both the literal path and its resolved target. Check containment
/// on the target, but test the literal path for a file or folder: `realpath`
/// can collapse a missing directory before `..`, even inside a link.
///
/// # Errors
///
/// Returns [`RealpathError::EmbeddedNull`] for a name that holds a NUL.
fn resolved(root: &Path, name: &str) -> Result<(PathBuf, PathBuf), RealpathError> {
    // NOTE: the path is absolute, so `realpath` never reads the working
    // folder it is given.
    let literal = joined(root, name);
    let target = path::realpath(&literal, root)?;
    Ok((literal, target))
}

/// Returns `name` joined onto `root`, a resolved path, as `pathlib`'s `/`
/// joins and spells a text: the names of `name` after the root's, or after
/// its own anchor where it is absolute.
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

/// Returns the anchor and the names of the absolute or relative path
/// `path`, as `pathlib` parses its parts: two separators that open it are
/// an anchor of their own, one or three or more are `/`, and an empty name
/// or `.` is no name.
pub(crate) fn parts(path: &[u8]) -> (&[u8], Vec<&[u8]>) {
    let anchor = if path.starts_with(b"//") && !path.starts_with(b"///") {
        &path[..2]
    } else if path.starts_with(b"/") {
        &path[..1]
    } else {
        &path[..0]
    };
    let names = path[anchor.len()..]
        .split(|&byte| byte == b'/')
        .filter(|name| !(name.is_empty() || (*name == b".")))
        .collect();
    (anchor, names)
}

/// Returns whether `path` is a folder, a link to one followed, as Python's
/// `Path.is_dir` asks.
fn is_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Returns whether `path` is a regular file, a link to one followed, as
/// Python's `Path.is_file` asks.
fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::exclusion::Exclusions;
    use crate::git::Git;
    use crate::walk::PatternSource;

    /// Returns what [`true_case`] makes of `typed` below a root that holds
    /// the folders `folders`.
    fn true_cased(folders: &[&str], typed: &str) -> anyhow::Result<String> {
        static RUNNING: AtomicBool = AtomicBool::new(false);
        let temp = tempfile::tempdir()?;
        for folder in folders {
            fs::create_dir_all(temp.path().join(folder))?;
        }
        let exclusions = Exclusions::new(Vec::new());
        let git = Git::new([(OsString::from("PATH"), OsString::from("/nonexistent"))]);
        let mut listing = Listing::new(
            temp.path().to_path_buf(),
            PatternSource::Patterns(&exclusions),
            &git,
        );
        let cased = true_case(&mut listing, typed.as_bytes(), Context::new(&RUNNING))?;
        Ok(String::from_utf8(cased)?)
    }

    /// Checks that a name the folder above it holds as spelled is kept, that
    /// one it holds in another case alone takes the folder's spelling, and
    /// that one it holds in no case is kept as typed, as v1's `_true_case`
    /// does, whether or not the file system folds case: the lookup reads the
    /// listing, not the volume.
    #[test]
    fn a_name_takes_the_one_spelling_its_folder_folds_it_to() -> anyhow::Result<()> {
        let folders = ["team/eng", "Caf\u{e9}"];
        assert_eq!(true_cased(&folders, "team/eng")?, "team/eng");
        assert_eq!(true_cased(&folders, "TEAM/Eng")?, "team/eng");
        assert_eq!(true_cased(&folders, "CAF\u{c9}")?, "Caf\u{e9}");
        assert_eq!(true_cased(&folders, "missing/Eng")?, "missing/Eng");
        assert_eq!(true_cased(&folders, "")?, "");
        Ok(())
    }

    /// Checks that a name two names of its folder fold to is kept as typed,
    /// as v1 keeps it, on a file system that holds both.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_name_two_spellings_fold_to_is_kept_as_typed() -> anyhow::Result<()> {
        assert_eq!(true_cased(&["Twin", "twin"], "TWIN")?, "TWIN");
        Ok(())
    }

    /// Checks that a name is folded as `str.casefold` folds the name
    /// `os.fsdecode` reads: a byte that is not UTF-8 is its surrogate, which
    /// no folding changes, and a letter may fold to two.
    #[test]
    fn a_name_folds_as_python_folds_its_decoded_text() {
        let strasse: Vec<u32> = "strasse".chars().map(u32::from).collect();
        assert_eq!(casefolded("Stra\u{df}e".as_bytes()), strasse);
        assert_eq!(casefolded(b"STRASSE"), strasse);
        assert_eq!(casefolded(b"A\xff"), [u32::from('a'), 0xdcff]);
        assert_eq!(
            casefolded("CAF\u{c9}".as_bytes()),
            casefolded("cafe\u{301}".as_bytes())
        );
    }

    /// Checks that a name the disk stores with a decomposed accent is found
    /// from one typed composed in another case, as a file system that folds
    /// case and composition (APFS) finds it.
    #[test]
    fn a_name_takes_its_spelling_whatever_the_composition() -> anyhow::Result<()> {
        assert_eq!(true_cased(&["Cafe\u{301}"], "CAF\u{c9}")?, "Cafe\u{301}");
        Ok(())
    }
}
