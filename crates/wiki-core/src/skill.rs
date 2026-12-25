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
use crate::context::from_interruptible;
use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;
use crate::tracked::TrackedLinks;
use crate::tracked::Tracking;

/// The skills folder of the repository, embedded at build time.
static SKILLS: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../wiki/skills");

/// The development checkout, empty for a build with no checkout to link.
pub const CHECKOUT_DIR: &str = env!("SKILL_CHECKOUT_DIR");

/// The file that identifies a skill in a checkout or in the package.
const SKILL_FILE: &str = "SKILL.md";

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
    /// A cleanup failure after the replacement was installed.
    pub warning: Option<String>,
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
    /// A packaged build cannot link a directory on the builder's machine.
    #[error(
        "this binary has no development checkout. Run `wiki install` without `--link` to copy the skill."
    )]
    NoCheckout,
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

from_interruptible!(ProjectLinkError, RunChildError, Git);

/// The directories the agents will read and the paths needed to reach them.
#[derive(Debug)]
pub struct Destinations {
    targets: Vec<PathBuf>,
    required: Vec<PathBuf>,
}

impl Destinations {
    /// Resolve the user's own links, including links in a dotfiles repository.
    ///
    /// # Errors
    ///
    /// Returns [`PathError`] for an invalid directory.
    pub fn home(root: &Path) -> Result<Self, PathError> {
        Self::resolve(root, Vec::new(), |_, _| Ok(()))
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
        let mut required = Vec::new();
        if let Some(logical) = logical {
            resolve(logical, &mut required, |path, metadata| {
                check_link(links, path, metadata, None)
            })?;
        }
        let root = std::path::absolute(root).with_path(root)?;
        let [claude, codex] = AGENT_DIRS.map(|dir| root.join(dir));
        Self::resolve(&root, required, |path, metadata| {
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
    copy_skills(destinations, Path::new(CHECKOUT_DIR), placed)
}

/// Copy the embedded skills, protecting the build checkout when present.
fn copy_skills<E>(
    destinations: &Destinations,
    checkout: &Path,
    mut placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<InstallSkillsError>,
{
    let mut skills: Vec<&Dir<'_>> = SKILLS
        .dirs()
        .filter(|dir| dir.get_file(dir.path().join(SKILL_FILE)).is_some())
        .collect();
    skills.sort_by_key(|skill| skill.path());
    let source = if checkout.as_os_str().is_empty() {
        None
    } else {
        build_source(&checkout.join(CHECKOUT_SKILLS))
            .map_err(InstallSkillsError::PrepareDirectory)?
    };
    let targets = prepare_targets(
        destinations,
        source.as_ref(),
        skills.iter().map(|skill| skill.path()),
    )
    .map_err(InstallSkillsError::PrepareDirectory)?;
    for skill in &skills {
        let name = skill.path().display().to_string();
        for (target, checked) in &targets {
            let path = target.join(skill.path());
            let warning =
                replace(&path, checked, |next| write_tree(skill, next)).map_err(|source| {
                    InstallSkillsError::WriteSkill {
                        name: name.clone(),
                        source,
                    }
                })?;
            placed(InstalledSkill {
                name: name.clone(),
                path,
                warning,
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
/// Returns [`LinkSkillsError::NoCheckout`] for a build without a checkout,
/// [`LinkSkillsError::ReadSource`] when `checkout` holds no `.git`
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
    if checkout.as_os_str().is_empty() {
        return Err(LinkSkillsError::NoCheckout.into());
    }
    let source = checkout_source(checkout).map_err(LinkSkillsError::ReadSource)?;
    let targets = prepare_targets(
        destinations,
        Some(&source),
        source.skills.iter().map(|(name, _)| Path::new(name)),
    )
    .map_err(LinkSkillsError::PrepareDirectory)?;
    for (name, skill) in &source.skills {
        for (target, checked) in &targets {
            let path = target.join(name);
            let warning = replace(&path, checked, |next| {
                unix::fs::symlink(skill, next).with_path(next)
            })
            .map_err(|source| LinkSkillsError::LinkSkill {
                name: name.clone(),
                source,
            })?;
            placed(InstalledSkill {
                name: name.clone(),
                path,
                warning,
            })?;
        }
    }
    Ok(())
}

/// A binary can outlive its build directory or come from a private
/// build machine. A visible checkout still needs protection,
/// even if a link to its skills or package directory has gone stale.
fn build_source(source: &Path) -> Result<Option<Source>, PathError> {
    // If we cannot even reach the package entry, an install cannot
    // replace it. Fail on errors inside a reachable package.
    if let Some(package) = source.parent()
        && fs::symlink_metadata(package)
            .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
    {
        return Ok(None);
    }
    match fs::symlink_metadata(source) {
        Ok(_) => source_skills(source).map(Some),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && !source.parent().is_some_and(Path::is_symlink) =>
        {
            Ok(None)
        }
        Err(error) => Err(error).with_path(source),
    }
}

/// Returns the skills of the git checkout.
fn checkout_source(checkout: &Path) -> Result<Source, PathError> {
    // A source archive unpacked into an installer's cache holds the skills
    // folder too, and a link into it breaks once the cache is cleaned.
    let git = checkout.join(CHECKOUT_GIT);
    fs::symlink_metadata(&git).with_path(&git)?;
    source_skills(&checkout.join(CHECKOUT_SKILLS))
}

/// Keep the links and directories on the way to the physical source too.
struct Source {
    path: PathBuf,
    required: Vec<PathBuf>,
    skills: Vec<(String, PathBuf)>,
}

/// List the source skills in name order before either install mode writes
/// anything. A link could point to the only copy in an agent's directory.
fn source_skills(source: &Path) -> Result<Source, PathError> {
    let mut required = Vec::new();
    let path = resolve(source, &mut required, |_, _| Ok::<(), PathError>(()))?;
    let mut skills = Vec::new();
    for entry in fs::read_dir(&path).with_path(&path)? {
        let entry = entry.with_path(&path)?;
        let path = entry.path();
        let kind = entry.file_type().with_path(&path)?;
        if kind.is_symlink() {
            return Err(io::Error::other("the source skill is a symbolic link")).with_path(&path);
        }
        if kind.is_dir() && check_skill(&path)? {
            let Ok(name) = entry.file_name().into_string() else {
                return Err(io::Error::other("the source skill name is not valid UTF-8"))
                    .with_path(&path);
            };
            skills.push((name, path));
        }
    }
    skills.sort();
    Ok(Source {
        path,
        required,
        skills,
    })
}

/// Check every descendant for links. Only a regular SKILL.md at the root
/// of the skill identifies a folder to install.
fn check_skill(skill: &Path) -> Result<bool, PathError> {
    let mut pending = vec![skill.to_path_buf()];
    let mut found = false;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).with_path(&dir)? {
            let entry = entry.with_path(&dir)?;
            let path = entry.path();
            let kind = entry.file_type().with_path(&path)?;
            if kind.is_symlink() {
                return Err(io::Error::other(
                    "the source skill contains a symbolic link",
                ))
                .with_path(&path);
            }
            if kind.is_dir() {
                pending.push(path);
            } else if dir == skill && entry.file_name() == SKILL_FILE && kind.is_file() {
                found = true;
            }
        }
    }
    Ok(found)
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
    source: Option<&Source>,
    names: impl Iterator<Item = &'a Path> + Clone,
) -> Result<Vec<(PathBuf, fs::Metadata)>, PathError> {
    check_targets(
        &destinations.targets,
        &destinations.required,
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
        check_targets(&targets, &destinations.required, source, names)?;
    }
    // A directory can be replaced under the same name between placements.
    targets
        .into_iter()
        .map(|path| {
            let checked = fs::metadata(&path).with_path(&path)?;
            Ok((path, checked))
        })
        .collect()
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
    required: &[PathBuf],
    source: Option<&Source>,
    names: impl Iterator<Item = &'a Path>,
) -> Result<(), PathError> {
    // Even with no skills to install, creating a destination here would
    // add a directory to the source.
    if let Some(source) = source
        && let Some(target) = targets.iter().find(|dir| contains(&source.path, dir))
    {
        return Err(io::Error::other(
            "installing here would overwrite the source skills",
        ))
        .with_path(target);
    }
    for name in names {
        for target in targets {
            let path = target.join(name);
            if source.is_some_and(|source| {
                contains(&path, &source.path)
                    || source.required.iter().any(|part| contains(&path, part))
            }) {
                return Err(io::Error::other(
                    "installing here would overwrite the source skills",
                ))
                .with_path(&path);
            }
            if targets
                .iter()
                .chain(required)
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
    let mut links = 0;
    'walk: loop {
        let mut resolved = PathBuf::new();
        let mut parts = rest.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                fs::metadata(resolved.join("..")).map_err(failed)?;
                // This directory must survive even though it is absent
                // from the resolved path.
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

/// Prepare the whole skill beside its destination. A nonempty directory
/// must move aside before the rename, so keep it until the new entry lands.
fn replace(
    path: &Path,
    checked: &fs::Metadata,
    prepare: impl FnOnce(&Path) -> Result<(), PathError>,
) -> Result<Option<String>, PathError> {
    let parent = path.parent().expect("a skill has a parent directory");
    let current = fs::symlink_metadata(parent).with_path(parent)?;
    if !current.is_dir() || (current.dev(), current.ino()) != (checked.dev(), checked.ino()) {
        return Err(io::Error::other(
            "the skills directory changed during installation",
        ))
        .with_path(parent);
    }
    let staged = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .with_path(parent)?;
    let next = staged.path().join("new");
    let old = staged.path().join("old");
    prepare(&next)?;
    let saved = match fs::rename(path, &old) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error).with_path(path),
    };
    if let Err(error) = fs::rename(&next, path) {
        if saved && let Err(restore) = fs::rename(&old, path) {
            // Leave the previous install at the reported path for recovery.
            let _ = staged.keep();
            return Err(restore).with_path(&old);
        }
        return Err(error).with_path(path);
    }
    // Cleanup can leave only part of an old tree. Never put it back.
    let folder = staged.path().to_path_buf();
    Ok(staged.close().err().map(|error| {
        format!(
            "Could not clean up {} after installing {} ({}).",
            path::diagnostic(&folder),
            path::diagnostic(path),
            path::diagnostic(&error.to_string())
        )
    }))
}

/// Writes the embedded directory `dir`, with everything in it, at `path`,
/// each file and directory under the mode a package installs it with, as v1
/// copies its package's skill with the modes it has there, whatever the
/// umask.
#[expect(
    clippy::disallowed_methods,
    reason = "the installer writes only into folders it has just created"
)]
fn write_tree(dir: &Dir<'_>, path: &Path) -> Result<(), PathError> {
    fs::create_dir(path).with_path(path)?;
    for entry in dir.entries() {
        let path = path.join(
            entry
                .path()
                .file_name()
                .expect("an embedded entry has a name"),
        );
        match entry {
            DirEntry::Dir(child) => write_tree(child, &path)?,
            DirEntry::File(file) => {
                fs::write(&path, file.contents()).with_path(&path)?;
                fs::set_permissions(&path, Permissions::from_mode(FILE_MODE)).with_path(&path)?;
            }
        }
    }
    fs::set_permissions(path, Permissions::from_mode(DIR_MODE)).with_path(path)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use test_case::test_case;

    use super::*;

    /// Substitute a disposable build checkout.
    fn copy(checkout: &Path, destinations: &Destinations) -> Result<(), InstallSkillsError> {
        copy_skills(destinations, checkout, |_| Ok(()))
    }

    #[derive(Clone, Copy)]
    enum Checkout {
        Packaged,
        Removed,
        Inaccessible,
    }

    /// An unavailable build checkout prevents linking but still allows
    /// installation from the bundled files.
    #[test_case(Checkout::Packaged ; "packaged binary")]
    #[test_case(Checkout::Removed ; "removed checkout")]
    #[test_case(Checkout::Inaccessible ; "private home")]
    fn an_unavailable_checkout_still_allows_a_copy(source: Checkout) -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let builder = tempfile::tempdir()?;
        let permissions = fs::metadata(builder.path())?.permissions();
        let checkout = match source {
            Checkout::Packaged => PathBuf::new(),
            Checkout::Removed => builder.path().join("checkout"),
            Checkout::Inaccessible => {
                fs::set_permissions(builder.path(), Permissions::from_mode(0o000))?;
                builder.path().join("checkout")
            }
        };
        let destinations = Destinations::home(root.path())?;
        let linked = link::<LinkSkillsError>(&checkout, &destinations, |_| Ok(()));
        if matches!(source, Checkout::Packaged) {
            assert!(matches!(linked, Err(LinkSkillsError::NoCheckout)));
        } else {
            // Privileged callers see the missing checkout even in a private directory.
            let cause = fs::metadata(&checkout).expect_err("unavailable checkout");
            assert!(
                matches!(linked, Err(LinkSkillsError::ReadSource(error)) if error.source.kind() == cause.kind())
            );
        }
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
        let result = copy(&checkout, &destinations);
        fs::set_permissions(builder.path(), permissions)?;
        result?;
        for agent in [".claude/skills/wiki", ".agents/skills/wiki"] {
            let installed = root.path().join(agent);
            assert!(!installed.is_symlink());
            assert!(installed.join("SKILL.md").is_file());
        }
        Ok(())
    }

    /// Checks that copying cannot remove a stale link on the route to the source.
    #[test_case("wiki" ; "package")]
    #[test_case("wiki/skills" ; "skills")]
    fn a_dangling_source_link_survives_a_copy(part: &str) -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let checkout = root.path().join("checkout");
        let alias = checkout.join(part);
        fs::create_dir_all(alias.parent().expect("the source is in the checkout"))?;
        unix::fs::symlink("missing", &alias)?;
        fs::create_dir(root.path().join(".agents"))?;
        unix::fs::symlink(&checkout, root.path().join(".agents/skills"))?;

        let destinations = Destinations::home(root.path())?;
        assert!(matches!(
            copy(&checkout, &destinations),
            Err(InstallSkillsError::PrepareDirectory(_))
        ));
        assert_eq!(fs::read_link(alias)?, Path::new("missing"));
        assert!(!root.path().join(".claude").exists());
        Ok(())
    }

    /// Checks that neither install mode can replace a draft referenced by a source link.
    #[test_case("wiki" ; "whole skill")]
    #[test_case("wiki/SKILL.md" ; "file")]
    #[test_case("wiki/references/draft.md" ; "nested file")]
    fn a_link_in_the_checkout_protects_the_only_copy(name: &str) -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let checkout = root.path().join("checkout");
        fs::create_dir_all(checkout.join(".git"))?;
        let alias = checkout.join("wiki/skills").join(name);
        fs::create_dir_all(alias.parent().expect("the source link is in the checkout"))?;
        let installed = root.path().join(".agents/skills/wiki");
        fs::create_dir_all(&installed)?;
        let draft = installed.join("SKILL.md");
        fs::File::create(&draft)?.write_all(b"unpublished")?;
        unix::fs::symlink(if name == "wiki" { &installed } else { &draft }, &alias)?;

        let destinations = Destinations::home(root.path())?;
        assert!(matches!(
            copy(&checkout, &destinations),
            Err(InstallSkillsError::PrepareDirectory(_))
        ));
        let linked = link::<LinkSkillsError>(&checkout, &destinations, |_| Ok(()));
        assert!(matches!(linked, Err(LinkSkillsError::ReadSource(_))));
        assert!(!root.path().join(".claude").exists());
        assert!(alias.is_symlink());
        assert_eq!(fs::read(draft)?, b"unpublished");
        Ok(())
    }

    /// Checks that losing the staged link leaves the previous skill in place.
    #[test]
    fn a_failed_replacement_restores_the_installed_skill() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let installed = root.path().join("wiki");
        fs::create_dir(&installed)?;
        let draft = installed.join("SKILL.md");
        fs::File::create(&draft)?.write_all(b"unpublished")?;

        let checked = fs::metadata(root.path())?;
        let error =
            replace(&installed, &checked, |_| Ok(())).expect_err("the staged link disappeared");
        assert_eq!(error.path, installed);
        assert_eq!(error.source.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read(draft)?, b"unpublished");
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    /// Checks that a lossy conversion of a source name cannot select another skill.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_invalid_skill_name_preserves_the_other_draft() -> anyhow::Result<()> {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt as _;

        let root = tempfile::tempdir()?;
        let checkout = root.path().join("checkout");
        let source = checkout
            .join("wiki/skills")
            .join(OsStr::from_bytes(b"draft-\xff"));
        fs::create_dir_all(&source)?;
        fs::File::create(source.join("SKILL.md"))?;
        fs::create_dir(checkout.join(".git"))?;
        let installed = root.path().join(".agents/skills/draft-\u{fffd}");
        fs::create_dir_all(&installed)?;
        let draft = installed.join("SKILL.md");
        fs::File::create(&draft)?.write_all(b"unpublished")?;

        let destinations = Destinations::home(root.path())?;
        assert!(matches!(
            copy(&checkout, &destinations),
            Err(InstallSkillsError::PrepareDirectory(_))
        ));
        let linked = link::<LinkSkillsError>(&checkout, &destinations, |_| Ok(()));
        assert!(matches!(linked, Err(LinkSkillsError::ReadSource(_))));
        assert!(!root.path().join(".claude").exists());
        assert_eq!(fs::read(draft)?, b"unpublished");
        Ok(())
    }

    /// Checks that a destination cannot remove a checkout or add a skill to it.
    #[test_case("wiki/skills", false ; "source skills after a branch change")]
    #[test_case("wiki/skills/wiki/subfolder", false ; "inside a source skill")]
    #[test_case("wiki/skills/personal", false ; "a new source skill")]
    #[test_case("", false ; "the whole source package")]
    #[test_case("", true ; "the link to the source package")]
    fn both_modes_protect_the_checkout(target: &str, alias: bool) -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let checkout = root.path().join("checkout");
        fs::create_dir_all(checkout.join(".git"))?;
        let package = checkout.join("wiki");
        if alias {
            unix::fs::symlink(root.path().join("package"), &package)?;
            fs::create_dir(root.path().join("package"))?;
        }
        let skills = package.join("skills");
        fs::create_dir_all(skills.join("wiki"))?;
        fs::File::create(skills.join("wiki/SKILL.md"))?.write_all(b"local edits")?;
        fs::create_dir(root.path().join(".agents"))?;
        unix::fs::symlink(checkout.join(target), root.path().join(".agents/skills"))?;

        let destinations = Destinations::home(root.path())?;
        assert!(matches!(
            copy(&checkout, &destinations),
            Err(InstallSkillsError::PrepareDirectory(_))
        ));
        let linked = link::<LinkSkillsError>(&checkout, &destinations, |_| Ok(()));
        assert!(matches!(linked, Err(LinkSkillsError::PrepareDirectory(_))));
        assert!(!root.path().join(".claude").exists());
        assert!(!skills.join("personal").exists());
        assert!(!skills.join("wiki/subfolder").exists());
        assert_eq!(package.is_symlink(), alias);
        assert_eq!(fs::read(skills.join("wiki/SKILL.md"))?, b"local edits");
        Ok(())
    }
}
