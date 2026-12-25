//! Read-only checks for the paths an Obsidian install reads or writes.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use include_dir::Dir;
use include_dir::DirEntry;
use wiki_pytext::codec;

use crate::asset;
use crate::filesystem::FileId;
use crate::obsidian;
use crate::obsidian::ConfigError;
use crate::obsidian::PLUGINS;
use crate::obsidian::STAGED;
use crate::obsidian::StagedConfig;
use crate::obsidian::VAULT;
use crate::obsidian::plugins;
use crate::obsidian::settings;
use crate::path_error::IoResultExt as _;
use crate::settings::WIKI_DIR;
use crate::tracked::TrackedLinks;

/// Checks plugin copies, release destinations and JSON merges without writing.
///
/// `init` and `config` call this before their first write. When the stage is
/// missing, setup checks the template [`obsidian::update_config`] will seed.
/// An offline run skips checks specific to downloading release files.
///
/// A clone could direct a read or write outside the wiki or into `.git`.
/// Setup follows untracked links and refuses links Git tracks or cannot
/// classify. A file replaced without reading it may itself be a link.
/// `links` shares the repository listings from
/// [`refuse_linked_wiki`](crate::tracked::refuse_linked_wiki).
///
/// # Errors
///
/// - [`ConfigError::Offline`] for an invalid [`obsidian::OFFLINE_MODE`].
/// - [`ConfigError::Git`], [`ConfigError::TrackedLink`] or
///   [`ConfigError::UncheckedLink`] if Git fails or a link cannot be followed.
/// - [`ConfigError::NotFolder`] or [`ConfigError::IsFolder`] for a path of
///   the wrong kind, [`ConfigError::SharedTarget`] for aliased destinations
///   or [`ConfigError::Overlap`] for a destination that is also a source.
/// - [`ConfigError::NotRegular`] or [`ConfigError::Unreadable`] for a staged
///   plugin file that cannot be copied.
/// - [`ConfigError::Io`] or [`ConfigError::NotFile`] for a failed read,
///   [`ConfigError::MalformedJson`] or [`ConfigError::StagedJson`] for invalid
///   settings, or [`ConfigError::Merge`] for incompatible settings.
/// - [`ConfigError::Interrupted`] if the run is asked to stop.
pub fn check_vault(
    root: &Path,
    offline: Option<&OsStr>,
    links: &TrackedLinks<'_>,
) -> Result<(), ConfigError> {
    let online = !obsidian::is_offline(offline)?;
    let staged = root.join(STAGED);
    let vault = root.join(VAULT);
    let plugins = vault.join(PLUGINS);
    let mut check = VaultCheck::new(root, links);
    obsidian::check_link(root, &root.join(WIKI_DIR), links)?;
    check.folder(&staged)?;
    let source = if fs::metadata(&staged).is_ok() {
        StagedConfig::Folder(&staged)
    } else {
        StagedConfig::Template
    };
    check.folder(&vault)?;
    check.folder(&plugins)?;
    check.record_target(&vault)?;
    check.record_target(&plugins)?;
    check.staged_plugins(&source, &plugins, online)?;

    // Even offline, a staged alias must not overwrite an installed release.
    for plugin in plugins::PINNED {
        check.record_target(&plugins.join(plugin.id))?;
    }
    for &id in plugins::BUNDLED {
        let target = plugins.join(id);
        check.folder(&target)?;
        check.record_target(&target)?;
        let from = staged.join(PLUGINS).join(id);
        check.release(&target, Some(&from))?;
    }
    check.refuse_overlap()?;
    settings::plan(root, &source, Some(links))?;
    Ok(())
}

/// Tracks aliases across the whole copy. A write to an input directory
/// could introduce new files or links after the directory has been checked.
struct VaultCheck<'a> {
    root: &'a Path,
    links: &'a TrackedLinks<'a>,
    sources: Vec<(PathBuf, FileId)>,
    targets: HashMap<FileId, PathBuf>,
}

impl<'a> VaultCheck<'a> {
    fn new(root: &'a Path, links: &'a TrackedLinks<'a>) -> Self {
        Self {
            root,
            links,
            sources: Vec::new(),
            targets: HashMap::new(),
        }
    }

