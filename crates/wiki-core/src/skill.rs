//! The agent skills bundled with the binary, and their installation.

use std::fs;
use std::fs::Permissions;
use std::io;
use std::os::unix;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use include_dir::Dir;
use include_dir::DirEntry;
use include_dir::include_dir;
use wiki_pytext::path;

use crate::child::RunChildError;
use crate::context::Interrupted;
use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;
use crate::tracked::TrackedLinks;
use crate::tracked::Tracking;

/// The skills folder of the repository, embedded at build time.
static SKILLS: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../wiki/skills");

/// The root of the source tree this crate was built in.
///
/// The tree exists only on the machine that built the crate, and only while
/// it does. It is the checkout [`link`] is given, which refuses a tree that
/// is no checkout, such as the one an installer unpacks a source archive
/// into and may delete later.
pub const CHECKOUT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// The skills folder of the source tree this crate was built in.
pub const SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../wiki/skills");

/// The skills folder of a checkout, relative to its root.
const CHECKOUT_SKILLS: &str = "wiki/skills";

/// The git folder or file that marks a checkout, relative to its root.
const CHECKOUT_GIT: &str = ".git";

/// The mode of a file of a skill, as a package installs it.
const FILE_MODE: u32 = 0o644;

/// The mode of a directory of a skill, as a package installs it.
const DIR_MODE: u32 = 0o755;

/// The skills directory of each agent, relative to the installation root.
const AGENT_DIRS: [&str; 2] = [".claude/skills", ".agents/skills"];

/// A bundled skill as written into one agent's skills directory.
#[derive(Debug, PartialEq, Eq)]
pub struct InstalledSkill {
    /// The skill's name, which is also the name of its directory.
    pub name: String,
    /// The directory the skill was written to.
    pub path: PathBuf,
}

