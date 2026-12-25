//! Creation of a section with an authored index.
//!
//! [`prepare`] checks the target and plans the parent sweep before any
//! writes. [`write_index`] publishes the draft. The sweep then reads the
//! tree afresh to add the section's rows and its link in the parent. This
//! second pass has its own timestamp and can fail after publication.

use std::io;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::path;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::child::RunChildError;
use crate::clock;
use crate::conflict;
use crate::conflict::ConflictedError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::filesystem;
use crate::filesystem::FileId;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::ManagedWrite;
use crate::filesystem::WriteAtomicError;
use crate::git::InputError;
use crate::git::IrregularInput;
use crate::marker::DELIMITER;
use crate::merge_driver::MergeDriverError;
use crate::name;
use crate::name::RefuseNestedWikiError;
use crate::notice::Notice;
use crate::plan;
use crate::plan::Listed;
use crate::plan::PlanError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::settings::ValidateNameError;
use crate::settings::Violation;
use crate::sweep;
use crate::sweep::Asked;
use crate::sweep::SweepError;
use crate::timing::Stage;
use crate::update;
use crate::update::UpdateError;
use crate::walk::Folder;
use crate::walk::Listing;
use crate::walk::Tree;
use crate::walk::WalkError;

mod target;

/// A failure while preparing, publishing or indexing a new section.
#[derive(Debug, thiserror::Error)]
pub enum NewError {
    /// Settings are invalid or changed during the run.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The description is blank or a placeholder.
    #[error("A desc is required (descriptions are authored, never stubbed).")]
    DescRequired,
    /// The content is blank or a placeholder.
    #[error("Content is required (the section below *** is authored, never stubbed).")]
    ContentRequired,
    /// The target is the root, whose index `init` writes.
    #[error("The root index belongs to `wiki init`.")]
    RootIndex,
    /// The path resolves outside the wiki.
    #[error("Path is outside wiki root: {}", repr::py_repr(.name))]
    OutsideRoot {
        /// The name as given.
        name: String,
    },
    /// The target lies inside another wiki or the parent's sweep crosses one.
    #[error(transparent)]
    Nested(#[from] RefuseNestedWikiError),
    /// A name on the target's path breaks the naming policy.
    #[error("Invalid folder name {}: {violation}", repr::py_repr(.part))]
    InvalidName {
        /// The name.
        part: String,
        /// The rule it breaks.
        violation: Violation,
    },
    /// The naming policy could not validate a path component.
    #[error(transparent)]
    Name(#[from] ValidateNameError),
    /// The path crosses a symlink.
    #[error(
        "Path crosses a symlink at: {}; symlinked directories are not indexed.",
        repr::py_repr(.crossed)
    )]
    Symlink {
        /// The link, relative to the root.
        crossed: String,
    },
    /// A pattern excludes the target or one of its ancestors.
    #[error("Folder is excluded from indexing (exclude.patterns {}).", repr::py_repr(.pattern))]
    Excluded {
        /// The pattern, as written.
        pattern: String,
    },
    /// Git ignores the folder or its prospective index.
    #[error("Folder is gitignored, or its _index.md is; gitignored paths are not indexed.")]
    Gitignored,
    /// The Git ignore check cannot run.
    #[error(transparent)]
    Fence(RunChildError),
    /// An ignore file is a FIFO that would block Git.
    #[error(transparent)]
    Input(IrregularInput),
    /// A file occupies the target path.
    #[error("A file already stands at: {}", repr::py_repr(.name))]
    FileStands {
        /// The name as given.
        name: String,
    },
    /// The target has no parent directory.
    #[error(
        "Parent folder does not exist: {}; create it first (each level carries its own index).",
        repr::py_repr(.parent)
    )]
    NoParent {
        /// The parent relative to the wiki, with `.` for the root.
        parent: String,
    },
    /// A parent below the root lacks an index.
    #[error(
        "Parent folder is not indexed: {}; run `wiki new` on it first (each level carries its own authored index).",
        repr::py_repr(.parent)
    )]
    ParentNotIndexed {
        /// The parent, relative to the root.
        parent: String,
    },
    /// An ancestor index is a special file such as a FIFO.
    #[error("Cannot read {} (not a regular file).", path::diagnostic(.path))]
    IndexNotFile {
        /// The index, relative to the root.
        path: PathBuf,
    },
    /// An index on the path to the target is a broken symlink.
    #[error("Cannot read {} (a broken link).", path::diagnostic(.path))]
    IndexBrokenLink {
        /// The index, relative to the root.
        path: PathBuf,
    },
    /// The index name is already taken.
    #[error(
        "Index already exists: {} (edit it; the generator never overwrites).",
        path::diagnostic(.index.as_str())
    )]
    IndexExists {
        /// The index, relative to the root.
        index: RelativePath,
    },
    /// The authored text introduces a merge conflict marker.
    #[error("Merge conflict markers in the authored input; resolve them and rerun.")]
    AuthoredConflict,
    /// A layout check, settings check or settings restore fails.
    #[error(transparent)]
    Sweep(SweepError),
    /// Walking the tree fails.
    #[error(transparent)]
    Walk(WalkError),
    /// A file read by `git status` is a FIFO or the check fails.
    #[error(transparent)]
    Attributes(MergeDriverError),
    /// Planning the parent sweep fails.
    #[error(transparent)]
    Plan(PlanError),
    /// A file in the parent's scope contains a merge conflict marker.
    #[error(transparent)]
    Conflicted(#[from] ConflictedError),
    /// The folder cannot be made.
    #[error(transparent)]
    Folder(MakeFoldersError),
    /// The index cannot be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// The sweep after the index is written fails.
    #[error(transparent)]
    Update(UpdateError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(NewError, MergeDriverError, Attributes);

impl From<InputError> for NewError {
    fn from(error: InputError) -> Self {
        match error {
            InputError::NotFile(irregular) => Self::Input(irregular),
            InputError::Git(error) => error.into(),
        }
    }
}

from_interruptible!(NewError, RunChildError, Fence);
from_interruptible!(NewError, SweepError, Sweep);
from_interruptible!(NewError, WalkError, Walk);
from_interruptible!(NewError, PlanError, Plan);
from_interruptible!(NewError, WriteAtomicError, Write);
from_interruptible!(NewError, UpdateError, Update);

/// An index prepared for publication under a specific parent folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    root: PathBuf,
    folder: RelativePath,
    index: RelativePath,
    text: String,
    scope: RelativePath,
    parent_id: FileId,
    asked: Asked,
    /// A full walk for word counts when the parent sweep covers only a subtree.
    walked: Option<Tree>,
}

impl Draft {
    /// Returns the text of the index.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the parent folder to sweep, empty for the wiki root.
    pub fn scope(&self) -> &RelativePath {
        &self.scope
    }

    /// Returns the earlier Git check so the sweep can reuse it.
    pub fn asked(&self) -> Asked {
        self.asked
    }

    /// Refuses to create or sweep a section in a replacement folder.
    pub(crate) fn check_parent(&self, root: &Path) -> Result<(), MakeFoldersError> {
        let parent = if self.scope.is_root() {
            root.to_path_buf()
        } else {
            root.join(self.scope.as_str())
        };
        if FileId::folder(&parent) != Some(self.parent_id) {
            return Err(MakeFoldersError {
                path: parent,
                error: io::Error::other("Parent folder changed during the run"),
            });
        }
        Ok(())
    }
}

/// Creates the section, sweeps its parent and returns the root-relative index path.
///
/// `pinned` fixes both the creation and sweep times in seconds since the
/// Unix epoch. Otherwise the sweep can give the new rows a later stamp.
///
/// # Errors
///
/// Returns the first [`NewError`] and retains earlier notices in the [`Run`].
/// A failure during the sweep leaves the published index in place.
pub fn new(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    desc: &str,
    content: &str,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<RelativePath, NewError> {
    Run::collect(|notices| {
        let link = filesystem::broken_link(&listing.root().join(SETTINGS));
        let mut draft = prepare(listing, settings, name, desc, content, pinned, context)
            .into_result(notices)?;
        if settings.needs_restore().map_err(NewError::Settings)? {
            draft.check_parent(&draft.root).map_err(NewError::Folder)?;
            notices.extend(sweep::restore_settings(
                listing.git(),
                &draft.root,
                draft.asked,
                link,
                context,
            )?);
            settings.refuse_changed().map_err(NewError::Settings)?;
        } else {
            sweep::refuse_legacy_layout(&draft.root)?;
        }

        let new_folder = !draft.root.join(draft.folder.as_str()).exists();
        context.time(|| Stage::Output, || write_index(&draft, context))?;
        // The preflight walk for counts needs only the folder added here.
        let mut walked = draft.walked.take();
        if new_folder && let Some(tree) = &mut walked {
            tree.folders.push(Folder {
                path: draft.folder.clone(),
                index: true,
                folders: Vec::new(),
                files: Vec::new(),
            });
        }

        // Recheck ignore rules for pages that appeared since preflight.
        listing.refresh();
        update::write_warned(listing, settings, &draft, walked, pinned, context)
            .into_result(notices)?;
        Ok(draft.index)
    })
}

/// Validates the proposed section and renders its index without writing it.
///
/// Both `desc` and `content` require authored text. `pinned` fixes the
/// creation time in seconds since the Unix epoch.
///
/// # Errors
///
/// Returns the first [`NewError`]. Settings, ignore checks and walks retain
/// their notices in the [`Run`]. The preflight plan's proposed changes are
/// never reported.
pub fn prepare(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    desc: &str,
    content: &str,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Draft, NewError> {
    Run::collect(|notices| {
        settings.validate().map_err(NewError::Settings)?;
        notices.extend(settings.warnings().map_err(NewError::Settings)?);
        let desc = text::strip(desc);
        let content = text::strip(content);
        if !wiki_format::is_authored(desc) {
            return Err(NewError::DescRequired);
        }
        if !wiki_format::is_authored(content) {
            return Err(NewError::ContentRequired);
        }

        let root = listing.root().to_path_buf();
        let folder = target::resolve(listing, settings, &root, name, context, notices)?;
        let (scope, parent_id) = target::parent(&root, &folder, name)?;
        let index = target::index(&root, &folder)?;

        let policy = settings.timestamp().map_err(NewError::Settings)?;
        let now = clock::utc_now(policy, pinned);
        let display = name::entry_name(&root, &folder);
        let text = render_index(&display, &now, desc, content)?;
        let (asked, walked) = preflight(listing, settings, &scope, now, context, notices)?;
        Ok(Draft {
            root,
            folder,
            index,
            text,
            scope,
            parent_id,
            asked,
            walked,
        })
    })
}

/// Creates the folder if needed and publishes its index under a vacant name.
///
/// # Errors
///
/// Returns [`NewError::Folder`] if the parent changed or the folder cannot
/// be created, [`NewError::IndexExists`] if something occupies the index
/// path, [`NewError::Write`] if publication fails, or [`NewError::Interrupted`]
/// if stopped before publication.
pub fn write_index(draft: &Draft, context: Context<'_>) -> Result<(), NewError> {
    draft.check_parent(&draft.root).map_err(NewError::Folder)?;
    let folder = Path::new(draft.folder.as_str());
    let parent = filesystem::make_managed_folder(&draft.root, folder).map_err(NewError::Folder)?;
    let written = filesystem::write_managed(
        &parent,
        &draft.root.join(draft.index.as_str()),
        draft.text.as_bytes(),
        ManagedWrite::Create,
        context,
    )?;
    if !written {
        return Err(NewError::IndexExists {
            index: draft.index.clone(),
        });
    }
    Ok(())
}

fn render_index(display: &str, now: &str, desc: &str, content: &str) -> Result<String, NewError> {
    let frontmatter = wiki_format::build_frontmatter(display, now, now, desc);
    let text = wiki_format::render_index(display, &frontmatter, &[], content, DELIMITER);
    // A multiline description is indented in the child but its continuation
    // lines start at column zero in the parent's generated link.
    if !conflict::conflict_marker_lines(&text::universal_newlines(desc)).is_empty()
        || !conflict::conflict_marker_lines(&text::universal_newlines(&text)).is_empty()
    {
        return Err(NewError::AuthoredConflict);
    }
    Ok(text)
}

/// Checks the parent sweep and keeps the full walk for word counts.
fn preflight(
    listing: &mut Listing<'_>,
    settings: &Settings,
    scope: &RelativePath,
    now: String,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(Asked, Option<Tree>), NewError> {
    sweep::refuse_legacy_layout(listing.root())?;
    let asked = sweep::refuse_lost_settings(listing.git(), listing.root(), Asked::NotYet, context)?;
    let tree = context
        .time(|| Stage::Walk, || listing.walk(scope, context))
        .into_result(notices)?;
    name::refuse_enclosed_wiki(listing.root(), &tree)?;
    update::refuse_irregular_status_inputs(listing.git(), listing.root(), scope, context)?;

    // Counts include siblings outside a scoped sweep. Surface any ignore
    // warning before the full walk, which discards its own notices.
    let walked = if scope.is_root() {
        None
    } else {
        listing.fence(context).into_result(notices)?;
        context.time(|| Stage::Walk, || listing.refuse_unwalkable(context))?
    };

    let titles_required = settings.titles_required().map_err(NewError::Settings)?;
    let plan = context
        .time(
            || Stage::Read,
            || {
                plan::plan(
                    listing,
                    settings,
                    tree,
                    now,
                    titles_required,
                    &Listed::default(),
                    context,
                )
            },
        )
        .into_result(notices)?;
    conflict::refuse_conflicted(plan.conflicted())?;
    Ok((asked, walked))
}
