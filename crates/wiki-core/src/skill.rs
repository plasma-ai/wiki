//! The agent skills bundled with the binary, and their installation.

use std::fs;
use std::fs::Permissions;
use std::io;
use std::os::unix;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Component;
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

/// A project skill path that cannot be resolved or followed safely.
#[derive(Debug, thiserror::Error)]
pub enum ProjectLinkError {
    /// A path cannot be resolved to a directory.
    #[error("cannot prepare the skills directory")]
    PrepareDirectory(#[from] PathError),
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
        path::diagnostic(.path)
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
        path::diagnostic(.path)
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

/// The directories the agents will read, and the links needed to reach them.
#[derive(Debug)]
pub struct Destinations {
    targets: Vec<PathBuf>,
    links: Vec<PathBuf>,
}

impl Destinations {
    /// Resolve the user's own links, including links in a dotfiles repository.
    ///
    /// # Errors
    ///
    /// Returns [`PathError`] for an invalid directory.
    pub fn home(root: &Path) -> Result<Self, PathError> {
        Self::resolve(root, |_, _| Ok(()))
    }

    /// Check each link on the shell's route into a project and on the way to
    /// both skills folders. The two agents may share a folder because the
    /// installer checks both routes.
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
        if let Some(logical) = logical {
            resolve(logical, |path, metadata| {
                check_link(links, path, metadata, None)
            })?;
        }
        let root = std::path::absolute(root).with_path(root)?;
        let [claude, codex] = AGENT_DIRS.map(|dir| root.join(dir));
        Self::resolve(&root, |path, metadata| {
            if (path == claude && shares_skills(links, path, &codex)?)
                || (path == codex && shares_skills(links, path, &claude)?)
            {
                return Ok(());
            }
            check_link(links, path, metadata, Some(&root))
        })
    }

    fn resolve<E: From<PathError>>(
        root: &Path,
        mut check: impl FnMut(&Path, &fs::Metadata) -> Result<(), E>,
    ) -> Result<Self, E> {
        let mut targets = Vec::new();
        let mut links = Vec::new();
        for dir in AGENT_DIRS {
            let target = resolve(&root.join(dir), |path, metadata| {
                check(path, metadata)?;
                links.push(path.to_path_buf());
                Ok::<(), E>(())
            })?;
            targets.push(target);
        }
        Ok(Self { targets, links })
    }
}

/// Keep the shell's route absolute. Name an agent's link relative to
/// the project unless the link itself is outside the project.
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

/// Installs every bundled skill for Claude Code and Codex at `destinations`,
/// and hands each skill to `placed` as soon as it is written,
/// as v1 reports each: one skill after another, into each agent's directory
/// in turn.
///
/// Each skill replaces whatever its directory held before. Every agent's
/// skills directory is checked before either skill is replaced. Missing
/// folders are created where their links lead, and a folder the agents
/// share is written once. A failure of `placed` stops the install there.
///
/// # Errors
///
/// Returns [`InstallSkillsError::PrepareDirectory`] when a skills directory
/// cannot be created or resolved or a source skill is a symlink,
/// [`InstallSkillsError::WriteSkill`] when a skill cannot be written, and the
/// error of `placed`.
pub fn install<E>(
    destinations: &Destinations,
    placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<InstallSkillsError>,
{
    // An installed binary may have no source tree on this machine.
    #[expect(
        clippy::disallowed_methods,
        reason = "compare the physical source and destination"
    )]
    let source = fs::canonicalize(SOURCE_DIR).ok();
    copy_skills(destinations, source.as_deref(), placed)
}

/// Copy the embedded skills, protecting the build checkout when present.
fn copy_skills<E>(
    destinations: &Destinations,
    source: Option<&Path>,
    mut placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<InstallSkillsError>,
{
    let mut skills: Vec<&Dir<'_>> = SKILLS.dirs().collect();
    skills.sort_by_key(|skill| skill.path());
    if let Some(source) = source {
        source_skills(source).map_err(InstallSkillsError::PrepareDirectory)?;
    }
    let targets = prepare_targets(
        destinations,
        source,
        skills.iter().map(|skill| skill.path()),
    )
    .map_err(InstallSkillsError::PrepareDirectory)?;
    for skill in &skills {
        let name = skill.path().display().to_string();
        for target in &targets {
            let path = target.join(skill.path());
            if let Err(source) = remove(&path).and_then(|()| write_tree(skill, target)) {
                return Err(InstallSkillsError::WriteSkill { name, source }.into());
            }
            placed(InstalledSkill {
                name: name.clone(),
                path,
            })?;
        }
    }
    Ok(())
}

/// Links every skill folder of the git checkout `checkout` for Claude Code
/// and Codex at `destinations`, and hands each link to `placed`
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
    destinations: &Destinations,
    mut placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<LinkSkillsError>,
{
    let source = checkout_source(checkout).map_err(LinkSkillsError::ReadSource)?;
    let skills = source_skills(&source).map_err(LinkSkillsError::ReadSource)?;
    let targets = prepare_targets(
        destinations,
        Some(&source),
        skills.iter().map(|(name, _)| Path::new(name)),
    )
    .map_err(LinkSkillsError::PrepareDirectory)?;
    for (name, skill) in &skills {
        for target in &targets {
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
        }
    }
    Ok(())
}

/// Returns the canonical skills folder of the git checkout.
#[expect(
    clippy::disallowed_methods,
    reason = "the installer resolves a folder of its own, which is no wiki path"
)]
fn checkout_source(checkout: &Path) -> Result<PathBuf, PathError> {
    // A source archive unpacked into an installer's cache holds the skills
    // folder too, and a link into it breaks once the cache is cleaned.
    let git = checkout.join(CHECKOUT_GIT);
    fs::symlink_metadata(&git).with_path(&git)?;
    let source = checkout.join(CHECKOUT_SKILLS);
    fs::canonicalize(&source).with_path(&source)
}

