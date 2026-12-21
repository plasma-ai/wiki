//! The `new` operation, v1's `Wiki.new`: the index of a folder, written with
//! an authored desc and content, and the sweep that wires it into the wiki.
//!
//! The run keeps v1's order, and so the first refusal a tree trips is v1's.
//! The settings are checked and their warnings said; the desc and the
//! content are refused where blank or the `...` placeholder; the target is
//! read from the name as text, the part of it that is there then spelled as
//! the disk spells it where only the case differs, and refused where it is
//! the root, lies outside it or below a wiki of its own, holds a name the
//! naming policy refuses, crosses a link, is excluded by a pattern or by the
//! repository's ignore rules, or is a file; then its parent must be a
//! folder, and an indexed one below the root, each index from the root down
//! to it a regular file, and the folder must hold no index yet.
//!
//! The index is rendered before anything is written, under the stamp of the
//! clock's first read, so authored input that holds a conflict marker is
//! refused at once. The sweep's own refusals are then made against the
//! parent's scope as it is walked: the legacy layout, a settings file git
//! still holds, a wiki of its own below the parent, an attributes file git
//! reads for the parent's scope that is a FIFO, a name that is
//! not UTF-8 or an index that is no file of its own anywhere in the
//! wiki, and a file that holds a conflict marker, found by a plan that is
//! thrown away with its notices.
//! A settings file missing on the first read is restored before creating
//! the index. A competing save or deletion can stop the write. Only then
//! is the folder made, where it is missing, and the index written
//! ([`write_index`]) by a step that refuses a name another run or an editor
//! took meanwhile. `update` then sweeps the parent's scope, the whole
//! wiki for a folder in the root, and reads the clock again: the index
//! gains its rows there, so its `updated` is the sweep's stamp and its
//! `created` the first. The sweep's refresh of the counts takes the
//! pre-flight's walk of the whole wiki, with the folder made since, where
//! the pre-flight walked it. A cause that lands between the pre-flight and
//! the sweep fails the sweep with the index written, as in v1.

use std::fs;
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
use crate::filesystem;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::WriteAtomicError;
use crate::git;
use crate::git::InputError;
use crate::git::IrregularInput;
use crate::link;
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
use crate::walk;
use crate::walk::Folder;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::Tree;
use crate::walk::WalkError;

/// The text that stands in for an authored desc or content, which `new`
/// refuses as none.
const PLACEHOLDER: &str = "...";

