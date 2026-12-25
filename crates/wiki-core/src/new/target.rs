//! Resolution and validation of a section that may not exist yet.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::path;
use wiki_pytext::text;

use crate::context::Context;
use crate::filesystem::FileId;
use crate::git;
use crate::link;
use crate::name;
use crate::new::NewError;
use crate::notice::Notice;
use crate::relative::RelativePath;
use crate::settings::Settings;
use crate::settings::Violation;
use crate::walk;
use crate::walk::INDEX;
use crate::walk::Listing;

/// Resolves the target and checks that a later sweep can reach it.
pub(super) fn resolve(
    listing: &mut Listing<'_>,
    settings: &Settings,
    root: &Path,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<RelativePath, NewError> {
    let joined = link::joined(root, name);
    if joined == root {
        return Err(NewError::RootIndex);
    }
    if !name::inside_root(root, &joined) {
        return Err(NewError::OutsideRoot {
            name: name.to_owned(),
        });
    }
    let relative = name::relpath(root, &joined)
        .to_str()
        .expect("the path below the root comes from a UTF-8 name");
    let folder = true_case(listing, root, relative, context)?;
    name::refuse_enclosing_path(root, &folder)?;
    // A typed name loses leading and trailing whitespace even when the
    // naming policy would allow it.
    for part in folder.split('/') {
        let stripped = text::strip(part);
        let violation = if stripped.is_empty() {
            Some(Violation::Blank)
        } else if stripped != part {
            Some(Violation::Padded)
        } else {
            settings.name_violation(part)?
        };
        if let Some(violation) = violation {
            return Err(NewError::InvalidName {
                part: part.to_owned(),
                violation,
            });
        }
    }
    let folder =
        RelativePath::new(folder).expect("the naming policy rejects NUL in a normalized path");
    refuse_symlinks(root, folder.as_str())?;
    let path = folder.as_str().as_bytes();
    if let Some(pattern) = listing.excluded_by(path)? {
        return Err(NewError::Excluded {
            pattern: pattern.to_owned(),
        });
    }
    // The listing cannot tell us whether Git would ignore a future index.
    let fence = git::probe_gitignore_fence(listing.git(), root, path, context)?;
    if fence.unavailable {
        notices.push(Notice::GitFenceUnavailable);
    }
    if fence.fenced {
        return Err(NewError::Gitignored);
    }
    if root.join(folder.as_str()).is_file() {
        return Err(NewError::FileStands {
            name: name.to_owned(),
        });
    }
    Ok(folder)
}

/// Uses the disk's spelling up to the last existing folder.
fn true_case(
    listing: &mut Listing<'_>,
    root: &Path,
    folder: &str,
    context: Context<'_>,
) -> Result<String, NewError> {
    let mut prefix = folder;
    while !prefix.is_empty() && !root.join(prefix).is_dir() {
        prefix = prefix.rsplit_once('/').map_or("", |(parent, _)| parent);
    }
    let cased = name::true_case(listing, prefix.as_bytes(), context)?;
    // An undecodable name folds to a surrogate that no UTF-8 name can match.
    let mut cased = String::from_utf8(cased).expect("a match for a UTF-8 name should be UTF-8");
    cased.push_str(&folder[prefix.len()..]);
    Ok(cased)
}

/// Checks the parent and records its identity for publication and the sweep.
pub(super) fn parent(
    root: &Path,
    folder: &RelativePath,
    name: &str,
) -> Result<(RelativePath, FileId), NewError> {
    let parent = folder.parent().expect("a new section is below the root");
    let scope = RelativePath::walked(parent.to_owned());
    let parent = root.join(scope.as_str());
    let Some(id) = FileId::folder(&parent) else {
        return Err(NewError::NoParent {
            parent: path::PurePath::new(scope.as_str()).as_str().to_owned(),
        });
    };
    // Normalization can hide a missing folder or a symlink whose `..`
    // would take the caller to a different parent.
    let literal = path::PurePath::new(name);
    if literal.parts().any(|part| part == "..") {
        refuse_symlinks(root, literal.as_str())?;
        let parent = literal.parent();
        if !root.join(parent.as_str()).is_dir() {
            return Err(NewError::NoParent {
                parent: parent.as_str().to_owned(),
            });
        }
    }
    // Sweeping an unindexed parent would give it a placeholder description.
    if !scope.is_root() && !parent.join(INDEX).is_file() {
        return Err(NewError::ParentNotIndexed {
            parent: scope.as_str().to_owned(),
        });
    }
    Ok((scope, id))
}

/// Refuses the first link in the order the caller would traverse the path.
fn refuse_symlinks(root: &Path, folder: &str) -> Result<(), NewError> {
    let mut crossed = PathBuf::new();
    for part in Path::new(folder).components() {
        crossed.push(part);
        if root.join(&crossed).is_symlink() {
            return Err(NewError::Symlink {
                crossed: path::py_display(&crossed),
            });
        }
    }
    Ok(())
}

/// Checks indexes from the root down before claiming the new name.
pub(super) fn index(root: &Path, folder: &RelativePath) -> Result<RelativePath, NewError> {
    let target = Path::new(folder.as_str());
    let ancestors: Vec<_> = target.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        let index = ancestor.join(INDEX);
        let absolute = root.join(&index);
        match fs::metadata(&absolute) {
            Ok(metadata) if ancestor != target && !(metadata.is_file() || metadata.is_dir()) => {
                return Err(NewError::IndexNotFile { path: index });
            }
            Err(error) if walk::is_broken_link(&absolute, &error) => {
                return Err(NewError::IndexBrokenLink { path: index });
            }
            _ => {}
        }
    }
    // Any entry at the target occupies the name, even a FIFO.
    let index = RelativePath::walked(format!("{folder}/{INDEX}"));
    if fs::symlink_metadata(root.join(index.as_str())).is_ok() {
        return Err(NewError::IndexExists { index });
    }
    Ok(index)
}
