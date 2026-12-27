//! Index reads in breadth-first batches. Listings run in order and parsing
//! runs in parallel. Both keep failures until the map visits their rows.

use std::collections::HashMap;
use std::fs;
use std::mem;
use std::path::Path;
use std::sync::Arc;

use wiki_format::IndexDelimiter;

use crate::context::Context;
use crate::context::Interrupted;
use crate::map::MapError;
use crate::map::row;
use crate::map::row::Parsed;
use crate::map::row::Row;
use crate::notice::Notice;
use crate::parallel;
use crate::read;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::walk;
use crate::walk::Folder;
use crate::walk::IndexChecks;
use crate::walk::Listing;
use crate::walk::WalkError;

/// The indexes of the folders the rows reach, each read once.
#[derive(Debug, Default)]
pub struct Indexes {
    folders: HashMap<String, Indexed>,
    pub(super) checks: IndexChecks,
}

impl Indexes {
    /// Returns an empty set of indexes.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads indexes from `scope` down to `reach` levels below it, or every
    /// level for `None`. Skips folders already read.
    ///
    /// The scope's index is read before listing so a missing or unreadable
    /// index never triggers a Git query. Children are listed first.
    /// Listing and read failures surface in row order during rendering.
    ///
    /// # Errors
    ///
    /// Returns [`Interrupted`] when the run is asked to stop. The [`Run`]
    /// retains the notices from each listing.
    ///
    /// # Panics
    ///
    /// Panics if the scope's index must be read and `scope` is not a valid
    /// [`RelativePath`].
    pub fn gather(
        &mut self,
        listing: &mut Listing<'_>,
        scope: &str,
        reach: Option<u64>,
        context: Context<'_>,
    ) -> Run<(), Interrupted> {
        Run::collect(|notices| {
            let mut level = vec![scope.to_owned()];
            let mut depth = 0;
            while !level.is_empty() {
                level.retain(|folder| !self.folders.contains_key(folder));
                let order = if depth == 0 {
                    Order::ReadFirst
                } else {
                    Order::ListFirst
                };
                let probes = Self::probe(listing, &level, context)?;
                self.read_level(listing, &level, &probes, order, context, notices)?;
                if reach == Some(depth) {
                    break;
                }
                let mut children = Vec::new();
                for folder in level {
                    if let Ok(Some(index)) = &self.folders[&folder].index {
                        children.extend(
                            index
                                .rows
                                .iter()
                                .filter_map(Row::child_to_visit)
                                .map(|child| child.path.to_string()),
                        );
                    }
                }
                level = children;
                depth += 1;
            }
            Ok(())
        })
    }

    /// Checks the index path of each folder without listing it.
    ///
    /// # Errors
    ///
    /// Returns [`Interrupted`] when the run is asked to stop.
    pub fn probe(
        listing: &Listing<'_>,
        folders: &[String],
        context: Context<'_>,
    ) -> Result<Vec<IndexProbe>, Interrupted> {
        let root = listing.root();
        parallel::map(folders, context, |folder| {
            let index = root.join(walk::index_path(folder));
            Ok::<_, Interrupted>(match fs::metadata(&index) {
                Ok(metadata) if metadata.is_file() => IndexProbe::File,
                Ok(metadata) if metadata.is_dir() => IndexProbe::Unindexed,
                Ok(_) => IndexProbe::NotFile,
                Err(error) if walk::is_broken_link(&index, &error) => IndexProbe::BrokenLink,
                Err(_) => IndexProbe::Unindexed,
            })
        })
    }

    /// Lists folders whose [`Self::probe`] result was a file, then reads
    /// their indexes. A file that disappeared since the probe is absent.
    ///
    /// # Errors
    ///
    /// Returns [`Interrupted`] when the run is asked to stop. The [`Run`]
    /// retains the notices from each listing.
    ///
    /// # Panics
    ///
    /// Panics if a folder to be listed is not a valid [`RelativePath`].
    pub fn read_probed(
        &mut self,
        listing: &mut Listing<'_>,
        folders: &[String],
        probed: &[IndexProbe],
        context: Context<'_>,
    ) -> Run<(), Interrupted> {
        Run::collect(|notices| {
            self.read_level(listing, folders, probed, Order::ListFirst, context, notices)
        })
    }

