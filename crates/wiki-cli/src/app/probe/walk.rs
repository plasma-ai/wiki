//! The walk of a wiki's tree, the reads of its files and the floor of a
//! run, each under the name the reference side's names state.
//!
//! The walk reads a tree on disk, which the harness gives both sides at the
//! same absolute path. A path in an answer is relative to the wiki's root,
//! as v1's walk spells it, and one that is not UTF-8 is the list of its
//! bytes, which JSON holds where it holds no such text.

use std::any;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::str;

use serde_json::Value;
use serde_json::json;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::floor;
use wiki_core::floor::Floor;
use wiki_core::floor::FloorError;
use wiki_core::read;
use wiki_core::read::ReadError;
use wiki_core::settings::Settings;
use wiki_core::walk::Cause;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::Tree;
use wiki_core::walk::WalkError;
use wiki_pytext::path;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::format::patterns;
use crate::app::probe::format::patterns::Operation;
use crate::app::probe::pytext::path as tree;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::settings;

/// The file `page_text` writes the bytes of a request to, below a wiki's
/// root of its own.
const PAGE: &str = "page.md";

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "walk",
        home: || any::type_name_of_val(&Listing::walk),
        answer: walk,
    },
    ProbeEntry {
        name: "page_text",
        home: || any::type_name_of_val(&read::current_text),
        answer: page_text,
    },
    ProbeEntry {
        name: "floor",
        home: || any::type_name_of_val(&floor::floor),
        answer: walk_and_read,
    },
];

/// The patterns, with the operations v1 calls on each.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[PatternEntry {
    name: "WORD",
    home: "wiki_core::read::WORD",
    text: Some(|| read::WORD.as_str()),
    flags: || read::WORD.flags(),
    operations: &[Operation::Finditer],
    answer: |arguments| patterns::operated(&read::WORD, &[Operation::Finditer], arguments),
}];

/// Answers the walk of the wiki at `root` from its folder `scope`, as v1's
/// `_walk` gives it, and the fence, as v1's `_gitignore_fence` holds it.
///
/// The answer lists each folder the walk reaches, in its order, as its path,
/// whether it holds its index, its folders and its files; then each entry of
/// those folders the walk takes out, as its path, its cause and the pattern
/// that names it, or `None`; then the paths the fence holds, in the order of
/// their bytes; then the kind of each notice, in the order emitted. A name
/// the walk refuses is a refusal (D4), and a folder it cannot list raises
/// Python's `OSError` of the listing.
fn walk(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = arguments.text("root")?;
    let scope = arguments.relative_path("scope")?;
    let cwd = arguments.cwd().ok_or_else(|| {
        InvalidRequestError::Unbuilt(io::Error::other("the working folder cannot be read"))
    })?;
    let root = path::realpath(Path::new(root), cwd)
        .map_err(|error| InvalidRequestError::Unbuilt(io::Error::other(error)))?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
    let context = arguments.context();
    let mut listing = Listing::new(root, PatternSource::Settings(&settings), arguments.git());
    let Run {
        result,
        mut notices,
    } = listing.walk(&scope, context);
    let tree = match result {
        Ok(tree) => tree,
        Err(error) => return Ok(failed(&error)),
    };
    let Run {
        result,
        notices: probed,
    } = listing.fence(context);
    notices.extend(probed);
    let fence = match result {
        Ok(fence) => fence,
        Err(error) => return Ok(failed(&error)),
    };
    let mut fenced: Vec<&Vec<u8>> = fence.iter().collect();
    fenced.sort();
    let kinds: Vec<&str> = notices.iter().map(|notice| notice.kind()).collect();
    Ok(ProbeOutcome::Returned(json!([
        folders(&tree),
        excluded(&tree),
        fenced
            .into_iter()
            .map(|path| spelled(path))
            .collect::<Vec<_>>(),
        kinds,
    ])))
}

