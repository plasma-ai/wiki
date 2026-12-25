//! Discovery and indexing rules for wikis that contain external link targets.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use wiki_pytext::codec;

use crate::context::Context;
use crate::link;
use crate::link::LinkWikiError;
use crate::link::Links;
use crate::link::Noticed;
use crate::link::SharedFence;
use crate::name;
use crate::root::Exempt;
use crate::settings::CheckSettingsError;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::settings::WIKI_DIR;
use crate::walk::INDEX;
use crate::walk::PatternSource;

impl Links<'_> {
    /// Returns the index if the nearest enclosing wiki includes this folder.
    pub(super) fn guest_index(
        &self,
        target: &Path,
        context: Context<'_>,
        noticed: &mut Noticed,
    ) -> Result<Option<PathBuf>, LinkWikiError> {
        let deepest = link::existing_prefix(target, Path::is_dir);
        let mut guests = self
            .guests
            .lock()
            .expect("guest cache should not be poisoned");
        for folder in deepest.ancestors() {
            context.check_interrupt()?;
            let Some(guest) = guests.lookup(self, folder)? else {
                continue;
            };
            // Each guest caches its own settings, including errors. Other
            // workers can look up unrelated guests while we read them.
            drop(guests);
            guest
                .settings
                .exclude()
                .map_err(|failure| LinkWikiError::Settings {
                    folder: link::relpath(folder, self.root),
                    failure,
                })?;
            // A guest settings error takes precedence over a missing index.
            let index = target.join(INDEX);
            if !index.is_file() {
                return Ok(None);
            }

            // Strip the folder as spelled in the link, then walk from the
            // resolved root. A guest above the host can include non-UTF-8
            // components of the host path.
            let relative = name::relpath(folder, target).as_bytes();
            let patterns = PatternSource::Settings(&guest.settings);
            let indexed = guest.fence.ask(
                &guest.root,
                patterns,
                self.git,
                noticed,
                |listing, notices| listing.is_indexed_dir(relative, context, notices),
            )?;
            return Ok(indexed.then_some(index));
        }
        Ok(None)
    }
}

/// Caches both guests and folders without a wiki, keyed by the link's path.
#[derive(Debug, Default)]
pub(super) struct GuestCache {
    folders: HashMap<PathBuf, Option<Arc<Guest>>>,
    exempt: Option<Exempt>,
}

impl GuestCache {
    fn lookup(
        &mut self,
        host: &Links<'_>,
        folder: &Path,
    ) -> Result<Option<Arc<Guest>>, LinkWikiError> {
        if let Some(guest) = self.folders.get(folder) {
            return Ok(guest.clone());
        }
        let guest = if self.is_guest_root(host, folder)? {
            let root = link::resolved(folder);
            let settings = Settings::new(root.clone(), host.tzpath.to_vec());
            Some(Arc::new(Guest {
                root,
                settings,
                fence: SharedFence::guest(folder),
            }))
        } else {
            None
        };
        self.folders.insert(folder.to_path_buf(), guest.clone());
        Ok(guest)
    }

    fn is_guest_root(&mut self, host: &Links<'_>, folder: &Path) -> Result<bool, LinkWikiError> {
        let control = folder.join(WIKI_DIR);
        if !control.is_dir() {
            return Ok(false);
        }
        // Resolve home only after finding a control folder. Personal
        // settings have the same file name as a wiki's settings.
        let exempt = match &self.exempt {
            Some(exempt) => exempt,
            None => self.exempt.insert(host.places.exempt()?),
        };
        if link::resolved(folder) == exempt.home || link::resolved(&control) == exempt.config_home {
            return Ok(false);
        }
        match fs::metadata(folder.join(SETTINGS)) {
            Ok(metadata) => Ok(metadata.is_file()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => {
                let reason = error
                    .raw_os_error()
                    .map_or_else(|| error.to_string(), codec::strerror);
                Err(LinkWikiError::Settings {
                    folder: link::relpath(folder, host.root),
                    failure: CheckSettingsError::Unreadable(reason),
                })
            }
        }
    }
}

#[derive(Debug)]
struct Guest {
    root: PathBuf,
    settings: Settings,
    fence: SharedFence,
}
