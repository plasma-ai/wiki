//! The names of a wiki's entries: how a typed name becomes a file or a
//! folder, and the name, the link target and the page of a path, each under
//! the name the reference side's names state.
//!
//! Each reads a tree on disk, which the harness gives both sides at the same
//! absolute path. A path in an answer is relative to the wiki's root, as
//! v1's `_relpath` spells it, and one that is not UTF-8 is the list of its
//! bytes.

use std::any;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use serde_json::Value;
use serde_json::json;
use wiki_core::Run;
use wiki_core::name;
use wiki_core::name::ReadRootNameError;
use wiki_core::name::ResolveNameError;
use wiki_core::notice::Notice;
use wiki_core::read::ReadError;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::WalkError;
use wiki_pytext::path;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::pytext::path as tree;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::settings;
use crate::app::probe::walk;

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "resolve_path",
        home: || any::type_name_of_val(&name::resolve_path),
        answer: resolve_path,
    },
    ProbeEntry {
        name: "resolve_folder",
        home: || any::type_name_of_val(&name::resolve_folder),
        answer: resolve_folder,
    },
    ProbeEntry {
        name: "path_to_name",
        home: || any::type_name_of_val(&name::path_to_name),
        answer: path_to_name,
    },
    ProbeEntry {
        name: "target_page",
        home: || any::type_name_of_val(&name::target_page),
        answer: target_page,
    },
];

/// Answers the file v1's `_resolve_path` resolves `name` to below the wiki
/// at `root`, and the kind of each notice, in the order emitted; or the
/// error, as v1 raises it.
fn resolve_path(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = root(arguments)?;
    let typed = arguments.text("name")?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
    let mut listing = Listing::new(
        root.clone(),
        PatternSource::Settings(&settings),
        arguments.git(),
    );
    let Run { result, notices } = name::resolve_path(&mut listing, typed, arguments.context());
    Ok(match result {
        Ok(path) => {
            let relative = name::relpath(&root, &path);
            ProbeOutcome::Returned(json!([walk::spelled(relative.as_bytes()), kinds(&notices)]))
        }
        Err(error) => failed(&error),
    })
}

/// Answers the folder v1's `_resolve_folder` resolves the scope `name` to
/// below the wiki at `root`, the text of the error that refuses it as a
/// scope inside another wiki, or `None`, and the kind of each notice, in
/// the order emitted; or the error, as v1 raises it.
fn resolve_folder(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = root(arguments)?;
    let typed = arguments.text("name")?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
    let mut listing = Listing::new(
        root.clone(),
        PatternSource::Settings(&settings),
        arguments.git(),
    );
    let Run { result, notices } = name::resolve_folder(&mut listing, typed, arguments.context());
    Ok(match result {
        Ok(folder) => {
            let refusal = name::refuse_enclosing_wiki(&root, &folder)
                .err()
                .map(|error| error.to_string());
            ProbeOutcome::Returned(json!([folder.as_str(), refusal, kinds(&notices)]))
        }
        Err(error) => failed(&error),
    })
}

/// Answers v1's name of the entry `path` below the wiki at `root`, its link
/// target and whether it is linked by its stem, the last two `None` for the
/// root; or the error of a read of the root's name, as v1 raises it.
fn path_to_name(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = root(arguments)?;
    let entry = arguments.relative_path("path")?;
    let named = match name::path_to_name(&root, &entry) {
        Ok(named) => named,
        Err(ReadRootNameError::Read(error)) => {
            let exception = match &error {
                ReadError::Decode { .. } => PythonException::PageDecodeError,
                ReadError::Os { error, .. } => PythonException::of_os_error(error),
                ReadError::NotFile { .. } => PythonException::ValueError,
            };
            return Ok(ProbeOutcome::Raised {
                exception,
                text: error.to_string(),
            });
        }
        Err(ReadRootNameError::Field(_)) => return Ok(probe::past_list()),
        Err(error @ ReadRootNameError::NotUtf8 { .. }) => {
            return Ok(ProbeOutcome::Refused(probe::chain(&error)));
        }
    };
    if entry.is_root() {
        return Ok(ProbeOutcome::Returned(json!([
            named, None::<()>, None::<()>
        ])));
    }
    Ok(ProbeOutcome::Returned(json!([
        named,
        name::link_target(&entry),
        name::links_by_stem(&root, &entry),
    ])))
}

/// Answers the page v1's `_target_page` finds for the link target `target`
/// below the wiki at `root`, with `<root>` in place of the root, or `None`.
fn target_page(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = root(arguments)?;
    let target = arguments.text("target")?;
    let page = name::target_page(&root, target).map(|page| match (page.to_str(), root.to_str()) {
        (Some(page), Some(real)) => Value::from(tree::rooted(page, real)),
        _ => walk::spelled(page.as_os_str().as_bytes()),
    });
    Ok(ProbeOutcome::Returned(json!(page)))
}

/// Returns the argument `root`, resolved as v1 resolves a wiki's root.
pub(in crate::app::probe) fn root(
    arguments: &mut Arguments<'_>,
) -> Result<PathBuf, InvalidRequestError> {
    let root = arguments.text("root")?;
    let cwd = arguments.cwd().ok_or_else(|| {
        InvalidRequestError::Unbuilt(io::Error::other("the working folder cannot be read"))
    })?;
    path::realpath(Path::new(root), cwd)
        .map_err(|error| InvalidRequestError::Unbuilt(io::Error::other(error)))
}

/// Returns the kind of each of `notices`, in their order.
pub(in crate::app::probe) fn kinds(notices: &[Notice]) -> Vec<&'static str> {
    notices.iter().map(Notice::kind).collect()
}

/// Returns the answer of a resolution that fails: the exception v1 raises,
/// with its text, and otherwise the engine's own message, as a refusal.
fn failed(error: &ResolveNameError) -> ProbeOutcome {
    let exception = match error {
        ResolveNameError::EntryNotFound { .. } | ResolveNameError::FolderNotFound { .. } => {
            PythonException::FileNotFoundError
        }
        ResolveNameError::OutsideRoot { .. }
        | ResolveNameError::ExcludedByPattern { .. }
        | ResolveNameError::Excluded { .. }
        | ResolveNameError::Realpath(_) => PythonException::ValueError,
        ResolveNameError::Walk(WalkError::ListFolder { error: listed, .. }) => {
            PythonException::of_os_error(listed)
        }
        ResolveNameError::Walk(WalkError::Settings(error)) => return settings::failed(error),
        error => return ProbeOutcome::Refused(probe::chain(error)),
    };
    ProbeOutcome::Raised {
        exception,
        text: error.to_string(),
    }
}
