//! Publication of managed pages and indexes through an open parent directory.
//!
//! A symlink can replace the directory after the last read. Only leaf names
//! go to filesystem operations here. Full paths are for diagnostics.

use std::ffi::OsStr;
use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::AtFlags;
use rustix::fs::FileType;
use rustix::fs::Mode;
use rustix::fs::statat;
use rustix::fs::unlinkat;
use rustix::io::Errno;

use crate::context::Context;
use crate::filesystem;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::NEW_FILE_MODE;
use crate::filesystem::STAGED_MODE;
use crate::filesystem::WriteAtomicError;
use crate::read;

/// How to publish a file given the last read of its destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ManagedWrite {
    /// Claim a vacant name.
    Create,
    /// Preserve the access permissions of a regular file.
    Replace,
}

/// Publishes through the directory held across the last read.
///
/// Returns `false` if a new name was taken or a regular file disappeared
/// or changed type before the final check.
pub(crate) fn write_managed(
    parent: &OwnedFd,
    path: &Path,
    bytes: &[u8],
    write: ManagedWrite,
    context: Context<'_>,
) -> Result<bool, WriteAtomicError> {
    let name = path.file_name().expect("a managed file has a name");
    let mode = match write {
        ManagedWrite::Create => NEW_FILE_MODE,
        ManagedWrite::Replace => STAGED_MODE,
    };
    let (mut file, staged) = filesystem::temporary_file(path, mode, Some(parent))?.into_parts();
    let mut pending = Pending {
        parent,
        name: staged.file_name().expect("a temporary file has a name"),
        remove: true,
    };
    file.write_all(bytes)
        .map_err(|error| WriteAtomicError::Write { error })?;
    if write == ManagedWrite::Replace {
        let mode = match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(entry) if FileType::from_raw_mode(entry.st_mode) == FileType::RegularFile => {
                Mode::from_raw_mode(entry.st_mode & 0o777)
            }
            Ok(_) | Err(Errno::NOENT) => return Ok(false),
            Err(error) => return Err(WriteAtomicError::at(path, error)),
        };
        rustix::fs::fchmod(&file, mode).map_err(|error| WriteAtomicError::at(&staged, error))?;
    }
    filesystem::close(file).map_err(|error| WriteAtomicError::Write { error })?;
    context.check_interrupt()?;
    match write {
        ManagedWrite::Create => pending.create(name),
        ManagedWrite::Replace => pending.rename(name),
    }
    .map_err(|error| WriteAtomicError::Replace {
        from: staged.to_path_buf(),
        to: path.to_path_buf(),
        error: error.into(),
    })
}

/// Owns cleanup of the temporary name until a rename consumes it.
struct Pending<'a> {
    parent: &'a OwnedFd,
    name: &'a OsStr,
    remove: bool,
}

impl Pending<'_> {
    /// A new name must be claimed exclusively if the filesystem permits it.
    fn create(&mut self, name: &OsStr) -> rustix::io::Result<bool> {
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        match rustix::fs::renameat_with(
            self.parent,
            self.name,
            self.parent,
            name,
            rustix::fs::RenameFlags::NOREPLACE,
        ) {
            Ok(()) => {
                self.remove = false;
                return Ok(true);
            }
            Err(Errno::EXIST) => return Ok(false),
            Err(Errno::NOSYS | Errno::INVAL | Errno::NOTSUP) => {}
            Err(error) => return Err(error),
        }
        self.link(name)
    }

    /// A successful rename consumes the temporary name.
    fn rename(&mut self, name: &OsStr) -> rustix::io::Result<bool> {
        rustix::fs::renameat(self.parent, self.name, self.parent, name)?;
        self.remove = false;
        Ok(true)
    }

    /// A hard link leaves the temporary name to be removed on return.
    fn link(&mut self, name: &OsStr) -> rustix::io::Result<bool> {
        match rustix::fs::linkat(self.parent, self.name, self.parent, name, AtFlags::empty()) {
            Ok(()) => Ok(true),
            Err(Errno::EXIST) => Ok(false),
            Err(Errno::NOTSUP | Errno::PERM) => self.rename_if_free(name),
            Err(error) => Err(error),
        }
    }

    /// Without hard links, recheck the name just before the rename.
    /// A competing writer can still claim it between the two operations.
    fn rename_if_free(&mut self, name: &OsStr) -> rustix::io::Result<bool> {
        match statat(self.parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(false),
            Err(Errno::NOENT) => self.rename(name),
            Err(error) => Err(error),
        }
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if self.remove {
            // Cleanup is best effort, as with a path-based temporary file.
            let _ = unlinkat(self.parent, self.name, AtFlags::empty());
        }
    }
}