/// Answers the floor of a run on the wiki at `root` from its folder `scope`:
/// the walk, and a read and a split of each file a search reads, as v1's
/// `_search_files`, `_read_text` and `parse_page` give them.
///
/// The answer lists how many folders the walk reaches, how many files a
/// search reads, how many of those open with a frontmatter block and how
/// many cannot be read as text, then the kind of each notice, in the order
/// emitted. A walk that fails is answered as [`walk`] answers it.
fn walk_and_read(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = arguments.text("root")?;
    let scope = arguments.relative_path("scope")?;
    let cwd = arguments.cwd().ok_or_else(|| {
        InvalidRequestError::Unbuilt(io::Error::other("the working folder cannot be read"))
    })?;
    let root = path::realpath(Path::new(root), cwd)
        .map_err(|error| InvalidRequestError::Unbuilt(io::Error::other(error)))?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
    let exclusions = match settings.exclude() {
        Ok(policy) => &policy.exclusions,
        Err(error) => return Ok(settings::failed(&error)),
    };
    let Run { result, notices } = floor::floor(
        &root,
        &scope,
        exclusions,
        arguments.git(),
        arguments.context(),
    );
    let Floor {
        folders,
        files,
        blocks,
        unread,
    } = match result {
        Ok(found) => found,
        Err(FloorError::Walk(error)) => return Ok(failed(&error)),
        Err(error) => return Ok(ProbeOutcome::Refused(probe::chain(&error))),
    };
    let kinds: Vec<&str> = notices.iter().map(|notice| notice.kind()).collect();
    Ok(ProbeOutcome::Returned(json!([
        folders, files, blocks, unread, kinds
    ])))
}

/// Answers the text of a page whose file holds the bytes `data`, and whether
/// those bytes hold a carriage return, as v1's `_current_text` and
/// `_has_crlf` read them, or the error of a file that is not UTF-8 or that
/// cannot be read.
///
/// The page is written below a wiki's root of its own, which is removed
/// once it is read.
#[expect(
    clippy::disallowed_methods,
    reason = "the probe writes a file of a tree of its own, which nothing reads yet"
)]
fn page_text(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let data = arguments.bytes("data")?;
    let folder = tree::fresh(arguments.temp()).map_err(InvalidRequestError::Unbuilt)?;
    let outcome = (|| {
        fs::write(folder.join(PAGE), &data).map_err(InvalidRequestError::Unbuilt)?;
        let page = RelativePath::new(PAGE).expect("the page's name should be a path below a root");
        let read = read::current_text(&folder, &page, None)
            .and_then(|text| Ok((text, read::has_crlf(&folder, &page)?)));
        let error = match read {
            Ok((text, crlf)) => return Ok(ProbeOutcome::Returned(json!([text, crlf]))),
            Err(error) => error,
        };
        let exception = match &error {
            ReadError::Decode { .. } => PythonException::PageDecodeError,
            ReadError::Os { error, .. } => PythonException::of_os_error(error),
            ReadError::NotFile { .. } => PythonException::ValueError,
        };
        Ok(ProbeOutcome::Raised {
            exception,
            text: error.to_string(),
        })
    })();
    let removed = fs::remove_dir_all(&folder);
    let outcome = outcome?;
    removed.map_err(InvalidRequestError::Unbuilt)?;
    Ok(outcome)
}

/// Returns the folders of `tree` as the walk's answer lists them.
fn folders(tree: &Tree) -> Vec<Value> {
    tree.folders
        .iter()
        .map(|folder| {
            json!([
                folder.path.as_str(),
                folder.index,
                texts(&folder.folders),
                texts(&folder.files),
            ])
        })
        .collect()
}

/// Returns the entries `tree` takes out as the walk's answer lists them.
fn excluded(tree: &Tree) -> Vec<Value> {
    tree.excluded
        .iter()
        .map(|excluded| {
            let (cause, pattern) = match &excluded.cause {
                Cause::Index => ("index", None),
                Cause::Dot => ("dot", None),
                Cause::Link => ("link", None),
                Cause::Pattern(pattern) => ("pattern", Some(pattern.as_str())),
                Cause::Gitignore => ("gitignore", None),
            };
            json!([
                spelled(excluded.path.as_os_str().as_bytes()),
                cause,
                pattern
            ])
        })
        .collect()
}

/// Returns the texts of `paths`.
fn texts(paths: &[RelativePath]) -> Vec<&str> {
    paths.iter().map(RelativePath::as_str).collect()
}

/// Returns a path as an answer spells it: its text, or the list of its
/// bytes where it is not UTF-8.
pub(in crate::app::probe) fn spelled(path: &[u8]) -> Value {
    str::from_utf8(path).map_or_else(|_| json!(path), Value::from)
}

/// Returns the answer of a walk that fails: Python's `OSError` for a folder
/// that cannot be listed, and otherwise the engine's own message, as a
/// refusal.
pub(in crate::app::probe) fn failed(error: &WalkError) -> ProbeOutcome {
    match error {
        WalkError::ListFolder { error: listed, .. } => ProbeOutcome::Raised {
            exception: PythonException::of_os_error(listed),
            text: error.to_string(),
        },
        WalkError::Settings(error) => settings::failed(error),
        error => ProbeOutcome::Refused(probe::chain(error)),
    }
}