/// The failure of [`new()`], [`prepare`] and [`write_index`], where v1
/// raises, each in v1's words. v1 raises a refusal as a `ValueError`.
#[derive(Debug, thiserror::Error)]
pub enum NewError {
    /// A block of the settings fails its check.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The desc is blank or the placeholder.
    #[error("A desc is required (descriptions are authored, never stubbed).")]
    DescRequired,
    /// The content is blank or the placeholder.
    #[error("Content is required (the section below *** is authored, never stubbed).")]
    ContentRequired,
    /// The target is the root, whose index `init` writes.
    #[error("The root index belongs to `wiki init`.")]
    RootIndex,
    /// The target lies outside the root, as v1's `_outside_root` words it.
    #[error("Path is outside wiki root: {}", repr::py_repr(.name))]
    OutsideRoot {
        /// The name as given.
        name: String,
    },
    /// A folder above the target declares a wiki of its own, or a folder of
    /// the parent's scope does.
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
    /// The naming policy cannot judge a name on the target's path.
    #[error(transparent)]
    Name(#[from] ValidateNameError),
    /// A folder on the target's path is a link.
    #[error(
        "Path crosses a symlink at: {}; symlinked directories are not indexed.",
        repr::py_repr(.crossed)
    )]
    Symlink {
        /// The link, relative to the root.
        crossed: String,
    },
    /// An exclude pattern takes out the target or a folder above it.
    #[error("Folder is excluded from indexing (exclude.patterns {}).", repr::py_repr(.pattern))]
    Excluded {
        /// The pattern, as written.
        pattern: String,
    },
    /// The repository's ignore rules fence the target, or the index it
    /// would hold.
    #[error("Folder is gitignored, or its _index.md is; gitignored paths are not indexed.")]
    Gitignored,
    /// The fence's probe of the target cannot be run.
    #[error(transparent)]
    Fence(RunChildError),
    /// An ignore file the fence's probe of the target reads is a FIFO,
    /// whose read would wait for a writer.
    #[error(transparent)]
    Input(IrregularInput),
    /// A file stands at the target.
    #[error("A file already stands at: {}", repr::py_repr(.name))]
    FileStands {
        /// The name as given.
        name: String,
    },
    /// The target's parent is no folder.
    #[error(
        "Parent folder does not exist: {}; create it first (each level carries its own index).",
        repr::py_repr(.parent)
    )]
    NoParent {
        /// The parent, relative to the root: `.` for the root.
        parent: String,
    },
    /// The target's parent, below the root, holds no index.
    #[error(
        "Parent folder is not indexed: {}; run `wiki new` on it first (each level carries its own authored index).",
        repr::py_repr(.parent)
    )]
    ParentNotIndexed {
        /// The parent, relative to the root.
        parent: String,
    },
    /// An index from the root down to the target's parent is neither a file
    /// nor a folder, such as a FIFO, whose read would wait for a writer, in
    /// the words the settings file is refused in.
    #[error("Cannot read {} (not a regular file).", path::diagnostic(.path))]
    IndexNotFile {
        /// The index, relative to the root.
        path: PathBuf,
    },
    /// An index from the root down to the target is a link that reaches no
    /// file, which the sweep would refuse.
    #[error("Cannot read {} (a broken link).", path::diagnostic(.path))]
    IndexBrokenLink {
        /// The index, relative to the root.
        path: PathBuf,
    },
    /// The target holds an index already.
    #[error(
        "Index already exists: {} (edit it; the generator never overwrites).",
        path::diagnostic(.index.as_str())
    )]
    IndexExists {
        /// The index, relative to the root.
        index: RelativePath,
    },
    /// The rendered index holds a merge conflict marker, which only the
    /// authored input can bring.
    #[error("Merge conflict markers in the authored input; resolve them and rerun.")]
    AuthoredConflict,
    /// The wiki is of the legacy layout, or has lost a settings file git
    /// still holds, or git cannot be asked which.
    #[error(transparent)]
    Sweep(SweepError),
    /// The walk of the parent's scope fails.
    #[error(transparent)]
    Walk(WalkError),
    /// A file `git status` reads for the parent's scope is a FIFO, or git
    /// cannot be run to find them.
    #[error(transparent)]
    Attributes(MergeDriverError),
    /// The plan of the parent's scope fails.
    #[error(transparent)]
    Plan(PlanError),
    /// A file of the parent's scope holds a merge conflict marker.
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

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<MergeDriverError> for NewError {
    fn from(error: MergeDriverError) -> Self {
        match error {
            MergeDriverError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Attributes(error),
        }
    }
}

