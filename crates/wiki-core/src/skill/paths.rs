//! Directory resolution and Git checks for skill installations.

use std::fs;
use std::io;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::path;

use crate::child::RunChildError;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::filesystem::FileId;
use crate::filesystem::MAX_SYMLINKS;
use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;
use crate::tracked::TrackedLinks;
use crate::tracked::Tracking;

/// Installation order, relative to the project or home directory.
const AGENT_DIRS: [&str; 2] = [".claude/skills", ".agents/skills"];

/// A project skill path that cannot be resolved or followed safely.
#[derive(Debug, thiserror::Error)]
pub enum ProjectLinkError {
    /// A path cannot be resolved to a directory.
    #[error("cannot prepare the skills directory")]
    PrepareDirectory(#[from] PathError),
    /// Git tracks a symlink on the shell's route to the working directory.
    #[error(
        "Cannot install the skill: {} is a symlink git tracks.",
        path::py_repr(.path)
    )]
    TrackedPathLink {
        /// The absolute path to the link.
        path: PathBuf,
        /// The resolved target.
        target: PathBuf,
    },
    /// Git could not check a symlink on the shell's route to the working directory.
    #[error(
        "Cannot install the skill: {} is a symlink, and git could not tell whether it is \
        tracked ({failure}).",
        path::py_repr(.path)
    )]
    UncheckedPathLink {
        /// The absolute path to the link.
        path: PathBuf,
        /// The Git diagnostic or the reason Git could not run.
        failure: String,
    },
    /// Git tracks a symlink on the way to an agent's skills directory.
    #[error(
        "Cannot install the skill: {} is a symlink git tracks.",
        path::diagnostic(.path)
    )]
    TrackedLink {
        /// The link relative to the project, or its absolute path if outside.
        path: PathBuf,
        /// The resolved target.
        target: PathBuf,
    },
    /// Git could not check a symlink on the way to an agent's skills directory.
    #[error(
        "Cannot install the skill: {} is a symlink, and git could not tell whether it is \
        tracked ({failure}).",
        path::diagnostic(.path)
    )]
    UncheckedLink {
        /// The link relative to the project, or its absolute path if outside.
        path: PathBuf,
        /// The Git diagnostic or the reason Git could not run.
        failure: String,
    },
    /// Git failed to start for a reason other than a missing file, or a pipe failed.
    #[error(transparent)]
    Git(RunChildError),
    /// The run was asked to stop while Git ran.
    #[error(transparent)]
    Interrupted(Interrupted),
}

from_interruptible!(ProjectLinkError, RunChildError, Git);

/// The directories the agents will read and the paths needed to reach them.
#[derive(Debug)]
pub struct Destinations {
    pub(super) targets: Vec<PathBuf>,
    pub(super) required: Vec<PathBuf>,
}

impl Destinations {
    /// Resolves the user's own links, including links in a dotfiles repository.
    ///
    /// # Errors
    ///
    /// Returns [`PathError`] for an invalid directory.
    pub fn home(root: &Path) -> Result<Self, PathError> {
        Self::resolve_agents(root, Vec::new(), |_, _| Ok(()))
    }

    /// Checks the shell's route into the project and both agents' skills directories.
    ///
    /// A committed link could redirect a replacement outside the repository.
    /// The one exception is a link to this project's other skills directory.
    /// The installer checks both routes even when they lead to the same place.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectLinkError`] if a directory cannot be resolved, a
    /// link is tracked or cannot be checked, or the run is interrupted.
    pub fn project(
        links: &TrackedLinks<'_>,
        root: &Path,
        logical: Option<&Path>,
    ) -> Result<Self, ProjectLinkError> {
        let mut required = Vec::new();
        if let Some(logical) = logical {
            resolve(logical, &mut required, |path, metadata| {
                check_link(links, path, metadata, None)
            })?;
        }
        let root = std::path::absolute(root).with_path(root)?;
        let [claude, codex] = AGENT_DIRS.map(|dir| root.join(dir));
        Self::resolve_agents(&root, required, |path, metadata| {
            if (path == claude && shares_skills(links, path, &codex)?)
                || (path == codex && shares_skills(links, path, &claude)?)
            {
                return Ok(());
            }
            check_link(links, path, metadata, Some(&root))
        })
    }

