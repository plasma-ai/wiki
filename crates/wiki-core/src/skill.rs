//! Installation of bundled skills and links to a development checkout.
//!
//! Both modes check every destination before replacing a skill. Each
//! replacement is reported immediately. If a write or report fails,
//! earlier installations remain in place.

use std::fs;
use std::fs::Permissions;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::path;

use crate::filesystem::FileId;
use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;
use crate::skill::source::Checkout;
use crate::skill::source::Skill;

mod paths;
mod source;

pub use crate::skill::paths::Destinations;
pub use crate::skill::paths::ProjectLinkError;

/// The development checkout, empty for a build with no checkout to link.
pub const CHECKOUT_DIR: &str = env!("SKILL_CHECKOUT_DIR");

/// Keeps the replacement and backup private during installation.
const STAGING_MODE: u32 = 0o700;

/// A skill copied or linked into an agent's skills directory.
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
    /// The source is not a Git checkout or its skills cannot be read safely.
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

/// Copies the bundled skills into the agents' directories.
///
/// Missing directories are created where their links lead. Skills are
/// installed in name order, once per distinct destination. Each copy
/// replaces the entire previous skill, including a symlink at that name.
/// The caller receives each completed copy through `placed`.
///
/// # Errors
///
/// Returns [`InstallSkillsError::PrepareDirectory`] if a destination cannot
/// be prepared safely or a source skill contains a symlink, and
/// [`InstallSkillsError::WriteSkill`] if a copy fails. An error from
/// `placed` stops the install immediately.
pub fn install<E>(
    destinations: &Destinations,
    placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<InstallSkillsError>,
{
    copy_skills(destinations, Path::new(CHECKOUT_DIR), placed)
}

fn copy_skills<E>(
    destinations: &Destinations,
    checkout: &Path,
    placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<InstallSkillsError>,
{
    let skills = Skill::bundled();
    let checkout = Checkout::for_copy(checkout).map_err(InstallSkillsError::PrepareDirectory)?;
    let targets = prepare_targets(destinations, checkout.as_ref(), &skills)
        .map_err(InstallSkillsError::PrepareDirectory)?;
    place(&skills, &targets, placed, |name, source| {
        InstallSkillsError::WriteSkill { name, source }.into()
    })
}

/// Links skills from a Git checkout so edits take effect immediately.
///
/// As with [`install`], each link replaces the previous skill and `placed`
/// receives each completed installation in skill and destination order.
///
/// # Errors
///
/// Returns [`LinkSkillsError::NoCheckout`] for a build without a checkout,
/// [`LinkSkillsError::ReadSource`] if `checkout` has no `.git` entry or its
/// skills cannot be read safely, [`LinkSkillsError::PrepareDirectory`] if
/// a destination cannot be prepared safely, and [`LinkSkillsError::LinkSkill`]
/// if a link fails. An error from `placed` stops the install immediately.
pub fn link<E>(
    checkout: &Path,
    destinations: &Destinations,
    placed: impl FnMut(InstalledSkill) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<LinkSkillsError>,
{
    if checkout.as_os_str().is_empty() {
        return Err(LinkSkillsError::NoCheckout.into());
    }
    let checkout = Checkout::for_link(checkout).map_err(LinkSkillsError::ReadSource)?;
    let targets = prepare_targets(destinations, Some(&checkout), &checkout.skills)
        .map_err(LinkSkillsError::PrepareDirectory)?;
    place(&checkout.skills, &targets, placed, |name, source| {
        LinkSkillsError::LinkSkill { name, source }.into()
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "compare the directories the filesystem created"
)]
fn prepare_targets(
    destinations: &Destinations,
    checkout: Option<&Checkout>,
    skills: &[Skill],
) -> Result<Vec<Target>, PathError> {
    check_targets(
        &destinations.targets,
        &destinations.required,
        checkout,
        skills,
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
    // Only the filesystem can tell us whether a new `WIKI` directory
    // is the `wiki` we would replace on a case-insensitive volume.
    if created {
        check_targets(&targets, &destinations.required, checkout, skills)?;
    }
    targets.into_iter().map(Target::new).collect()
}

/// Replacing a skill must leave the source and both destinations reachable.
fn check_targets(
    targets: &[PathBuf],
    required: &[PathBuf],
    checkout: Option<&Checkout>,
    skills: &[Skill],
) -> Result<(), PathError> {
    const SOURCE_OVERLAP: &str = "installing here would overwrite the source skills";

    // Even with no skills to install, creating a destination here would
    // add a directory to the source.
    if let Some(checkout) = checkout
        && let Some(target) = targets.iter().find(|dir| contains(&checkout.path, dir))
    {
        return Err(io::Error::other(SOURCE_OVERLAP)).with_path(target);
    }
    for skill in skills {
        for target in targets {
            let path = target.join(&skill.name);
            if checkout.is_some_and(|checkout| {
                contains(&path, &checkout.path)
                    || checkout.required.iter().any(|part| contains(&path, part))
            }) {
                return Err(io::Error::other(SOURCE_OVERLAP)).with_path(&path);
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

/// Compare existing entries by identity too, since a case-insensitive volume
/// may accept several spellings. Never follow the leaf link we will replace.
fn contains(parent: &Path, child: &Path) -> bool {
    if child.starts_with(parent) {
        return true;
    }
    let Ok(parent) = fs::symlink_metadata(parent) else {
        return false;
    };
    let id = FileId::of(&parent);
    child
        .ancestors()
        .any(|path| fs::symlink_metadata(path).is_ok_and(|entry| FileId::of(&entry) == id))
}

fn place<E>(
    skills: &[Skill],
    targets: &[Target],
    mut placed: impl FnMut(InstalledSkill) -> Result<(), E>,
    failed: impl Fn(String, PathError) -> E,
) -> Result<(), E> {
    for skill in skills {
        for target in targets {
            let installed = target
                .replace(&skill.name, |next| skill.stage(next))
                .map_err(|source| failed(skill.name.clone(), source))?;
            placed(installed)?;
        }
    }
    Ok(())
}

/// A directory can be replaced under the same name between placements.
struct Target {
    path: PathBuf,
    id: FileId,
}

impl Target {
    fn new(path: PathBuf) -> Result<Self, PathError> {
        let id = FileId::of(&fs::metadata(&path).with_path(&path)?);
        Ok(Self { path, id })
    }

    /// Stages the whole skill beside its destination. A nonempty directory
    /// must move aside before the rename, so keep it until the replacement
    /// succeeds.
    fn replace(
        &self,
        name: &str,
        prepare: impl FnOnce(&Path) -> Result<(), PathError>,
    ) -> Result<InstalledSkill, PathError> {
        let parent = &self.path;
        let current = fs::symlink_metadata(parent).with_path(parent)?;
        if !current.is_dir() || FileId::of(&current) != self.id {
            return Err(io::Error::other(
                "the skills directory changed during installation",
            ))
            .with_path(parent);
        }
        let staged = tempfile::Builder::new()
            .permissions(Permissions::from_mode(STAGING_MODE))
            .tempdir_in(parent)
            .with_path(parent)?;
        let path = parent.join(name);
        let next = staged.path().join("new");
        let old = staged.path().join("old");
        prepare(&next)?;
        let saved = match fs::rename(&path, &old) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error).with_path(&path),
        };
        if let Err(error) = fs::rename(&next, &path) {
            if saved && let Err(restore) = fs::rename(&old, &path) {
                // Leave the previous install at the reported path for recovery.
                let _ = staged.keep();
                return Err(restore).with_path(&old);
            }
            return Err(error).with_path(&path);
        }
        // Cleanup can leave only part of an old tree. Never put it back.
        let folder = staged.path().to_path_buf();
        let warning = staged.close().err().map(|error| {
            format!(
                "Could not clean up {} after installing {} ({}).",
                path::diagnostic(&folder),
                path::diagnostic(&path),
                path::diagnostic(&error.to_string())
            )
        });
        Ok(InstalledSkill {
            name: name.to_owned(),
            path,
            warning,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::os::unix;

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

        let target = Target::new(root.path().to_path_buf())?;
        let error = target
            .replace("wiki", |_| Ok(()))
            .expect_err("the staged link disappeared");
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