/// An ignore file that is a FIFO becomes this error's own variant, and
/// a failure of git converts as it does alone.
impl From<InputError> for NewError {
    fn from(error: InputError) -> Self {
        match error {
            InputError::NotFile(irregular) => Self::Input(irregular),
            InputError::Git(error) => error.into(),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<RunChildError> for NewError {
    fn from(error: RunChildError) -> Self {
        match error {
            RunChildError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Fence(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<SweepError> for NewError {
    fn from(error: SweepError) -> Self {
        match error {
            SweepError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Sweep(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for NewError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<PlanError> for NewError {
    fn from(error: PlanError) -> Self {
        match error {
            PlanError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Plan(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WriteAtomicError> for NewError {
    fn from(error: WriteAtomicError) -> Self {
        match error {
            WriteAtomicError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Write(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<UpdateError> for NewError {
    fn from(error: UpdateError) -> Self {
        match error {
            UpdateError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Update(error),
        }
    }
}

/// The index of a new folder, rendered and cleared to be written below the
/// root it was cleared against: what [`prepare`] alone makes, and hands
/// [`write_index`] and the sweep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// The wiki's root, resolved.
    root: PathBuf,
    /// The folder, below the root.
    folder: RelativePath,
    /// Its index, below the root.
    index: RelativePath,
    /// The text of the index.
    text: String,
    /// The scope of the sweep: the folder's parent, the root's empty path
    /// for a folder in the root.
    scope: RelativePath,
    /// What the pre-flight heard from git about a missing settings file,
    /// which the sweep does not ask again.
    asked: Asked,
    /// The pre-flight's walk of the whole wiki, where the scope is a folder
    /// below the root and the walk did not fail, which the sweep's refresh
    /// of the counts takes.
    walked: Option<Tree>,
}

impl Draft {
    /// Returns the text of the index.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the scope of the sweep: the folder's parent, the root's
    /// empty path for a folder in the root.
    pub fn scope(&self) -> &RelativePath {
        &self.scope
    }

    /// Returns what the pre-flight heard from git about a missing settings
    /// file, for the sweep to pass on.
    pub fn asked(&self) -> Asked {
        self.asked
    }
}

/// Writes the index of the folder `name` of the wiki `listing` lists, with
/// the authored `desc` and `content`, and sweeps the folder's parent so the
/// index and its parent's row are wired in the same run, as v1's `new` does;
/// returns the index, relative to the root. `pinned` is the instant
/// `WIKI_FREEZE_TIME` pins, in seconds since the epoch, where it pins one.
///
/// The run is described at the [module level](self): [`prepare`], then
/// [`write_index`], then [`update::write_warned`] on the draft's scope,
/// which finds the tree as it stands once the index is written.
///
/// # Errors
///
/// Returns the failure v1 raises first, each described at [`NewError`]. The
/// notices emitted before it stay in the [`Run`], and so does the index once
/// it is written: a failure of the sweep leaves it in place.
pub fn new(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    desc: &str,
    content: &str,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<RelativePath, NewError> {
    let mut notices = Vec::new();
    let result = created(
        listing,
        settings,
        name,
        desc,
        content,
        pinned,
        context,
        &mut notices,
    );
    Run { result, notices }
}

/// Checks the target `name` of the wiki `listing` lists and renders its
/// index from the authored `desc` and `content`, as v1's `new` does before
/// it writes, and makes the sweep's refusals against the parent's scope: a
/// [`Draft`] that [`write_index`] then writes. Nothing is written. `pinned`
/// is the instant `WIKI_FREEZE_TIME` pins, where it pins one.
///
/// # Errors
///
/// Returns the refusal v1 makes first, each described at [`NewError`]. The
/// notices emitted before it stay in the [`Run`]: the settings warnings,
/// and those of the fence and of the walk of the parent's scope. The
/// notices of the pre-flight's plan are not among them.
pub fn prepare(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    desc: &str,
    content: &str,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Draft, NewError> {
    let mut notices = Vec::new();
    let result = prepared(
        listing,
        settings,
        name,
        desc,
        content,
        pinned,
        context,
        &mut notices,
    );
    Run { result, notices }
}

/// Makes the folder of `draft` below the root it was cleared against where
/// it is missing, as Python's `Path.mkdir` makes it with `exist_ok` set, and
/// writes its index with a step that fails where the name is taken, so an
/// index another run or an editor wrote since [`prepare`] looked is never
/// replaced.
///
/// # Errors
///
/// Returns [`NewError::Folder`] where the folder cannot be made,
/// [`NewError::IndexExists`] where an entry holds the index's name,
/// [`NewError::Write`] where the index cannot be written, and
/// [`NewError::Interrupted`] where `context` asks the run to stop before
/// the index takes its place.
pub fn write_index(draft: &Draft, context: Context<'_>) -> Result<(), NewError> {
    let folder = Path::new(draft.folder.as_str());
    let parent = filesystem::make_managed_folder(&draft.root, folder).map_err(NewError::Folder)?;
    let written = filesystem::write_managed(
        &parent,
        &draft.root.join(draft.index.as_str()),
        draft.text.as_bytes(),
        true,
        context,
    )?;
    if !written {
        return Err(NewError::IndexExists {
            index: draft.index.clone(),
        });
    }
    Ok(())
}

/// Writes the index as [`new()`] does, and pushes each notice onto `notices`
/// as it is emitted.
#[expect(
    clippy::too_many_arguments,
    reason = "the inputs of `new` and the notices it pushes onto"
)]
fn created(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    desc: &str,
    content: &str,
    pinned: Option<i64>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<RelativePath, NewError> {
    let link = filesystem::broken_link(&listing.root().join(SETTINGS));
    let mut draft = prepared(
        listing, settings, name, desc, content, pinned, context, notices,
    )?;
    if settings.needs_restore().map_err(NewError::Settings)? {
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
    let made = !draft.root.join(draft.folder.as_str()).exists();
    context.time(|| Stage::Output, || write_index(&draft, context))?;
    // The pre-flight's walk of the whole wiki lists each folder that stood,
    // and the one made here joins it, so the refresh of the counts walks the
    // wiki no more, as v1's does.
    let mut walked = draft.walked.take();
    if let Some(tree) = walked.as_mut().filter(|_| made) {
        tree.folders.push(Folder {
            path: draft.folder.clone(),
            index: true,
            folders: Vec::new(),
            files: Vec::new(),
        });
    }
    // Probe the new listing too. An ignored file that appeared after
    // pre-flight must never be adopted by the sweep.
    listing.refresh();
    let Run {
        result,
        notices: swept,
    } = update::write_warned(
        listing,
        settings,
        draft.scope.as_str(),
        draft.asked,
        walked,
        pinned,
        context,
    );
    notices.extend(swept);
    result?;
    Ok(draft.index)
}

/// Prepares the index as [`prepare`] does, and pushes each notice onto
/// `notices` as it is emitted.
#[expect(
    clippy::too_many_arguments,
    reason = "the inputs of `new` and the notices it pushes onto"
)]
fn prepared(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    desc: &str,
    content: &str,
    pinned: Option<i64>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Draft, NewError> {
    // Check every block, then say what the file holds to no effect.
    settings.validate().map_err(NewError::Settings)?;
    notices.extend(settings.warnings().map_err(NewError::Settings)?);
    // Refuse the placeholders outright: the inputs are authored, never
    // stubbed.
    let desc = text::strip(desc);
    let content = text::strip(content);
    if desc.is_empty() || (desc == PLACEHOLDER) {
        return Err(NewError::DescRequired);
    }
    if content.is_empty() || (content == PLACEHOLDER) {
        return Err(NewError::ContentRequired);
    }
    let root = listing.root().to_path_buf();
    let folder = target(&root, name)?;
    // Spell the part of the target that is there as the disk spells it, so
    // the checks below, the pre-flight and the sweep judge one spelling.
    let folder = true_cased(listing, &root, &folder, context)?;
    let parts: Vec<&str> = folder.split('/').collect();
    refuse_enclosing_wiki(&root, &parts)?;
    // Refuse a name the policy rejects, and a path no walk reaches: an
    // index written there would be one no later run sees or repairs. White
    // space at an end of a name is lost wherever the name is typed, so it
    // is refused before any policy.
    for part in &parts {
        let stripped = text::strip(part);
        let violation = if stripped.is_empty() {
            Some(Violation::Blank)
        } else if stripped != *part {
            Some(Violation::Padded)
        } else {
            settings.name_violation(part)?
        };
        if let Some(violation) = violation {
            return Err(NewError::InvalidName {
                part: (*part).to_owned(),
                violation,
            });
        }
    }
    let folder = RelativePath::new(folder.as_str())
        .expect("a path whose every name the policy takes should hold no NUL");
    refuse_symlinks(&root, folder.as_str())?;
    if let Some(pattern) = listing.excluded_by(folder.as_str().as_bytes())? {
        return Err(NewError::Excluded {
            pattern: pattern.to_owned(),
        });
    }
    // Probe the fence for the target itself, which may not exist yet, so no
    // listing names it.
    let fence =
        git::probe_gitignore_fence(listing.git(), &root, folder.as_str().as_bytes(), context)?;
    if fence.unavailable {
        notices.push(Notice::GitFenceUnavailable);
    }
    if fence.fenced {
        return Err(NewError::Gitignored);
    }
    let absolute = root.join(folder.as_str());
    if fs::metadata(&absolute).is_ok_and(|metadata| metadata.is_file()) {
        return Err(NewError::FileStands {
            name: name.to_owned(),
        });
    }
    // Each level holds its own authored index, so the parent must be an
    // indexed folder already: the sweep below would give a missing index
    // the placeholder, and never sweeps above its scope.
    let parent = &parts[..parts.len() - 1];
    let scope = RelativePath::new(parent.join("/"))
        .expect("the parent of a path below a root should be one too");
    let parent_path = root.join(scope.as_str());
    if !fs::metadata(&parent_path).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(NewError::NoParent {
            parent: shown(&scope),
        });
    }
    // A typed `..` can cancel a missing folder or cross a link whose
    // parent is somewhere else.
    let literal = path::PurePath::new(name);
    if literal.parts().any(|part| part == "..") {
        refuse_symlinks(&root, literal.as_str())?;
        let parent = literal.parent();
        if !fs::metadata(root.join(parent.as_str())).is_ok_and(|metadata| metadata.is_dir()) {
            return Err(NewError::NoParent {
                parent: parent.as_str().to_owned(),
            });
        }
    }
    if !scope.is_root()
        && !fs::metadata(parent_path.join(INDEX)).is_ok_and(|metadata| metadata.is_file())
    {
        return Err(NewError::ParentNotIndexed {
            parent: shown(&scope),
        });
    }
    // An index from the root down to the parent that is neither a file nor
    // a folder, such as a FIFO, or one down to the target that is a link
    // reaching no file, stops any run that reads it, as it stops the walk:
    // it is refused here, before the write, and not in the sweep with the
    // index written.
    for end in 0..=parts.len() {
        let index = Path::new(&parts[..end].join("/")).join(INDEX);
        let absolute = root.join(&index);
        match fs::metadata(&absolute) {
            Ok(metadata) if end < parts.len() && !(metadata.is_file() || metadata.is_dir()) => {
                return Err(NewError::IndexNotFile { path: index });
            }
            Err(error) if walk::is_broken_link(&absolute, &error) => {
                return Err(NewError::IndexBrokenLink { path: index });
            }
            _ => {}
        }
    }
    // Any other entry at the index's name counts as one, a FIFO too.
    let index = RelativePath::new(format!("{folder}/{INDEX}"))
        .expect("the index of a folder below a root should be a path below it");
    if fs::symlink_metadata(root.join(index.as_str())).is_ok() {
        return Err(NewError::IndexExists { index });
    }
    // Render the index before anything is written, so authored input that
    // holds a conflict marker, which the sweep would refuse, is caught here.
    let policy = settings.timestamp().map_err(NewError::Settings)?;
    let now = clock::utc_now(policy, pinned);
    let display = name::entry_name(&root, &folder);
    let frontmatter = wiki_format::build_frontmatter(&display, &now, &now, desc);
    let text = wiki_format::render_index(&display, &frontmatter, &[], content, DELIMITER);
    // A multiline description is indented in the child but its continuation
    // lines start at column zero in the parent's generated link.
    if !conflict::conflict_marker_lines(&text::universal_newlines(desc)).is_empty()
        || !conflict::conflict_marker_lines(&text::universal_newlines(&text)).is_empty()
    {
        return Err(NewError::AuthoredConflict);
    }
    let (asked, walked) = preflight(listing, settings, &scope, now, context, notices)?;
    Ok(Draft {
        root,
        folder,
        index,
        text,
        scope,
        asked,
        walked,
    })
}

/// Makes the sweep's refusals against the scope `scope` before anything is
/// written, as v1's `new` does, and pushes each notice onto `notices` as it
/// is emitted: the legacy layout, a settings file git still holds, a wiki of
/// its own that the walk of the scope reaches, an attributes file git reads
/// for the scope that is a FIFO, a name that is not UTF-8 or an index
/// that is no file of its own anywhere in the wiki where the scope is a
/// folder below the root, and a file that holds a conflict marker, as a plan
/// under the stamp `now` finds it. The plan is thrown away, its notices with
/// it. Returns what git was heard to say about a missing settings file, and
/// the walk of the whole wiki where the scope is a folder below the root and
/// the walk did not fail, for the sweep.
fn preflight(
    listing: &mut Listing<'_>,
    settings: &Settings,
    scope: &RelativePath,
    now: String,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(Asked, Option<Tree>), NewError> {
    let root = listing.root().to_path_buf();
    sweep::refuse_legacy_layout(&root)?;
    let asked = sweep::refuse_lost_settings(listing.git(), &root, Asked::NotYet, context)?;
    // One walk of the scope serves the refusal of a wiki of its own and the
    // plan.
    let Run {
        result,
        notices: walked,
    } = context.time(|| Stage::Walk, || listing.walk(scope, context));
    notices.extend(walked);
    let tree = result?;
    name::refuse_enclosed_wiki(&root, &tree)?;
    update::refuse_irregular_status_inputs(listing.git(), &root, scope, context)?;
    // Refuse a name that is not UTF-8 or an index that is no file of its
    // own anywhere in the wiki, which a walk of a folder below the root does
    // not reach. The fence is drawn first, where the walk of the scope has
    // not drawn it, so its notice is said here.
    let mut walked = None;
    if !scope.is_root() {
        let Run {
            result,
            notices: fenced,
        } = listing.fence(context);
        notices.extend(fenced);
        result?;
        walked = context.time(|| Stage::Walk, || listing.refuse_unwalkable(context))?;
    }
    let titles_required = settings.titles_required().map_err(NewError::Settings)?;
    let Run {
        result,
        notices: emitted,
    } = context.time(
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
    );
    notices.extend(emitted);
    let plan = result?;
    conflict::refuse_conflicted(plan.conflicted())?;
    Ok((asked, walked))
}

/// Returns the target `folder`, below the wiki's root `root`, with each name
/// of its longest part that is a folder on disk spelled as
/// [`name::true_case`] spells a scope's, and each name past that part as
/// typed.
///
/// # Errors
///
/// Returns [`NewError::Walk`] where a folder above that part cannot be
/// listed, and [`NewError::Interrupted`] where `context` asks the run to
/// stop.
fn true_cased(
    listing: &mut Listing<'_>,
    root: &Path,
    folder: &str,
    context: Context<'_>,
) -> Result<String, NewError> {
    let parts: Vec<&str> = folder.split('/').collect();
    let mut end = parts.len();
    while (end > 0)
        && !fs::metadata(root.join(parts[..end].join("/"))).is_ok_and(|metadata| metadata.is_dir())
    {
        end -= 1;
    }
    let cased = name::true_case(listing, parts[..end].join("/").as_bytes(), context)?;
    // NOTE: A name takes the disk's spelling only where both fold alike, and
    // a name that is not UTF-8 folds to a surrogate no text holds.
    let mut cased =
        String::from_utf8(cased).expect("a name that folds as a name of text does should be text");
    for part in &parts[end..] {
        if !cased.is_empty() {
            cased.push('/');
        }
        cased.push_str(part);
    }
    Ok(cased)
}

/// Returns the target `name` names below the wiki's root `root`, as v1
/// reads it from the text alone, `os.path.normpath` of `pathlib`'s join:
/// the path below the root, its names joined by `/`.
///
/// # Errors
///
/// Returns [`NewError::RootIndex`] for the root itself, and
/// [`NewError::OutsideRoot`] for a path outside it.
fn target(root: &Path, name: &str) -> Result<String, NewError> {
    let joined = link::joined(root, name);
    if joined == root {
        return Err(NewError::RootIndex);
    }
    if !name::inside_root(root, &joined) {
        return Err(NewError::OutsideRoot {
            name: name.to_owned(),
        });
    }
    // NOTE: Every name past the root's comes from `name`, which is text, so
    // the path below the root is text too.
    let relative = name::relpath(root, &joined)
        .to_str()
        .expect("the names a text adds to a root should be text");
    Ok(relative.to_owned())
}

/// Refuses the first symlink crossed by the path as spelled, before a
/// later `..` can remove it.
fn refuse_symlinks(root: &Path, folder: &str) -> Result<(), NewError> {
    let mut crossed = PathBuf::new();
    for part in Path::new(folder).components() {
        crossed.push(part);
        if root.join(&crossed).is_symlink() {
            return Err(NewError::Symlink {
                crossed: path::py_display(&crossed),
            });
        }
    }
    Ok(())
}

/// Refuses the target whose names below the wiki's root `root` are `parts`
/// where a folder above it, below the root, declares a wiki of its own, as
/// v1's `_refuse_enclosing_wiki` does, the nearest folder first.
///
/// The names are not checked yet, so a name that holds a NUL, which no
/// file system path can, reads as no folder that declares one.
///
/// # Errors
///
/// Returns [`RefuseNestedWikiError::InsideWiki`], which names the nearest
/// such folder.
fn refuse_enclosing_wiki(root: &Path, parts: &[&str]) -> Result<(), RefuseNestedWikiError> {
    for end in (1..parts.len()).rev() {
        let path = root.join(parts[..end].join("/"));
        if fs::metadata(path.join(SETTINGS)).is_ok_and(|metadata| metadata.is_file()) {
            return Err(RefuseNestedWikiError::InsideWiki { path });
        }
    }
    Ok(())
}

/// Returns the folder `scope` below the root as v1 names it in a refusal,
/// `pathlib`'s `as_posix`: `.` for the root itself.
fn shown(scope: &RelativePath) -> String {
    path::PurePath::new(scope.as_str()).as_str().to_owned()
}
