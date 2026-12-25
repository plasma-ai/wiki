//! Python path resolution and `pathlib` operations.
//!
//! The comparison ignores the text of `pathlib` errors and returns null
//! when Python raises `ValueError`.

use std::any;
use std::fs;
use std::fs::File;
use std::os::unix;
use std::path::Path;

use serde_json::Value;
use serde_json::json;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::path::RealpathError;

use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::tree;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "os_path_realpath",
        home: || any::type_name_of_val(&path::realpath),
        answer: realpath,
    },
    ProbeEntry {
        name: "pathlib_parse",
        home: || any::type_name_of_val(&PurePath::new),
        answer: parse,
    },
    ProbeEntry {
        name: "pathlib_joinpath",
        home: || any::type_name_of_val(&PurePath::joinpath),
        answer: |arguments| {
            let path = PurePath::new(arguments.text("path")?);
            let other = arguments.text("other")?;
            Ok(ProbeOutcome::Returned(Value::from(
                path.joinpath(other).as_str(),
            )))
        },
    },
    ProbeEntry {
        name: "pathlib_relative_to",
        home: || any::type_name_of_val(&PurePath::relative_to),
        answer: relative_to,
    },
    ProbeEntry {
        name: "pathlib_with_name",
        home: || any::type_name_of_val(&PurePath::with_name),
        answer: |arguments| {
            let path = PurePath::new(arguments.text("path")?);
            let name = arguments.text("name")?;
            Ok(ProbeOutcome::Returned(spelled(path.with_name(name))))
        },
    },
    ProbeEntry {
        name: "pathlib_with_suffix",
        home: || any::type_name_of_val(&PurePath::with_suffix),
        answer: |arguments| {
            let path = PurePath::new(arguments.text("path")?);
            let suffix = arguments.text("suffix")?;
            Ok(ProbeOutcome::Returned(spelled(path.with_suffix(suffix))))
        },
    },
];

/// Returns both `realpath` and `Path.resolve` spellings with a common `<root>`.
fn realpath(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let entries = arguments.text_lists("tree")?;
    let path = arguments.text("path")?;
    // The temporary directory may itself be relative.
    let cwd = arguments.cwd()?;
    tree::in_temp(arguments, |folder| {
        let root = folder.to_string_lossy();
        build(&root, &entries)?;
        let real = tree::resolve(folder, cwd)?;
        match path::realpath(Path::new(&format!("{root}/{path}")), cwd) {
            Ok(resolved) => {
                let rooted = tree::rooted(&resolved.to_string_lossy(), &real.to_string_lossy());
                Ok(ProbeOutcome::Returned(json!([rooted, rooted])))
            }
            Err(error @ RealpathError::EmbeddedNull) => Ok(ProbeOutcome::Raised {
                exception: PythonException::ValueError,
                text: error.to_string(),
            }),
        }
    })
}

/// Builds the tree `tree` below `root`: each entry is a folder (`dir` and
/// its path), an empty file (`file` and its path) or a link (`link`, its
/// path and its target), in the order given. A target that opens with `/`
/// is read below `root`.
fn build(root: &str, tree: &[Vec<&str>]) -> Result<(), InvalidRequestError> {
    for entry in tree {
        let made = match entry.as_slice() {
            ["dir", path] => fs::create_dir(format!("{root}/{path}")),
            ["file", path] => File::create(format!("{root}/{path}")).map(drop),
            ["link", path, target] => {
                let target = if target.starts_with('/') {
                    format!("{root}{target}")
                } else {
                    (*target).to_owned()
                };
                unix::fs::symlink(target, format!("{root}/{path}"))
            }
            _ => {
                return Err(InvalidRequestError::WrongType {
                    name: "tree",
                    expected: "a list of folders, files and links",
                });
            }
        };
        made.map_err(InvalidRequestError::Unbuilt)?;
    }
    Ok(())
}

/// Answers what `pathlib` makes of `path`: its text, its parts, its name,
/// stem and suffix, its parent, its parents, and whether it is absolute.
fn parse(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let path = PurePath::new(arguments.text("path")?);
    let parents: Vec<String> = path.parents().map(|parent| parent.to_string()).collect();
    Ok(ProbeOutcome::Returned(json!([
        path.as_str(),
        Vec::from_iter(path.parts()),
        path.name(),
        path.stem(),
        path.suffix(),
        path.parent().as_str(),
        parents,
        path.is_absolute(),
    ])))
}

/// Answers whether `path` is relative to `other`, and `path` read from
/// `other`.
fn relative_to(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let path = PurePath::new(arguments.text("path")?);
    let other = PurePath::new(arguments.text("other")?);
    Ok(ProbeOutcome::Returned(json!([
        path.is_relative_to(&other),
        spelled(path.relative_to(&other)),
    ])))
}

/// Returns the text of `path`, or `None` where there is no path.
fn spelled(path: Option<PurePath>) -> Value {
    Value::from(path.map(|path| path.to_string()))
}
