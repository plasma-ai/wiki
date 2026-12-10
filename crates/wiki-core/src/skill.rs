//! The agent skills bundled with the binary, and their installation.

use std::fs;
use std::fs::Permissions;
use std::io;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use include_dir::Dir;
use include_dir::DirEntry;
use include_dir::include_dir;

use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;

/// The skills folder of the repository, embedded at build time.
static SKILLS: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../wiki/skills");

/// The skills folder of the clone this crate was built in.
///
/// The folder exists only on the machine that built the crate, and only while
/// the clone does. It is the source [`link`] is given in a development build.
pub const SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../wiki/skills");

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
    /// The source folder could not be read, as when no clone holds it.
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

/// Installs every bundled skill for Claude Code and Codex under `root`, and
/// hands each skill to `placed` as soon as it is written, as v1 reports
/// each: one skill after another, into each agent's directory in turn.
///
/// Each skill replaces whatever its directory held before. An agent's skills
/// directory is created as the first skill is written into it, and agent
/// directories that resolve to one place, through a symlink, are written
/// once. A failure of `placed` stops the install there.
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
    let mut skills: Vec<&Dir<'_>> = SKILLS.dirs().collect();
    skills.sort_by_key(|skill| skill.path());
    for skill in &skills {
        let name = skill.path().display().to_string();
        let mut targets = Vec::new();
        for dir in AGENT_DIRS {
            let target = prepare_target(root, dir).map_err(InstallSkillsError::PrepareDirectory)?;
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

/// Links every skill folder under `source` for Claude Code and Codex under
/// `root`, and hands each link to `placed` as soon as it is made, as
/// [`install`] hands each skill.
///
/// Each link replaces whatever its place held before, so an edit to a skill
/// under `source` applies with no further install. Agent directories that
/// resolve to one place are linked once.
///
/// # Errors
///
/// Returns [`LinkSkillsError::ReadSource`] when `source` cannot be read,
/// [`LinkSkillsError::PrepareDirectory`] when a skills directory cannot be
/// created or resolved, [`LinkSkillsError::LinkSkill`] when a link cannot
/// be created, and the error of `placed`.
pub fn link<E>(
    source: &Path,
    root: &Path,
    mut placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<LinkSkillsError>,
{
    let skills = source_skills(source).map_err(LinkSkillsError::ReadSource)?;
    for (name, skill) in &skills {
        let mut targets = Vec::new();
        for dir in AGENT_DIRS {
            let target = prepare_target(root, dir).map_err(LinkSkillsError::PrepareDirectory)?;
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

/// Returns the name and canonical path of each skill folder under `source`,
/// in name order.
#[expect(
    clippy::disallowed_methods,
    reason = "the installer resolves a folder of its own, which is no wiki path"
)]
fn source_skills(source: &Path) -> Result<Vec<(String, PathBuf)>, PathError> {
    let source = fs::canonicalize(source).with_path(source)?;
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

/// Creates the skills directory `dir` of an agent under `root`, and returns
/// its canonical path.
#[expect(
    clippy::disallowed_methods,
    reason = "the installer resolves a folder of its own, which is no wiki path"
)]
fn prepare_target(root: &Path, dir: &str) -> Result<PathBuf, PathError> {
    let path = root.join(dir);
    fs::create_dir_all(&path).with_path(&path)?;
    fs::canonicalize(&path).with_path(&path)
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