/// The failure of [`install`].
#[derive(Debug, thiserror::Error)]
pub enum InstallSkillsError {
    /// An agent's skills directory could not be created or resolved.
    #[error("cannot prepare the skills directory")]
    PrepareDirectory(#[source] PathError),
    /// A skill could not be written into an agent's skills directory.
    #[error("cannot write skill {name:?}")]
    WriteSkill {
        /// The name of the skill.
        name: String,
        /// The filesystem call that failed.
        source: PathError,
    },
}

/// The failure of [`link`].
#[derive(Debug, thiserror::Error)]
pub enum LinkSkillsError {
    /// The source folder could not be read, as when no clone holds it, or
    /// the tree that holds it is no git checkout.
    #[error("cannot read the skills of the development clone")]
    ReadSource(#[source] PathError),
    /// An agent's skills directory could not be created or resolved.
    #[error("cannot prepare the skills directory")]
    PrepareDirectory(#[source] PathError),
    /// A skill could not be linked into an agent's skills directory.
    #[error("cannot link skill {name:?}")]
    LinkSkill {
        /// The name of the skill.
        name: String,
        /// The filesystem call that failed.
        source: PathError,
    },
}

/// A link on a project's skill paths that git tracks, or cannot tell of
/// ([`refuse_project_links`]).
#[derive(Debug, thiserror::Error)]
pub enum ProjectLinkError {
    /// A part of the working folder as the shell reached it is a symlink git
    /// tracks: a clone's committed link the shell entered the project
    /// through would have the install write the skill where it leads. A
    /// clone may choose the path's names and the link's text, so each shows
    /// as Python's `repr` shows it.
    #[error(
        "Cannot install the skill: {} is a symlink git tracks.",
        path::py_repr(.path)
    )]
    TrackedPathLink {
        /// The link, whole.
        path: PathBuf,
        /// Where the link leads, resolved.
        target: PathBuf,
    },
    /// A part of the working folder as the shell reached it is a symlink
    /// below a `.git` where git is missing or fails, which shows as
    /// [`ProjectLinkError::TrackedPathLink`]'s does.
    #[error(
        "Cannot install the skill: {} is a symlink, and git could not tell whether it is \
        tracked ({failure}).",
        path::py_repr(.path)
    )]
    UncheckedPathLink {
        /// The link, whole.
        path: PathBuf,
        /// The line git failed with, or what stopped it.
        failure: String,
    },
    /// The path is a symlink git tracks: a clone's committed link would have
    /// the install write, and replace, the skill where it leads, outside the
    /// repository.
    #[error(
        "Cannot install the skill: {} is a symlink git tracks.",
        path::py_display(.path)
    )]
    TrackedLink {
        /// The link, below the project's root.
        path: PathBuf,
        /// Where the link leads, resolved: the clone's text, which a hint
        /// shows as Python's `repr` does.
        target: PathBuf,
    },
    /// The path is a symlink below a `.git` where git is missing or fails,
    /// so git cannot tell whether it tracks the link.
    #[error(
        "Cannot install the skill: {} is a symlink, and git could not tell whether it is \
        tracked ({failure}).",
        path::py_display(.path)
    )]
    UncheckedLink {
        /// The link, below the project's root.
        path: PathBuf,
        /// The line git failed with, or what stopped it.
        failure: String,
    },
    /// git cannot be run for a reason other than a missing file, or a pipe
    /// to it fails.
    #[error(transparent)]
    Git(RunChildError),
    /// The run was asked to stop while git ran.
    #[error(transparent)]
    Interrupted(Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<RunChildError> for ProjectLinkError {
    fn from(error: RunChildError) -> Self {
        match error {
            RunChildError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Git(error),
        }
    }
}

/// Refuses, before the first write of an install into the project at
/// `root`, an absolute path, a symlink git tracks, or one git cannot tell
/// of, where the install writes the skill through one, as v1's
/// `refuse_tracked_skill_links` does: each part of `logical`, the working
/// folder as the shell reached it, from the top, and each agent's folder
/// and its skills folder, `.claude`, `.claude/skills`, `.agents` and
/// `.agents/skills`. A clone's committed link there would have the install
/// write, and replace, the skill wherever it leads. A link git does not
/// track is the user's own, and the install follows it. One committed link
/// is followed too, whatever git says: a skills folder that leads to the
/// other agent's skills folder of the project (`shares_skills`), the
/// layout that shares one skills folder between both agents, since the
/// install writes there anyway and checks that folder's own path. The
/// skill's own folder, which the install removes and writes anew, replaces a
/// link where one stands, and is not checked. `links` keeps each
/// repository's links for the run.
///
/// # Errors
///
/// Returns [`ProjectLinkError::TrackedPathLink`] and
/// [`ProjectLinkError::TrackedLink`] for a symlink git tracks,
/// [`ProjectLinkError::UncheckedPathLink`] and
/// [`ProjectLinkError::UncheckedLink`] for one git cannot tell of,
/// [`ProjectLinkError::Git`] where git cannot be run, and
/// [`ProjectLinkError::Interrupted`] where the run is asked to stop.
pub fn refuse_project_links(
    links: &TrackedLinks<'_>,
    root: &Path,
    logical: Option<&Path>,
) -> Result<(), ProjectLinkError> {
    // Each part of the working folder as the shell reached it, from the top,
    // then each agent's folder and its skills folder.
    let mut checked = Vec::new();
    if let Some(logical) = logical {
        let mut part = PathBuf::new();
        for component in logical.components() {
            part.push(component);
            checked.push((part.clone(), None, None));
        }
    }
    // Each agent's skills folder pairs with the other's.
    for (index, dir) in AGENT_DIRS.iter().enumerate() {
        let counterpart = root.join(AGENT_DIRS[1 - index]);
        let mut relative = PathBuf::new();
        for component in Path::new(dir).components() {
            relative.push(component);
            let pair = (relative.as_path() == Path::new(dir)).then(|| counterpart.clone());
            checked.push((root.join(&relative), Some(relative.clone()), pair));
        }
    }
    // A path below the root shows as its name there, and a part of the
    // working folder's path whole.
    for (path, below, counterpart) in checked {
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_symlink() {
            continue;
        }
        if let Some(counterpart) = counterpart
            && shares_skills(links, &path, &counterpart)?
        {
            continue;
        }
        match (links.tracking(&path, &metadata)?, below) {
            (Tracking::Untracked, _) => {}
            (Tracking::Tracked, below) => {
                let target = path::realpath(&path, Path::new("/"))
                    .expect("a path read from the file system should hold no NUL");
                return Err(match below {
                    Some(relative) => ProjectLinkError::TrackedLink {
                        path: relative,
                        target,
                    },
                    None => ProjectLinkError::TrackedPathLink { path, target },
                });
            }
            (Tracking::Unknown(failure), Some(relative)) => {
                return Err(ProjectLinkError::UncheckedLink {
                    path: relative,
                    failure,
                });
            }
            (Tracking::Unknown(failure), None) => {
                return Err(ProjectLinkError::UncheckedPathLink { path, failure });
            }
        }
    }
    Ok(())
}

/// Returns whether the skills folder `link` leads to `counterpart`, the other
/// agent's, as v1's `_shares_skills` judges it.
///
/// Where the counterpart stands, the two are compared by device and inode,
/// so a link that leads there by any route counts, and one that leads to
/// another folder, such as the other agent's own folder or a look-alike in
/// another project, does not. A counterpart that is itself a link counts as
/// the project's own only where git does not track it, as its own check
/// then follows it as the user's; one git tracks, or cannot tell of, is no
/// folder of the project's own, as two skills folders committed as links to
/// one folder outside it show, so the pair is judged as any links are.
/// Where nothing stands there yet, as the install makes it, the link's
/// resolved path must be the counterpart's, whose parent is then the
/// project's real folder of the other agent.
///
/// # Errors
///
/// Returns [`ProjectLinkError::Git`] where git cannot be run, and
/// [`ProjectLinkError::Interrupted`] where the run is asked to stop.
fn shares_skills(
    links: &TrackedLinks<'_>,
    link: &Path,
    counterpart: &Path,
) -> Result<bool, ProjectLinkError> {
    let same_path = || {
        path::realpath(link, Path::new("/")).ok()
            == path::realpath(counterpart, Path::new("/")).ok()
    };
    let Ok(mut there) = fs::symlink_metadata(counterpart) else {
        return Ok(same_path());
    };
    if there.is_symlink() {
        if !matches!(links.tracking(counterpart, &there)?, Tracking::Untracked) {
            return Ok(false);
        }
        let Ok(followed) = fs::metadata(counterpart) else {
            return Ok(same_path());
        };
        there = followed;
    }
    Ok(fs::metadata(link).is_ok_and(|here| (here.dev(), here.ino()) == (there.dev(), there.ino())))
}

/// Installs every bundled skill for Claude Code and Codex under `root`, an
/// absolute path, and hands each skill to `placed` as soon as it is written,
/// as v1 reports each: one skill after another, into each agent's directory
/// in turn.
///
/// Each skill replaces whatever its directory held before. Every agent's
/// skills directory is resolved through its links before anything is
/// written, and then created, as the first skill is written into it, so a
/// link to a folder not made yet makes that folder; agent directories that
/// resolve to one place are written once. A failure of `placed` stops the
/// install there.
///
/// # Errors
///
/// Returns [`InstallSkillsError::PrepareDirectory`] when a skills directory
/// cannot be created or resolved, [`InstallSkillsError::WriteSkill`] when a
/// skill cannot be written, and the error of `placed`.
pub fn install<E>(
    root: &Path,
    mut placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<InstallSkillsError>,
{
    let resolved = resolve_targets(root).map_err(InstallSkillsError::PrepareDirectory)?;
    let mut skills: Vec<&Dir<'_>> = SKILLS.dirs().collect();
    skills.sort_by_key(|skill| skill.path());
    for skill in &skills {
        let name = skill.path().display().to_string();
        let mut targets = Vec::new();
        for resolved in &resolved {
            let target = prepare_target(resolved).map_err(InstallSkillsError::PrepareDirectory)?;
            if targets.contains(&target) {
                continue;
            }
            let path = target.join(skill.path());
            if let Err(source) = remove(&path).and_then(|()| write_tree(skill, &target)) {
                return Err(InstallSkillsError::WriteSkill { name, source }.into());
            }
            placed(InstalledSkill {
                name: name.clone(),
                path,
            })?;
            targets.push(target);
        }
    }
    Ok(())
}

/// Links every skill folder of the git checkout `checkout` for Claude Code
/// and Codex under `root`, an absolute path, and hands each link to `placed`
/// as soon as it is made, as [`install`] hands each skill.
///
/// Each link replaces whatever its place held before, so an edit to a skill
/// in the checkout applies with no further install. Every agent's skills
/// directory is resolved before the first link is made, so a link made into
/// one never changes where the other leads, and agent directories that
/// resolve to one place are linked once.
///
/// # Errors
///
/// Returns [`LinkSkillsError::ReadSource`] when `checkout` holds no `.git`
/// or its skills folder cannot be read,
/// [`LinkSkillsError::PrepareDirectory`] when a skills directory cannot be
/// created or resolved, [`LinkSkillsError::LinkSkill`] when a link cannot
/// be created, and the error of `placed`.
pub fn link<E>(
    checkout: &Path,
    root: &Path,
    mut placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<LinkSkillsError>,
{
    let skills = checkout_skills(checkout).map_err(LinkSkillsError::ReadSource)?;
    let resolved = resolve_targets(root).map_err(LinkSkillsError::PrepareDirectory)?;
    for (name, skill) in &skills {
        let mut targets = Vec::new();
        for resolved in &resolved {
            let target = prepare_target(resolved).map_err(LinkSkillsError::PrepareDirectory)?;
            if targets.contains(&target) {
                continue;
            }
            let path = target.join(name);
            let made =
                remove(&path).and_then(|()| unix::fs::symlink(skill, &path).with_path(&path));
            if let Err(source) = made {
                let name = name.clone();
                return Err(LinkSkillsError::LinkSkill { name, source }.into());
            }
            placed(InstalledSkill {
                name: name.clone(),
                path,
            })?;
            targets.push(target);
        }
    }
    Ok(())
}

/// Returns the name and canonical path of each skill folder of the git
/// checkout `checkout`, in name order.
#[expect(
    clippy::disallowed_methods,
    reason = "the installer resolves a folder of its own, which is no wiki path"
)]
fn checkout_skills(checkout: &Path) -> Result<Vec<(String, PathBuf)>, PathError> {
    // A source archive unpacked into an installer's cache holds the skills
    // folder too, and a link into it breaks once the cache is cleaned.
    let git = checkout.join(CHECKOUT_GIT);
    fs::symlink_metadata(&git).with_path(&git)?;
    let source = checkout.join(CHECKOUT_SKILLS);
    let source = fs::canonicalize(&source).with_path(&source)?;
    let mut skills = Vec::new();
    for entry in fs::read_dir(&source).with_path(&source)? {
        let entry = entry.with_path(&source)?;
        let path = entry.path();
        if path.is_dir() {
            skills.push((entry.file_name().to_string_lossy().into_owned(), path));
        }
    }
    skills.sort();
    Ok(skills)
}

/// Returns the skills directory of each agent under the absolute path
/// `root`, resolved through its links, as v1's `Path.resolve` resolves it,
/// each once.
///
/// Every directory is resolved before the install writes anything, as v1
/// resolves both, so what the install places in one agent's directory, such
/// as `--link`'s link, never changes where the other's leads.
fn resolve_targets(root: &Path) -> Result<Vec<PathBuf>, PathError> {
    let mut targets = Vec::new();
    for dir in AGENT_DIRS {
        let path = root.join(dir);
        let resolved = path::realpath(&path, Path::new("/"));
        let resolved = resolved.map_err(io::Error::other).with_path(&path)?;
        if !targets.contains(&resolved) {
            targets.push(resolved);
        }
    }
    Ok(targets)
}

/// Creates the resolved skills directory `resolved` of an agent, and returns
/// its canonical path, so a link to a folder that does not exist yet makes
/// that folder.
#[expect(
    clippy::disallowed_methods,
    reason = "the installer resolves a folder of its own, which is no wiki path"
)]
fn prepare_target(resolved: &Path) -> Result<PathBuf, PathError> {
    fs::create_dir_all(resolved).with_path(resolved)?;
    fs::canonicalize(resolved).with_path(resolved)
}