    /// A caller can render with a partial set of gathered indexes.
    pub(super) fn get_or_read(
        &mut self,
        listing: &mut Listing<'_>,
        folder: &str,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<&mut Indexed, Interrupted> {
        if !self.folders.contains_key(folder) {
            let folders = [folder.to_owned()];
            let probes = Self::probe(listing, &folders, context)?;
            self.read_probed(listing, &folders, &probes, context)
                .into_result(notices)?;
        }
        Ok(self
            .folders
            .get_mut(folder)
            .expect("a folder read should be cached"))
    }

    fn read_level(
        &mut self,
        listing: &mut Listing<'_>,
        folders: &[String],
        probes: &[IndexProbe],
        order: Order,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Interrupted> {
        let root = listing.root().to_path_buf();
        let mut jobs = Vec::with_capacity(folders.len());
        for (folder, probe) in folders.iter().zip(probes) {
            let input = probe.input(&root, folder, order);
            let listed = if input.needs_listing() {
                let path = RelativePath::new(folder.as_str())
                    .expect("a folder a row reaches should be a path below the root");
                match self
                    .checks
                    .visit(listing, &path, context)
                    .into_result(notices)
                {
                    Err(WalkError::Interrupted(interrupted)) => return Err(interrupted),
                    result => result,
                }
            } else {
                Ok(None)
            };
            jobs.push((folder, input, listed));
        }

        let indexes = parallel::map(jobs, context, |(folder, input, listed)| {
            let entries = listed.as_ref().ok().and_then(Option::as_ref);
            let index = input.parse(&root, folder, entries);
            Ok::<_, Interrupted>(Indexed {
                listing_error: listed.err().map(Box::new),
                index: index.map_err(Box::new),
            })
        })?;
        self.folders.extend(folders.iter().cloned().zip(indexes));
        Ok(())
    }
}

/// What a map found at an index path before listing the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexProbe {
    /// A file, checked for links when it is opened.
    File,
    /// No index, including a directory or a link to one.
    Unindexed,
    /// A link whose target cannot be reached.
    BrokenLink,
    /// A special file such as a FIFO.
    NotFile,
}

impl IndexProbe {
    fn input(self, root: &Path, folder: &str, order: Order) -> Input {
        let result = match self {
            Self::File if order == Order::ListFirst => return Input::OnDisk,
            Self::File => read_index(root, folder),
            Self::Unindexed => Ok(None),
            Self::BrokenLink => Err(MapError::Walk(WalkError::IndexBrokenLink {
                path: walk::index_path(folder).into(),
            })),
            Self::NotFile => Err(MapError::Walk(WalkError::IndexNotFile {
                path: walk::index_path(folder).into(),
            })),
        };
        Input::Ready(result)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    ReadFirst,
    ListFirst,
}

/// An index still on disk, or the result obtained before listing.
enum Input {
    OnDisk,
    Ready(Result<Option<String>, MapError>),
}

impl Input {
    fn needs_listing(&self) -> bool {
        matches!(self, Self::OnDisk | Self::Ready(Ok(Some(_))))
    }

    fn parse(
        self,
        root: &Path,
        folder: &str,
        entries: Option<&Folder>,
    ) -> Result<Option<Arc<Parsed>>, MapError> {
        let text = match self {
            Self::OnDisk => read_index(root, folder)?,
            Self::Ready(result) => result?,
        };
        Ok(text.map(|text| Arc::new(row::parse(root, folder, &text, entries))))
    }
}

fn read_index(root: &Path, folder: &str) -> Result<Option<String>, MapError> {
    let index = RelativePath::new(walk::index_path(folder))
        .expect("the index of a folder below the root should be a path below it");
    read::current_text(root, &index, None).map_err(MapError::Read)
}

/// Opening an index and checking its delimiter can encounter the same two
/// failures in opposite orders. Keep both until a pass needs one.
#[derive(Debug)]
pub(super) struct Indexed {
    listing_error: Option<Box<WalkError>>,
    index: Result<Option<Arc<Parsed>>, Box<MapError>>,
}

impl Indexed {
    pub(super) fn open(&mut self) -> Result<Option<Arc<Parsed>>, MapError> {
        let Some(index) = self.parsed()? else {
            return Ok(None);
        };
        self.check_listing()?;
        Ok(Some(index))
    }

    pub(super) fn warning(&mut self) -> Result<Option<IndexDelimiter>, MapError> {
        self.check_listing()?;
        Ok(self.parsed()?.and_then(|index| index.warning))
    }

    fn check_listing(&mut self) -> Result<(), MapError> {
        if let Some(error) = self.listing_error.take() {
            return Err((*error).into());
        }
        Ok(())
    }

    /// Only errors leave the cache. A pass can hold its rows while loading
    /// another folder into the same cache.
    fn parsed(&mut self) -> Result<Option<Arc<Parsed>>, MapError> {
        match &self.index {
            Ok(index) => Ok(index.clone()),
            Err(_) => mem::replace(&mut self.index, Ok(None)).map_err(|error| *error),
        }
    }
}