    fn resolve_agents<E: From<PathError>>(
        root: &Path,
        mut required: Vec<PathBuf>,
        mut check: impl FnMut(&Path, &fs::Metadata) -> Result<(), E>,
    ) -> Result<Self, E> {
        let mut targets = Vec::new();
        for dir in AGENT_DIRS {
            let target = resolve(&root.join(dir), &mut required, &mut check)?;
            targets.push(target);
        }
        Ok(Self { targets, required })
    }
}

/// Reports the shell's route as an absolute path, quoted because a clone
/// can choose its components. An agent's link is relative to the project
/// when possible.
fn check_link(
    links: &TrackedLinks<'_>,
    path: &Path,
    metadata: &fs::Metadata,
    project: Option<&Path>,
) -> Result<(), ProjectLinkError> {
    let agent = project.map(|root| path.strip_prefix(root).unwrap_or(path).to_path_buf());
    match links.tracking(path, metadata)? {
        Tracking::Untracked => Ok(()),
        Tracking::Tracked => {
            let target = path::realpath(path, Path::new("/"))
                .expect("a path read from the file system should hold no NUL");
            Err(match agent {
                Some(path) => ProjectLinkError::TrackedLink { path, target },
                None => ProjectLinkError::TrackedPathLink {
                    path: path.to_path_buf(),
                    target,
                },
            })
        }
        Tracking::Unknown(failure) => Err(match agent {
            Some(path) => ProjectLinkError::UncheckedLink { path, failure },
            None => ProjectLinkError::UncheckedPathLink {
                path: path.to_path_buf(),
                failure,
            },
        }),
    }
}

/// A second tracked link cannot establish a shared directory. Both links
/// could point outside the project. A local link gets its own check when
/// resolving the other agent's route.
fn shares_skills(
    links: &TrackedLinks<'_>,
    link: &Path,
    counterpart: &Path,
) -> Result<bool, ProjectLinkError> {
    // A shared directory may still need to be created.
    let same_path = || {
        path::realpath(link, Path::new("/")).ok()
            == path::realpath(counterpart, Path::new("/")).ok()
    };
    let Ok(entry) = fs::symlink_metadata(counterpart) else {
        return Ok(same_path());
    };
    let directory = if entry.is_symlink() {
        if !matches!(links.tracking(counterpart, &entry)?, Tracking::Untracked) {
            return Ok(false);
        }
        let Ok(target) = fs::metadata(counterpart) else {
            return Ok(same_path());
        };
        target
    } else {
        entry
    };
    Ok(fs::metadata(link).is_ok_and(|target| FileId::of(&target) == FileId::of(&directory)))
}

/// Checks each symlink and records every link and directory the original
/// route still needs, including those elided by `..`. A missing suffix can
/// be created, but a missing component before `..` would leave the route
/// broken even after creating the destination.
#[expect(
    clippy::disallowed_methods,
    reason = "compare physical directories even on case-insensitive volumes"
)]
pub(super) fn resolve<E: From<PathError>>(
    path: &Path,
    required: &mut Vec<PathBuf>,
    mut check: impl FnMut(&Path, &fs::Metadata) -> Result<(), E>,
) -> Result<PathBuf, E> {
    let failed = |source| {
        E::from(PathError {
            path: path.to_path_buf(),
            source,
        })
    };
    let mut rest = std::path::absolute(path).map_err(failed)?;
    let mut followed = 0;
    'walk: loop {
        let mut resolved = PathBuf::new();
        let mut parts = rest.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                fs::metadata(resolved.join("..")).map_err(failed)?;
                required.push(resolved.clone());
                resolved.pop();
                continue;
            }
            resolved.push(part);
            let metadata = match fs::symlink_metadata(&resolved) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if parts.clone().any(|part| part == Component::ParentDir) {
                        return Err(failed(error));
                    }
                    resolved.pop();
                    let parent = fs::canonicalize(&resolved).map_err(failed)?;
                    return Ok(parent.join(part).join(parts.as_path()));
                }
                Err(error) => return Err(failed(error)),
            };
            if metadata.is_dir() {
                continue;
            }
            if !metadata.is_symlink() {
                return Err(failed(io::Error::from_raw_os_error(libc::ENOTDIR)));
            }
            check(&resolved, &metadata)?;
            required.push(resolved.clone());
            followed += 1;
            if followed > MAX_SYMLINKS {
                return Err(failed(io::Error::from_raw_os_error(libc::ELOOP)));
            }
            let target = fs::read_link(&resolved).map_err(failed)?;
            resolved.pop();
            rest = resolved.join(target).join(parts.as_path());
            continue 'walk;
        }
        return fs::canonicalize(path).map_err(failed);
    }
}