/// Removes what `path` holds: a directory tree, a file or a link.
fn remove(path: &Path) -> Result<(), PathError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path).with_path(path),
        Ok(_) => fs::remove_file(path).with_path(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_path(path),
    }
}

/// Writes the embedded directory `dir`, with everything in it, under `root`,
/// each file and directory under the mode a package installs it with, as v1
/// copies its package's skill with the modes it has there, whatever the
/// umask.
#[expect(
    clippy::disallowed_methods,
    reason = "the installer writes each file of a skill into a folder it has just made, as v1 copies the tree"
)]
fn write_tree(dir: &Dir<'_>, root: &Path) -> Result<(), PathError> {
    let path = root.join(dir.path());
    fs::create_dir(&path).with_path(&path)?;
    for entry in dir.entries() {
        match entry {
            DirEntry::Dir(child) => write_tree(child, root)?,
            DirEntry::File(file) => {
                let path = root.join(file.path());
                fs::write(&path, file.contents()).with_path(&path)?;
                fs::set_permissions(&path, Permissions::from_mode(FILE_MODE)).with_path(&path)?;
            }
        }
    }
    fs::set_permissions(&path, Permissions::from_mode(DIR_MODE)).with_path(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that an interrupt from git becomes the check's own, and that
    /// any other failure of the run of git keeps its own variant.
    #[test]
    fn an_interrupt_from_git_is_the_project_checks_own() {
        assert!(matches!(
            ProjectLinkError::from(RunChildError::Interrupted(Interrupted)),
            ProjectLinkError::Interrupted(_)
        ));
        let broken = RunChildError::Io(io::Error::other("broken pipe"));
        assert!(matches!(
            ProjectLinkError::from(broken),
            ProjectLinkError::Git(_)
        ));
    }
}
