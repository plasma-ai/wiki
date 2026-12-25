//! Resolving wiki names, paths and link targets.
//!
//! Both implementations read the same tree on disk. Paths are relative to
//! the wiki root, with byte arrays for names outside UTF-8.

use std::any;
use std::os::unix::ffi::OsStrExt as _;

use serde_json::Value;
use serde_json::json;
use wiki_core::Run;
use wiki_core::name;
use wiki_core::name::ReadRootNameError;
use wiki_core::name::ResolveNameError;
use wiki_core::walk::Listing;
use wiki_core::walk::WalkError;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::notice;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::settings;
use crate::app::probe::tree;
use crate::app::probe::walk;

pub(super) const ENTRIES: &[ProbeEntry] = &[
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

/// Returns the resolved file and notice kinds in emission order.
fn resolve_path(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = tree::root(arguments)?;
    let typed = arguments.text("name")?;
    let settings = arguments.config.settings(root);
    let mut listing = Listing::from_settings(&settings, &arguments.config.git);
    let Run { result, notices } = name::resolve_path(&mut listing, typed, arguments.context);
    Ok(match result {
        Ok(path) => {
            let relative = name::relpath(listing.root(), &path);
            ProbeOutcome::Returned(json!([
                walk::spelled(relative.as_bytes()),
                notice::kinds(&notices)
            ]))
        }
        Err(error) => failed(&error),
    })
}

/// Reports a nested wiki refusal separately from a failed lookup.
fn resolve_folder(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = tree::root(arguments)?;
    let typed = arguments.text("name")?;
    let settings = arguments.config.settings(root);
    let mut listing = Listing::from_settings(&settings, &arguments.config.git);
    let Run { result, notices } = name::resolve_folder(&mut listing, typed, arguments.context);
    Ok(match result {
        Ok(folder) => {
            let refusal = name::refuse_enclosing_wiki(listing.root(), &folder)
                .err()
                .map(|error| error.to_string());
            ProbeOutcome::Returned(json!([folder.as_str(), refusal, notice::kinds(&notices)]))
        }
        Err(error) => failed(&error),
    })
}

/// Returns the entry name, link target and whether the link uses the stem.
/// The root has no link target or stem flag.
fn path_to_name(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = tree::root(arguments)?;
    let entry = arguments.relative_path("path")?;
    let named = match name::path_to_name(&root, &entry) {
        Ok(named) => named,
        Err(ReadRootNameError::Read(error)) => {
            let exception = PythonException::of_read_error(&error);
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

/// Replaces the resolved wiki root with `<root>` in a UTF-8 page path.
fn target_page(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = tree::root(arguments)?;
    let target = arguments.text("target")?;
    let page = name::target_page(&root, target).map(|page| match (page.to_str(), root.to_str()) {
        (Some(page), Some(real)) => Value::from(tree::rooted(page, real)),
        _ => walk::spelled(page.as_os_str().as_bytes()),
    });
    Ok(ProbeOutcome::Returned(json!(page)))
}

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