/// List the source skills in name order before either install mode writes
/// anything. A link could point to the only copy in an agent's directory.
fn source_skills(source: &Path) -> Result<Vec<(String, PathBuf)>, PathError> {
    let mut skills = Vec::new();
    for entry in fs::read_dir(source).with_path(source)? {
        let entry = entry.with_path(source)?;
        let path = entry.path();
        let kind = entry.file_type().with_path(&path)?;
        if kind.is_symlink() {
            return Err(io::Error::other("the source skill is a symbolic link")).with_path(&path);
        }
        if kind.is_dir() {
            skills.push((entry.file_name().to_string_lossy().into_owned(), path));
        }
    }
    skills.sort();
    Ok(skills)
}

/// Reject existing overlaps before creating folders. Once both folders
/// exist, the filesystem can also tell us whether a new `WIKI` directory
/// is the `wiki` we would replace on a case-insensitive volume.
#[expect(
    clippy::disallowed_methods,
    reason = "compare the directories the filesystem created"
)]
fn prepare_targets<'a>(
    destinations: &Destinations,
    source: Option<&Path>,
    names: impl Iterator<Item = &'a Path> + Clone,
) -> Result<Vec<PathBuf>, PathError> {
    check_targets(
        &destinations.targets,
        &destinations.links,
        source,
        names.clone(),
    )?;
    let mut targets = Vec::new();
    let mut created = false;
    for path in &destinations.targets {
        if !path.try_exists().with_path(path)? {
            fs::create_dir_all(path).with_path(path)?;
            created = true;
        }
        // Deduplicate here, once both aliases can be resolved on disk.
        let target = fs::canonicalize(path).with_path(path)?;
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    if created {
        check_targets(&targets, &destinations.links, source, names)?;
    }
    Ok(targets)
}

/// Check the identity of existing entries too. A case-insensitive
/// filesystem can find the same directory under different spellings.
/// Never follow the leaf link that the installer itself will replace.
fn contains(parent: &Path, child: &Path) -> bool {
    if child.starts_with(parent) {
        return true;
    }
    let Ok(parent) = fs::symlink_metadata(parent) else {
        return false;
    };
    child.ancestors().any(|path| {
        fs::symlink_metadata(path)
            .is_ok_and(|entry| (entry.dev(), entry.ino()) == (parent.dev(), parent.ino()))
    })
}

/// Replacing one skill must never remove the source or the other agent's destination.
fn check_targets<'a>(
    targets: &[PathBuf],
    links: &[PathBuf],
    source: Option<&Path>,
    names: impl Iterator<Item = &'a Path>,
) -> Result<(), PathError> {
    for name in names {
        for target in targets {
            let path = target.join(name);
            if source.is_some_and(|source| contains(source, target) || contains(&path, source)) {
                return Err(io::Error::other(
                    "installing here would overwrite the source skills",
                ))
                .with_path(&path);
            }
            if targets
                .iter()
                .chain(links)
                .any(|other| contains(&path, other))
            {
                return Err(io::Error::other(
                    "installing here would overwrite an agent's skills directory",
                ))
                .with_path(&path);
            }
        }
    }
    Ok(())
}

/// Follow links one at a time so a project can check each hop. A missing
/// suffix can be created, but a missing component before `..` would leave
/// the original path broken even after the destination was created.
#[expect(
    clippy::disallowed_methods,
    reason = "compare physical directories even on case-insensitive volumes"
)]
fn resolve<E: From<PathError>>(
    path: &Path,
    mut check: impl FnMut(&Path, &fs::Metadata) -> Result<(), E>,
) -> Result<PathBuf, E> {
    let failed = |source| {
        E::from(PathError {
            path: path.to_path_buf(),
            source,
        })
    };
    let mut rest = std::path::absolute(path).map_err(failed)?;
    let mut links = 0;
    'walk: loop {
        let mut resolved = PathBuf::new();
        let mut parts = rest.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                fs::metadata(resolved.join("..")).map_err(failed)?;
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
            // Linux follows at most 40 links per lookup, including a loop.
            links += 1;
            if links > 40 {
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
    reason = "the installer writes only into folders it has just created"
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

    /// A wheel can install without its build tree. If a checkout then links
    /// back to that installation, copying again must preserve local edits.
    #[test]
    fn a_copy_protects_a_skill_linked_from_a_checkout() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let destinations = Destinations::home(home.path())?;
        let placed = |_: InstalledSkill| Ok::<(), InstallSkillsError>(());
        copy_skills(&destinations, None, placed)?;
        let installed = home.path().join(".agents/skills/wiki");
        assert!(installed.join("SKILL.md").is_file());
        fs::File::create(installed.join("draft.md"))?;

        let source = tempfile::tempdir()?;
        unix::fs::symlink(&installed, source.path().join("wiki"))?;
        assert!(matches!(
            copy_skills(&destinations, Some(source.path()), placed),
            Err(InstallSkillsError::PrepareDirectory(_))
        ));
        assert!(installed.join("draft.md").is_file());
        Ok(())
    }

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
