//! External wiki links and canonical targets.
//!
//! Both implementations read the same tree on disk. Targets are joined to
//! the wiki root as in `lint` and reported relative to that root.

use std::any;
use std::collections::HashSet;

use serde_json::json;
use wiki_core::link;
use wiki_core::link::LinkWikiError;
use wiki_core::link::Links;
use wiki_core::link::Noticed;
use wiki_core::link::SkipCause;
use wiki_core::name;
use wiki_core::notice::Notice;
use wiki_core::walk::Listing;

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
        name: "link_folders",
        home: || any::type_name_of_val(&link::refuse_aliased_link_folders),
        answer: link_folders,
    },
    ProbeEntry {
        name: "external_target",
        home: || any::type_name_of_val(&Links::external_spelling),
        answer: external_target,
    },
    ProbeEntry {
        name: "skip_cause",
        home: || any::type_name_of_val(&link::skip_cause),
        answer: skip_cause,
    },
    ProbeEntry {
        name: "canonical_link_target",
        home: || any::type_name_of_val(&link::canonical_link_target),
        answer: canonical_link_target,
    },
];

/// Reports an alias back into the wiki and any missing link folders.
fn link_folders(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = tree::root(arguments)?;
    let settings = arguments.config.settings(root.clone());
    let folders = match settings.links() {
        Ok(folders) => folders,
        Err(error) => return Ok(settings::failed(&error)),
    };
    let refusal = link::refuse_aliased_link_folders(&root, folders)
        .err()
        .map(|error| error.to_string());
    let missing: Vec<String> = link::missing_link_folders(folders)
        .into_iter()
        .filter_map(|notice| {
            if let Notice::LinkFolderMissing { folder } = notice {
                Some(folder)
            } else {
                None
            }
        })
        .collect();
    Ok(ProbeOutcome::Returned(json!([refusal, missing])))
}

/// Returns the link folder, suggested entry, target spelling, guest index and notices.
///
/// Only targets outside the wiki and all configured link folders need a
/// suggested entry. Only a local folder can supply a guest index.
fn external_target(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = tree::root(arguments)?;
    let target = arguments.text("target")?;
    let settings = arguments.config.settings(root.clone());
    let folders = match settings.links() {
        Ok(folders) => folders,
        Err(error) => return Ok(settings::failed(&error)),
    };
    let context = arguments.context;
    let links = Links::new(
        &root,
        folders,
        arguments.config.places(),
        &arguments.config.tzpath,
        &arguments.config.git,
    );
    let joined = link::joined(&root, target);
    let folder = links.external_folder(&joined);
    let entry = (folder.is_none() && !name::inside_root(&root, &joined))
        .then(|| link::outside_entry(&root, &joined))
        .flatten();
    let mut noticed = Noticed::default();
    let spelling = match links.external_spelling(&joined, context, &mut noticed) {
        Ok(spelling) => spelling,
        Err(error) => return Ok(failed(&error)),
    };
    let index = match folder {
        Some(folder) if folder.joined.is_dir() => {
            match links.external_index_target(&joined, context, &mut noticed) {
                Ok(index) => index,
                Err(error) => return Ok(failed(&error)),
            }
        }
        _ => None,
    };
    let held = folder.map(|folder| link::relpath(&folder.joined, &root));
    let notices = noticed.place(&mut HashSet::new());
    Ok(ProbeOutcome::Returned(json!([
        held,
        entry,
        spelling,
        index,
        notice::kinds(&notices)
    ])))
}

/// Reports the first rule that excludes an existing index target.
fn skip_cause(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = tree::root(arguments)?;
    let target = arguments.text("target")?;
    let settings = arguments.config.settings(root);
    let mut listing = Listing::from_settings(&settings, &arguments.config.git);
    let mut notices = Vec::new();
    let cause = match link::skip_cause(&mut listing, target, arguments.context, &mut notices) {
        Ok(cause) => cause,
        Err(error) => return Ok(walk::failed(&error)),
    };
    let (cause, pattern) = match cause {
        Some(SkipCause::Link) => (Some("link"), None),
        Some(SkipCause::Pattern(pattern)) => (Some("pattern"), Some(pattern)),
        Some(SkipCause::Gitignore) => (Some("gitignore"), None),
        None => (None, None),
    };
    Ok(ProbeOutcome::Returned(json!([
        cause,
        pattern,
        notice::kinds(&notices)
    ])))
}

/// Compares the root-relative spelling with the target resolved from the page.
fn canonical_link_target(
    arguments: &mut Arguments<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = tree::root(arguments)?;
    let page = arguments.relative_path("path")?;
    let target = arguments.text("target")?;
    let settings = arguments.config.settings(root);
    let context = arguments.context;
    let mut listing = Listing::from_settings(&settings, &arguments.config.git);
    let mut notices = Vec::new();
    let joined = link::joined(listing.root(), target);
    let form = if name::inside_root(listing.root(), &joined) {
        link::root_relative_form(&mut listing, &joined, context, &mut notices)
    } else {
        Ok(None)
    };
    let canonical = form.and_then(|form| {
        link::canonical_link_target(&mut listing, &page, target, context, &mut notices)
            .map(|canonical| (form, canonical))
    });
    Ok(match canonical {
        Ok((form, canonical)) => {
            ProbeOutcome::Returned(json!([form, canonical, notice::kinds(&notices)]))
        }
        Err(error) => walk::failed(&error),
    })
}

/// A guest settings error raises `ValueError`, including the guest's path.
pub(super) fn failed(error: &LinkWikiError) -> ProbeOutcome {
    match error {
        LinkWikiError::Settings { .. } => ProbeOutcome::Raised {
            exception: PythonException::ValueError,
            text: error.to_string(),
        },
        LinkWikiError::Walk(error) => walk::failed(error),
        error => ProbeOutcome::Refused(probe::chain(error)),
    }
}
