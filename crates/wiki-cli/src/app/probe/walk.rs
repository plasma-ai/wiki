//! Walking a wiki, reading page bytes and counting files scanned by search.
//!
//! Both implementations walk the same tree on disk. Paths are relative to
//! the wiki root and non-UTF-8 names are byte arrays.

use std::any;
use std::fs;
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
use wiki_core::walk::Cause;
use wiki_core::walk::Listing;
use wiki_core::walk::Tree;
use wiki_core::walk::WalkError;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::format::patterns::gateway;
use crate::app::probe::notice;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::settings;
use crate::app::probe::tree;

pub(super) const ENTRIES: &[ProbeEntry] = &[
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

pub(super) const PATTERNS: &[PatternEntry] = &[gateway!(WORD, wiki_core::read::WORD, [Finditer])];

/// Lists folders and exclusions in walk order, Git exclusions in byte order
/// and notice kinds in emission order.
fn walk(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = arguments.text("root")?;
    let scope = arguments.relative_path("scope")?;
    let root = tree::resolve(Path::new(root), arguments.cwd()?)?;
    let settings = arguments.config.settings(root);
    let context = arguments.context;
    let mut listing = Listing::from_settings(&settings, &arguments.config.git);
    let Run {
        result,
        mut notices,
    } = listing.walk(&scope, context);
    let tree = match result {
        Ok(tree) => tree,
        Err(error) => return Ok(failed(&error)),
    };
    let fence = listing.fence(context);
    notices.extend(fence.notices);
    let fence = match fence.result {
        Ok(fence) => fence,
        Err(error) => return Ok(failed(&error)),
    };
    let mut fenced: Vec<_> = fence.iter().map(Vec::as_slice).collect();
    fenced.sort();
    Ok(ProbeOutcome::Returned(json!([
        folders(&tree),
        excluded(&tree),
        fenced.into_iter().map(spelled).collect::<Vec<_>>(),
        notice::kinds(&notices),
    ])))
}

/// Counts folders, files, frontmatter blocks and unreadable files in the scope.
fn walk_and_read(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = arguments.text("root")?;
    let scope = arguments.relative_path("scope")?;
    let root = tree::resolve(Path::new(root), arguments.cwd()?)?;
    let settings = arguments.config.settings(root.clone());
    let exclusions = match settings.exclude() {
        Ok(policy) => &policy.exclusions,
        Err(error) => return Ok(settings::failed(&error)),
    };
    let Run { result, notices } = floor::floor(
        &root,
        &scope,
        exclusions,
        &arguments.config.git,
        arguments.context,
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
    Ok(ProbeOutcome::Returned(json!([
        folders,
        files,
        blocks,
        unread,
        notice::kinds(&notices)
    ])))
}

/// Returns the decoded text and whether the original bytes include a carriage return.
#[expect(
    clippy::disallowed_methods,
    reason = "the probe sets up a private fixture before the engine reads it"
)]
fn page_text(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let data = arguments.bytes("data")?;
    tree::in_temp(arguments, |folder| {
        fs::write(folder.join(tree::PAGE), &data).map_err(InvalidRequestError::Unbuilt)?;
        let page =
            RelativePath::new(tree::PAGE).expect("the page's name should be a path below a root");
        let read = read::current_text(folder, &page, None)
            .and_then(|text| Ok((text, read::has_crlf(folder, &page)?)));
        Ok(match read {
            Ok((text, crlf)) => ProbeOutcome::Returned(json!([text, crlf])),
            Err(error) => ProbeOutcome::Raised {
                exception: PythonException::of_read_error(&error),
                text: error.to_string(),
            },
        })
    })
}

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

fn texts(paths: &[RelativePath]) -> Vec<&str> {
    paths.iter().map(RelativePath::as_str).collect()
}

/// Uses a byte array when JSON cannot represent a path as text.
pub(super) fn spelled(path: &[u8]) -> Value {
    str::from_utf8(path).map_or_else(|_| json!(path), Value::from)
}

/// Maps listing failures to Python's OS errors and preserves settings errors.
pub(super) fn failed(error: &WalkError) -> ProbeOutcome {
    match error {
        WalkError::ListFolder { error: listed, .. } => ProbeOutcome::Raised {
            exception: PythonException::of_os_error(listed),
            text: error.to_string(),
        },
        WalkError::Settings(error) => settings::failed(error),
        error => ProbeOutcome::Refused(probe::chain(error)),
    }
}
