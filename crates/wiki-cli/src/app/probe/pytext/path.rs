//! Python's paths: `os.path.normpath`, `relpath` and `realpath`, and how
//! `pathlib` parses, joins and changes a path.
//!
//! Where `pathlib` raises a `ValueError`, an answer is `None`, as the
//! reference side answers it: v1 reads none of those messages.

use std::any;
use std::fs;
use std::fs::File;
use std::io;
use std::os::unix;
use std::path::Path;
use std::path::PathBuf;
use std::process;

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

/// What stands in an answer of `os_path_realpath` for the resolved folder the
/// tree is built in, which differs from one side to the other.
const ROOT: &str = "<root>";

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "os_path_normpath",
        home: || any::type_name_of_val(&path::normpath),
        answer: |arguments| {
            let text = arguments.text("path")?;
            Ok(ProbeOutcome::Returned(Value::from(path::normpath(text))))
        },
    },
    ProbeEntry {
        name: "os_path_relpath",
        home: || any::type_name_of_val(&path::relpath),
        answer: relpath,
    },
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

/// Answers the path that leads from `start` to `path`, two absolute paths.
fn relpath(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let path = absolute(arguments, "path")?;
    let start = absolute(arguments, "start")?;
    Ok(ProbeOutcome::Returned(Value::from(path::relpath(
        path, start,
    ))))
}

/// Answers the path `path` names below a folder that holds the tree `tree`,
/// as `realpath` resolves it and as `Path.resolve` does, with [`ROOT`] for
/// the resolved folder. The tree is built in a folder of its own and removed
/// once it is resolved. That folder is below the folder for temporary files,
/// which may be relative, so the working folder must be readable.
fn realpath(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let tree = arguments.text_lists("tree")?;
    let path = arguments.text("path")?;
    let cwd = arguments.cwd().ok_or_else(|| {
        InvalidRequestError::Unbuilt(io::Error::other("the working folder cannot be read"))
    })?;
    let folder = fresh(arguments.temp()).map_err(InvalidRequestError::Unbuilt)?;
    let outcome = resolved(&folder, cwd, &tree, path);
    let removed = fs::remove_dir_all(&folder);
    let outcome = outcome?;
    removed.map_err(InvalidRequestError::Unbuilt)?;
    Ok(outcome)
}

/// Builds the tree `tree` in `folder` and answers the path `path` names
/// below it, resolved from the working folder `cwd`.
fn resolved(
    folder: &Path,
    cwd: &Path,
    tree: &[Vec<&str>],
    path: &str,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = folder.to_string_lossy();
    build(&root, tree)?;
    let real = path::realpath(folder, cwd).map_err(unresolved)?;
    let real = real.to_string_lossy();
    match path::realpath(Path::new(&format!("{root}/{path}")), cwd) {
        Ok(resolved) => {
            let rooted = rooted(&resolved.to_string_lossy(), &real);
            Ok(ProbeOutcome::Returned(json!([rooted, rooted])))
        }
        Err(error @ RealpathError::EmbeddedNull) => Ok(ProbeOutcome::Raised {
            exception: PythonException::ValueError,
            text: error.to_string(),
        }),
    }
}

/// Returns the request error of a tree whose folder does not resolve.
fn unresolved(error: RealpathError) -> InvalidRequestError {
    InvalidRequestError::Unbuilt(io::Error::other(error))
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

/// Returns `resolved` with [`ROOT`] in place of the folder `real` where it
/// opens with that folder.
pub(in crate::app::probe) fn rooted(resolved: &str, real: &str) -> String {
    match resolved.strip_prefix(real) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{ROOT}{rest}"),
        _ => resolved.to_owned(),
    }
}

/// Makes a folder of its own in `temp` and returns it.
pub(in crate::app::probe) fn fresh(temp: &Path) -> io::Result<PathBuf> {
    let mut count = 0_u32;
    loop {
        let folder = temp.join(format!("wiki-probe-{}-{count}", process::id()));
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => count += 1,
            Err(error) => return Err(error),
        }
    }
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

/// Reads the argument of the parameter `name`, an absolute path.
fn absolute<'a>(
    arguments: &mut Arguments<'a>,
    name: &'static str,
) -> Result<&'a str, InvalidRequestError> {
    let path = arguments.text(name)?;
    if path.starts_with('/') {
        Ok(path)
    } else {
        Err(InvalidRequestError::WrongType {
            name,
            expected: "an absolute path",
        })
    }
}
