//! Bundled skills and the development checkout protected by both install modes.

use std::fs;
use std::fs::Permissions;
use std::io;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use include_dir::Dir;
use include_dir::DirEntry;

use crate::asset;
use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;
use crate::skill::paths;

const SKILL_FILE: &str = "SKILL.md";
const CHECKOUT_SKILLS: &str = "wiki/skills";

/// Package permissions apply to every copy, regardless of the user's umask.
const FILE_MODE: u32 = 0o644;
const DIR_MODE: u32 = 0o755;

pub(super) struct Skill {
    pub(super) name: String,
    source: Source,
}

impl Skill {
    pub(super) fn bundled() -> Vec<Self> {
        let mut skills: Vec<_> = asset::SKILLS
            .dirs()
            .filter(|dir| dir.get_file(dir.path().join(SKILL_FILE)).is_some())
            .map(|dir| Self {
                name: dir
                    .path()
                    .to_str()
                    .expect("the build checks skill names")
                    .to_owned(),
                source: Source::Bundled(dir),
            })
            .collect();
        skills.sort_by(|a, b| a.name.cmp(&b.name));
        skills
    }

    pub(super) fn stage(&self, path: &Path) -> Result<(), PathError> {
        match &self.source {
            Source::Bundled(dir) => write_tree(dir, path),
            Source::Checkout(source) => unix::fs::symlink(source, path).with_path(path),
        }
    }
}

enum Source {
    Bundled(&'static Dir<'static>),
    Checkout(PathBuf),
}

/// Replacing a skill must preserve both the checkout and the route to it.
pub(super) struct Checkout {
    pub(super) path: PathBuf,
    pub(super) required: Vec<PathBuf>,
    pub(super) skills: Vec<Skill>,
}

impl Checkout {
    /// A binary can outlive its build directory or come from a private
    /// build machine. Protect a reachable checkout even if a link to the
    /// package or its skills directory has gone stale.
    pub(super) fn for_copy(checkout: &Path) -> Result<Option<Self>, PathError> {
        if checkout.as_os_str().is_empty() {
            return Ok(None);
        }
        let source = checkout.join(CHECKOUT_SKILLS);
        let package = source.parent().expect("skills have a package directory");
        // An install cannot replace an unreachable package entry. Errors
        // inside a reachable package still stop the install.
        if fs::symlink_metadata(package)
            .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
        {
            return Ok(None);
        }
        match fs::symlink_metadata(&source) {
            Ok(_) => Self::read(&source).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !package.is_symlink() => {
                Ok(None)
            }
            Err(error) => Err(error).with_path(&source),
        }
    }

    pub(super) fn for_link(checkout: &Path) -> Result<Self, PathError> {
        // An unpacked source archive also has a skills folder, but a
        // link to it breaks when the installer clears its cache.
        let git = checkout.join(".git");
        fs::symlink_metadata(&git).with_path(&git)?;
        Self::read(&checkout.join(CHECKOUT_SKILLS))
    }

    /// Any source link could point to the only copy in an agent's directory.
    /// Inspect every descendant before replacing anything, even in copy mode.
    fn read(source: &Path) -> Result<Self, PathError> {
        let mut required = Vec::new();
        let path = paths::resolve(source, &mut required, |_, _| Ok::<(), PathError>(()))?;
        let mut skills = Vec::new();
        for entry in fs::read_dir(&path).with_path(&path)? {
            let entry = entry.with_path(&path)?;
            let path = entry.path();
            let kind = entry.file_type().with_path(&path)?;
            if kind.is_symlink() {
                return Err(io::Error::other("the source skill is a symbolic link"))
                    .with_path(&path);
            }
            if !kind.is_dir() || !check_skill(&path)? {
                continue;
            }
            let Ok(name) = entry.file_name().into_string() else {
                return Err(io::Error::other("the source skill name is not valid UTF-8"))
                    .with_path(&path);
            };
            skills.push(Skill {
                name,
                source: Source::Checkout(path),
            });
        }
        skills.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self {
            path,
            required,
            skills,
        })
    }
}

/// Only a regular top-level `SKILL.md` identifies a skill. Finding one
/// does not end the search for symlinks.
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
