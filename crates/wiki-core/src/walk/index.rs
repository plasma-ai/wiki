//! Index lookup and ownership checks across the folders a caller visits.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::path::PathBuf;

use crate::context::Context;
use crate::filesystem::FileId;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::walk;
use crate::walk::Folder;
use crate::walk::Listing;
use crate::walk::WalkError;

/// Maps and word counts visit folders individually. Only files in those
/// folders can conflict with the indexes they read.
#[derive(Debug, Default)]
pub(crate) struct IndexChecks {
    folders: Vec<RelativePath>,
    aliases: Vec<IndexAlias>,
}

impl IndexChecks {
    pub(crate) fn visit(
        &mut self,
        listing: &mut Listing<'_>,
        folder: &RelativePath,
        context: Context<'_>,
    ) -> Run<Option<Folder>, WalkError> {
        let run = listing.list_folder(folder, context, &mut self.aliases);
        if matches!(run.result, Ok(Some(_))) {
            self.folders.push(folder.clone());
        }
        run
    }

    pub(crate) fn verify(
        &self,
        listing: &mut Listing<'_>,
        context: Context<'_>,
    ) -> Result<(), WalkError> {
        // Readers reject symlinks themselves, even on a count cache hit.
        // Only a possible hard link or alternate spelling needs the file
        // names again, which we can recover from the cached listings.
        if self.aliases.iter().all(|index| index.link) {
            return Ok(());
        }
        let mut folders = Vec::with_capacity(self.folders.len());
        for folder in &self.folders {
            if let Some(found) = listing
                .list_folder(folder, context, &mut Vec::new())
                .result?
            {
                folders.push(found);
            }
        }
        verify(listing.root(), &folders, &self.aliases)
    }
}

/// The index lookup tests search permission before classification, but
/// index errors come after errors in the folder's entries.
pub(super) struct IndexLookup {
    relative: PathBuf,
    absolute: PathBuf,
    metadata: io::Result<fs::Metadata>,
}

impl IndexLookup {
    /// A listable folder without search permission appears empty.
    pub(super) fn new(root: &Path, folder: &RelativePath) -> Option<Self> {
        let relative = PathBuf::from(walk::index_path(folder.as_str()));
        let absolute = root.join(&relative);
        let metadata = fs::symlink_metadata(&absolute);
        if metadata
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
        {
            return None;
        }
        Some(Self {
            relative,
            absolute,
            metadata,
        })
    }

    /// Resolves a possible symlink or alternate spelling even when the
    /// directory listing contained no exact match for the index name.
    pub(super) fn check(
        self,
        folder: &mut Folder,
        aliases: &mut Vec<IndexAlias>,
    ) -> Result<(), WalkError> {
        let link = self.metadata.as_ref().is_ok_and(fs::Metadata::is_symlink);
        let metadata = if link {
            fs::metadata(&self.absolute)
        } else {
            self.metadata
        };
        match metadata {
            Ok(metadata) if metadata.is_file() => {
                if link || metadata.nlink() > 1 || !folder.index {
                    aliases.push(IndexAlias {
                        path: self.relative,
                        id: FileId::of(&metadata),
                        link,
                    });
                }
                folder.index = true;
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(WalkError::IndexNotFile {
                    path: self.relative,
                });
            }
            Err(error) if link && walk::is_broken_link(&self.absolute, &error) => {
                return Err(WalkError::IndexBrokenLink {
                    path: self.relative,
                });
            }
            // A directory with the index name is an ordinary child. Leave
            // other lookup failures for the caller that reads the index.
            Ok(_) | Err(_) => {}
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct IndexAlias {
    path: PathBuf,
    id: FileId,
    pub(super) link: bool,
}

/// Checks indexes against one another, then against managed files, before
/// reporting any remaining symlink. This order gives a shared file's name
/// in preference to a generic symlink diagnostic.
pub(super) fn verify(
    root: &Path,
    folders: &[Folder],
    aliases: &[IndexAlias],
) -> Result<(), WalkError> {
    if aliases.is_empty() {
        return Ok(());
    }
    let mut indexes = HashMap::new();
    for index in aliases {
        let first = *indexes.entry(index.id).or_insert(index);
        if !index.link && !first.link && first.path != index.path {
            return Err(WalkError::IndexNotOwn {
                index: first.path.clone(),
                file: index.path.clone(),
            });
        }
    }
    for file in folders.iter().flat_map(|folder| &folder.files) {
        // A file can disappear after the directory was listed.
        let Ok(metadata) = fs::metadata(root.join(file.as_str())) else {
            continue;
        };
        if let Some(index) = indexes.get(&FileId::of(&metadata)) {
            return Err(WalkError::IndexNotOwn {
                index: index.path.clone(),
                file: PathBuf::from(file.as_str()),
            });
        }
    }
    if let Some(index) = aliases.iter().find(|index| index.link) {
        return Err(WalkError::IndexLink {
            path: index.path.clone(),
        });
    }
    Ok(())
}