/// Makes a single section and opens it without following a replacement
/// symlink at the section or any of its ancestors.
pub(crate) fn make_managed_folder(root: &Path, folder: &Path) -> Result<OwnedFd, MakeFoldersError> {
    let failed = |error| MakeFoldersError {
        path: root.join(folder),
        error,
    };
    let parent = read::open_parent(root, folder).map_err(failed)?;
    let name = folder.file_name().expect("a section has a name");
    match rustix::fs::mkdirat(&parent, name, Mode::from_raw_mode(0o777)) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(error) => return Err(failed(error.into())),
    }
    read::open_folder(parent.as_fd(), name).map_err(|error| failed(error.into()))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::fs::File;
    use std::fs::Permissions;
    use std::io;
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicBool;

    use tempfile::TempDir;
    use test_case::test_case;

    use super::*;

    /// Checks both fallbacks on an open directory after another process moves it.
    #[test_case(true; "hard link")]
    #[test_case(false; "last check and rename")]
    fn creation_fallbacks_respect_claims_in_the_open_folder(link: bool) -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let folder = top.path().join("notes");
        let moved = top.path().join("moved");
        fs::create_dir(&folder)?;
        let parent = File::open(&folder)?.into();
        File::create(folder.join(".stage"))?.write_all(b"planned")?;
        fs::rename(&folder, &moved)?;
        fs::create_dir(&folder)?;
        let index = moved.join("_index.md");
        let name = OsStr::new("_index.md");
        {
            let mut pending = Pending {
                parent: &parent,
                name: OsStr::new(".stage"),
                remove: true,
            };
            let mut create = || {
                if link {
                    pending.link(name)
                } else {
                    pending.rename_if_free(name)
                }
            };
            symlink("missing", &index)?;
            assert!(!create()?);
            assert_eq!(fs::read_link(&index)?, Path::new("missing"));
            fs::remove_file(&index)?;
            File::create(&index)?.write_all(b"claimed")?;
            assert!(!create()?);
            assert_eq!(fs::read(&index)?, b"claimed");
            fs::remove_file(&index)?;
            assert!(create()?);
        }
        assert_eq!(fs::read(index)?, b"planned");
        assert_eq!(fs::read_dir(moved)?.count(), 1);
        assert_eq!(fs::read_dir(folder)?.count(), 0);
        Ok(())
    }

    /// Checks that no publication method mistakes lost access to the open folder for a claim.
    #[test]
    fn a_denied_lookup_stops_publication() -> anyhow::Result<()> {
        if rustix::process::geteuid().is_root() {
            return Ok(());
        }
        let top = TempDir::new()?;
        let folder = top.path();
        let parent = File::open(folder)?.into();
        let name = OsStr::new("_index.md");
        File::create(folder.join(".stage"))?.write_all(b"planned")?;
        File::create(folder.join(name))?.write_all(b"claimed")?;
        let mut pending = Pending {
            parent: &parent,
            name: OsStr::new(".stage"),
            remove: true,
        };
        let permissions = fs::metadata(folder)?.permissions();
        fs::set_permissions(folder, Permissions::from_mode(0o000))?;
        let create = pending.create(name);
        let link = pending.link(name);
        let fallback = pending.rename_if_free(name);
        fs::set_permissions(folder, permissions)?;
        drop(pending);

        assert_eq!(create, Err(Errno::ACCESS));
        assert_eq!(link, Err(Errno::ACCESS));
        assert_eq!(fallback, Err(Errno::ACCESS));
        assert_eq!(fs::read(folder.join(name))?, b"claimed");
        assert_eq!(fs::read_dir(folder)?.count(), 1);
        Ok(())
    }

    /// Checks that shortening the stage never changes which names the folder accepts.
    #[test_case(255 - "語.md".len(); "255 bytes")]
    #[test_case(255 - "語.md".chars().count(); "255 characters")]
    fn managed_writes_respect_the_volumes_name_limit(prefix: usize) -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let folder = top.path();
        let parent = File::open(folder)?.into();
        // A shortened stage fits either limit. The destination must keep its full name.
        let target = folder.join(format!("{}語.md", "a".repeat(prefix)));
        let direct = File::create(&target);
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        let create = write_managed(&parent, &target, b"new", ManagedWrite::Create, context);
        let replace = write_managed(&parent, &target, b"edited", ManagedWrite::Replace, context);

        match direct {
            Ok(_) => {
                assert!(!create?);
                assert!(replace?);
                assert_eq!(fs::read(target)?, b"edited");
                assert_eq!(fs::read_dir(folder)?.count(), 1);
            }
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::InvalidFilename);
                assert!(matches!(
                    create,
                    Err(WriteAtomicError::Replace { to, error, .. })
                        if to == target && error.kind() == io::ErrorKind::InvalidFilename
                ));
                assert!(matches!(
                    replace,
                    Err(WriteAtomicError::Os { path, error })
                        if path == target && error.kind() == io::ErrorKind::InvalidFilename
                ));
                assert_eq!(fs::read_dir(folder)?.count(), 0);
            }
        }
        Ok(())
    }
}