    fn staged_plugins(
        &mut self,
        staged: &StagedConfig<'_>,
        plugins: &Path,
        online: bool,
    ) -> Result<(), ConfigError> {
        match staged {
            StagedConfig::Folder(folder) => {
                self.record_source(folder)?;
                let source = folder.join(PLUGINS);
                if !self.is_plugin_folder(&source)? {
                    return Ok(());
                }
                self.record_source(&source)?;
                for name in obsidian::sorted_names(&source)? {
                    let from = source.join(&name);
                    if !self.is_plugin_folder(&from)? {
                        continue;
                    }
                    let target = plugins.join(&name);
                    self.staged_tree(&from, &target)?;
                    if online && plugins::pinned(&name).is_some() {
                        self.release(&target, Some(&from))?;
                    }
                }
            }
            StagedConfig::Template => {
                let source = asset::OBSIDIAN
                    .get_dir(PLUGINS)
                    .expect("the template should hold its plugins");
                for (name, entry) in obsidian::visible(source) {
                    let DirEntry::Dir(child) = entry else {
                        continue;
                    };
                    let target = plugins.join(name);
                    self.template_tree(child, &target)?;
                    if online && plugins::pinned(name).is_some() {
                        self.release(&target, None)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn is_plugin_folder(&self, path: &Path) -> Result<bool, ConfigError> {
        Ok(obsidian::input_metadata(self.root, path, Some(self.links))?
            .is_some_and(|entry| entry.is_dir()))
    }

    fn staged_tree(&mut self, source: &Path, target: &Path) -> Result<(), ConfigError> {
        obsidian::check_link(self.root, source, self.links)?;
        self.folder(target)?;
        self.record_source(source)?;
        self.record_target(target)?;
        for name in obsidian::sorted_names(source)? {
            let from = source.join(&name);
            let to = target.join(&name);
            if from.is_dir() {
                self.staged_tree(&from, &to)?;
            } else {
                self.plugin_file(&from)?;
                self.file_target(&to)?;
            }
        }
        Ok(())
    }

    fn template_tree(&mut self, dir: &Dir<'_>, target: &Path) -> Result<(), ConfigError> {
        self.folder(target)?;
        self.record_target(target)?;
        for (name, entry) in obsidian::visible(dir) {
            let to = target.join(name);
            match entry {
                DirEntry::Dir(child) => self.template_tree(child, &to)?,
                DirEntry::File(_) => self.file_target(&to)?,
            }
        }
        Ok(())
    }

    /// Both trees must leave room for each managed release file.
    fn release(&self, target: &Path, staged: Option<&Path>) -> Result<(), ConfigError> {
        for name in plugins::RELEASE_FILES {
            self.file_target(&target.join(name))?;
            if let Some(from) = staged.map(|folder| folder.join(name))
                && from.is_dir()
            {
                return Err(ConfigError::IsFolder {
                    path: obsidian::below(self.root, &from),
                });
            }
        }
        Ok(())
    }

    fn plugin_file(&self, path: &Path) -> Result<(), ConfigError> {
        obsidian::check_link(self.root, path, self.links)?;
        let unreadable = |error: io::Error| ConfigError::Unreadable {
            path: obsidian::below(self.root, path),
            reason: error
                .raw_os_error()
                .map_or_else(|| error.to_string(), codec::strerror),
        };
        if !fs::metadata(path).map_err(unreadable)?.is_file() {
            return Err(ConfigError::NotRegular {
                path: obsidian::below(self.root, path),
            });
        }
        obsidian::open_nonblocking(path).map_err(unreadable)?;
        Ok(())
    }

    fn folder(&self, path: &Path) -> Result<(), ConfigError> {
        if fs::symlink_metadata(path).is_ok() && !path.is_dir() {
            return Err(ConfigError::NotFolder {
                path: obsidian::below(self.root, path),
            });
        }
        obsidian::check_link(self.root, path, self.links)
    }

    fn file_target(&self, path: &Path) -> Result<(), ConfigError> {
        // A rename replaces the link itself, even when it points to a folder.
        if fs::symlink_metadata(path).is_ok_and(|entry| entry.is_dir()) {
            return Err(ConfigError::IsFolder {
                path: obsidian::below(self.root, path),
            });
        }
        Ok(())
    }

    fn record_source(&mut self, source: &Path) -> Result<(), ConfigError> {
        let metadata = fs::metadata(source).with_path(source)?;
        self.sources
            .push((obsidian::below(self.root, source), FileId::of(&metadata)));
        Ok(())
    }

    fn record_target(&mut self, target: &Path) -> Result<(), ConfigError> {
        let metadata = match fs::metadata(target) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result.with_path(target)?,
        };
        // One plugin can receive both staged settings and a managed release.
        // Two distinct names could pass checks and then obstruct each other.
        let second = obsidian::below(self.root, target);
        let first = self
            .targets
            .entry(FileId::of(&metadata))
            .or_insert_with(|| second.clone());
        if *first != second {
            return Err(ConfigError::SharedTarget {
                first: first.clone(),
                second,
            });
        }
        Ok(())
    }

    fn refuse_overlap(self) -> Result<(), ConfigError> {
        for (path, identity) in self.sources {
            if self.targets.contains_key(&identity) {
                return Err(ConfigError::Overlap { path });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use include_dir::File;
    use tempfile::TempDir;

    use super::*;
    use crate::context::Context;
    use crate::git::Git;

    /// Checks that bundled plugins skip hidden files during both preflight and copy,
    /// and a folder in place of a nested asset stops the install.
    #[test]
    fn a_template_checks_only_the_files_it_copies() -> anyhow::Result<()> {
        static PLUGIN: Dir<'_> = Dir::new(
            "plugins/notes",
            &[
                DirEntry::File(File::new("plugins/notes/.DS_Store", b"\0")),
                DirEntry::Dir(Dir::new(
                    "plugins/notes/sub",
                    &[
                        DirEntry::File(File::new("plugins/notes/sub/._data.json", b"\xff")),
                        DirEntry::File(File::new("plugins/notes/sub/data.json", b"{}")),
                    ],
                )),
            ],
        );
        let top = TempDir::new()?;
        let root = top.path();
        let target = root.join("notes");
        let data = target.join("sub/data.json");
        fs::create_dir_all(target.join(".DS_Store"))?;
        fs::create_dir_all(&data)?;
        let git = Git::new([]);
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        let links = TrackedLinks::new(&git, context);
        let check = || VaultCheck::new(root, &links).template_tree(&PLUGIN, &target);
        assert!(matches!(
            check(),
            Err(ConfigError::IsFolder { path }) if path == Path::new("notes/sub/data.json")
        ));
        fs::remove_dir(&data)?;
        check()?;
        obsidian::write_template(&PLUGIN, &target, context)?;
        assert!(target.join(".DS_Store").is_dir());
        assert!(!target.join("sub/._data.json").exists());
        assert_eq!(fs::read(data)?, b"{}");
        Ok(())
    }
}
