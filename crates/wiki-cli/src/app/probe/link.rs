//! The link folders of a wiki and the wikis there, each under the name the
//! reference side's names state.
//!
//! Each reads a tree on disk, which the harness gives both sides at the same
//! absolute path, and a link's target is joined onto the wiki's root as
//! `lint` joins it. A spelling in an answer is v1's, from the root.

use std::any;
use std::collections::HashSet;
use std::path::Path;

use serde_json::json;
use wiki_core::link;
use wiki_core::link::LinkWikiError;
use wiki_core::link::Links;
use wiki_core::link::Noticed;
use wiki_core::link::SkipCause;
use wiki_core::name;
use wiki_core::notice::Notice;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::settings;
use crate::app::probe::walk;

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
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

/// Answers the text of v1's refusal of a link folder of the wiki at `root`
/// that an alias leads back into it, or `None`, and each link folder v1
/// notes as absent from this machine, as written; or the error of the
/// settings' links block, as v1 raises it.
fn link_folders(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = probe::name::root(arguments)?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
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

/// Answers what v1 makes of the link target `target` below the wiki at
/// `root`, joined onto the root: the link folder that holds it, spelled
/// from the root, or `None`; for a target outside the root that no folder
/// holds, the entry that would admit it; the spelling of the file, page or
/// folder it names; for a target under a folder on this machine, the index
/// of the folder the wiki enclosing it indexes; each `None` where v1 has
/// none; and the kind of each notice, in the order emitted. A guest whose
/// settings fail raises v1's `ValueError`.
fn external_target(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = probe::name::root(arguments)?;
    let target = arguments.text("target")?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
    let folders = match settings.links() {
        Ok(folders) => folders,
        Err(error) => return Ok(settings::failed(&error)),
    };
    let context = arguments.context();
    let links = Links::new(
        &root,
        folders,
        arguments.places(),
        arguments.tzpath(),
        arguments.git(),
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
    let held = folder.map(|folder| spelled(&folder.joined, &root));
    let notices = noticed.place(&mut HashSet::new());
    Ok(ProbeOutcome::Returned(json!([
        held,
        entry,
        spelling,
        index,
        probe::name::kinds(&notices)
    ])))
}

/// Answers why the walk of the wiki at `root` takes out the target `target`
/// of an index row, where it is still on disk: `link`, `pattern` with the
/// pattern, `gitignore`, or `None`, as v1 asks in turn, and the kind of each
/// notice, in the order emitted.
fn skip_cause(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = probe::name::root(arguments)?;
    let target = arguments.text("target")?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
    let mut listing = Listing::new(root, PatternSource::Settings(&settings), arguments.git());
    let mut notices = Vec::new();
    let cause = match link::skip_cause(&mut listing, target, arguments.context(), &mut notices) {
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
        probe::name::kinds(&notices)
    ])))
}

/// Answers the target from the root that the link target `target` takes
/// below the wiki at `root`: read from the root, where it lands inside it,
/// and read from the folder of the page `path`, each `None` where v1 has
/// none; and the kind of each notice, in the order emitted.
fn canonical_link_target(
    arguments: &mut Arguments<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = probe::name::root(arguments)?;
    let page = arguments.relative_path("path")?;
    let target = arguments.text("target")?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
    let context = arguments.context();
    let mut listing = Listing::new(
        root.clone(),
        PatternSource::Settings(&settings),
        arguments.git(),
    );
    let mut notices = Vec::new();
    let joined = link::joined(&root, target);
    let form = if name::inside_root(&root, &joined) {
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
            ProbeOutcome::Returned(json!([form, canonical, probe::name::kinds(&notices)]))
        }
        Err(error) => walk::failed(&error),
    })
}

/// Returns `path`, a normalized absolute path, spelled from the folder
/// `start` as `os.path.relpath` spells it.
fn spelled(path: &Path, start: &Path) -> String {
    wiki_pytext::path::relpath(&path.to_string_lossy(), &start.to_string_lossy())
}

/// Returns the answer of a question that needs a guest wiki and fails: v1's
/// `ValueError` for a guest's settings, Python's error of a fence that
/// cannot be drawn, and otherwise the engine's own message, as a refusal.
pub(in crate::app::probe) fn failed(error: &LinkWikiError) -> ProbeOutcome {
    match error {
        LinkWikiError::Settings { .. } => ProbeOutcome::Raised {
            exception: PythonException::ValueError,
            text: error.to_string(),
        },
        LinkWikiError::Walk(error) => walk::failed(error),
        error => ProbeOutcome::Refused(probe::chain(error)),
    }
}
