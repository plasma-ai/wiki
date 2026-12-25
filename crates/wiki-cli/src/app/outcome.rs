//! Command outcomes, errors and remedies.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use wiki_core::Interrupted;
use wiki_core::child::RunChildError;
use wiki_core::init::InitError;
use wiki_core::lint::LintError;
use wiki_core::map::MapError;
use wiki_core::matching::MatchError;
use wiki_core::merge_driver::MergeDriverError;
use wiki_core::new::NewError;
use wiki_core::obsidian::ConfigError;
use wiki_core::read::ReadEntryError;
use wiki_core::root::RefuseInitError;
use wiki_core::root::ResolveRootError;
use wiki_core::root::ResolveWikiError;
use wiki_core::search::SearchError;
use wiki_core::skill::InstallSkillsError;
use wiki_core::skill::LinkSkillsError;
use wiki_core::skill::ProjectLinkError;
use wiki_core::temporal::ParseDateError;
use wiki_core::tracked::LinkedWikiError;
use wiki_core::update::UpdateError;
use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::repr;

use crate::app::clock::PinnedClockError;
use crate::app::output::WriteError;
#[cfg(feature = "probe")]
use crate::app::probe::ReadStdinError;
use crate::app::threads::ThreadsError;

/// A command's answer before conversion to an exit status.
#[derive(Debug)]
#[must_use]
pub(crate) enum CommandOutcome {
    /// The command did what was asked, or its answer is yes.
    Success,
    /// The command's answer is no.
    Negative,
    /// The command passes on the exit code of a process it ran.
    Exit(u8),
}

/// Failures reported by the CLI.
///
/// Argument checks performed after parsing retain the `Invalid value:`
/// wording and option order of the Python CLI.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CommandError {
    /// Clap renders its own usage errors.
    #[error(transparent)]
    Usage(clap::Error),
    /// A write to stdout failed.
    #[error(transparent)]
    Write(#[from] WriteError),
    /// A read of stdin failed.
    #[cfg(feature = "probe")]
    #[error(transparent)]
    Stdin(#[from] ReadStdinError),
    /// The bundled skills could not be installed.
    #[error(transparent)]
    InstallSkills(#[from] InstallSkillsError),
    /// Linking the skills from the development checkout failed.
    #[error(transparent)]
    LinkSkills(#[from] LinkSkillsError),
    /// The project skill directories could not be resolved or verified.
    #[error(transparent)]
    ProjectLink(ProjectLinkError),
    #[error("Invalid value: --path must not be empty.")]
    EmptyPath,
    #[error("Invalid value: {first} and {second} are mutually exclusive.")]
    ExclusiveOptions {
        first: &'static str,
        second: &'static str,
    },
    #[error("Invalid value: --json cannot combine with --full/--count.")]
    JsonWithOutputMode,
    #[error(
        "Invalid value: Invalid slice format: {} (expected n:m, n:, or :m).",
        repr::py_repr_code_points(codec::decode_surrogateescape(.value.as_bytes()))
    )]
    InvalidSlice { value: OsString },
    #[error("Invalid value: {option} must be >= {bound}.")]
    BelowBound { option: &'static str, bound: i64 },
    #[error("Invalid value: {option} {reason}.")]
    InvalidOptionValue {
        option: &'static str,
        reason: String,
    },
    /// A temporal filter could not parse its date or timestamp.
    #[error(transparent)]
    InvalidDate(#[from] ParseDateError),
    /// Discovery or validation of an existing wiki failed.
    #[error(transparent)]
    ResolveWiki(ResolveWikiError),
    /// The requested root or working directory could not be resolved.
    #[error(transparent)]
    ResolveRoot(ResolveRootError),
    /// The requested root overlaps another wiki or the user's configuration.
    #[error(transparent)]
    RefuseInit(#[from] RefuseInitError),
    #[error("Invalid value: --settings must be valid JSON ({reason}).")]
    InvalidSettings { reason: String },
    #[error("Invalid value: --settings must be a JSON object.")]
    SettingsNotObject,
    /// Wiki initialization failed.
    #[error(transparent)]
    Init(InitError),
    /// The Obsidian config cannot be installed.
    #[error(transparent)]
    Config(ConfigError),
    /// The route to a wiki write target could not be verified.
    #[error(transparent)]
    LinkedWiki(LinkedWikiError),
    /// Git merge driver setup failed.
    #[error(transparent)]
    MergeDriver(MergeDriverError),
    #[error(transparent)]
    ReadEntry(ReadEntryError),
    #[error(transparent)]
    Match(MatchError),
    #[error(transparent)]
    Map(MapError),
    #[error(transparent)]
    Update(UpdateError),
    #[error(transparent)]
    Lint(LintError),
    #[error(transparent)]
    Search(SearchError),
    #[error("Invalid value: {option} is not valid UTF-8.")]
    NotUtf8 { option: &'static str },
    #[error(transparent)]
    New(NewError),
    /// No home directory was found, or `HOME` names an empty path or `~`.
    #[error("Could not determine home directory.")]
    NoHomeDirectory,
    /// The merge subprocess failed to run.
    #[error(transparent)]
    Merge(RunChildError),
    #[error(transparent)]
    PinnedClock(#[from] PinnedClockError),
    /// The engine's thread pool could not be built.
    #[error(transparent)]
    Threads(#[from] ThreadsError),
    #[error("cannot watch for signals")]
    WatchSignals(#[source] io::Error),
    /// A signal asked the run to stop.
    #[error("the run was asked to stop")]
    Interrupted,
}

impl CommandError {
    /// Returns whether causes share a line with the error, as in the Python CLI.
    pub(crate) fn inline_causes(&self) -> bool {
        match self {
            #[cfg(feature = "probe")]
            Self::Stdin(_) => false,
            Self::Threads(_) | Self::WatchSignals(_) => false,
            Self::Usage(_)
            | Self::Write(_)
            | Self::InstallSkills(_)
            | Self::LinkSkills(_)
            | Self::ProjectLink(_)
            | Self::EmptyPath
            | Self::ExclusiveOptions { .. }
            | Self::JsonWithOutputMode
            | Self::InvalidSlice { .. }
            | Self::BelowBound { .. }
            | Self::InvalidOptionValue { .. }
            | Self::InvalidDate(_)
            | Self::ResolveWiki(_)
            | Self::ResolveRoot(_)
            | Self::RefuseInit(_)
            | Self::InvalidSettings { .. }
            | Self::SettingsNotObject
            | Self::Init(_)
            | Self::Config(_)
            | Self::LinkedWiki(_)
            | Self::MergeDriver(_)
            | Self::ReadEntry(_)
            | Self::Match(_)
            | Self::Map(_)
            | Self::Update(_)
            | Self::Lint(_)
            | Self::Search(_)
            | Self::NotUtf8 { .. }
            | Self::New(_)
            | Self::NoHomeDirectory
            | Self::Merge(_)
            | Self::PinnedClock(_)
            | Self::Interrupted => true,
        }
    }

    /// Returns a remedy when the CLI can suggest one.
    pub(crate) fn hint(&self) -> Option<String> {
        // A repository can supply a link target containing control characters.
        let link_hint = |target: &Path, action: &str| {
            format!(
                "this link leads to {}; if you made it, {action}",
                path::py_repr(target)
            )
        };
        let hint = match self {
            Self::NoHomeDirectory => {
                "pass `--project` to install into the current directory".to_owned()
            }
            Self::LinkSkills(LinkSkillsError::ReadSource(_)) => {
                "`--link` works only for a binary built in a development clone; run `install` \
                without it to copy the skill"
                    .to_owned()
            }
            Self::Config(ConfigError::TrackedLink { .. }) => {
                "share a folder or file through a symlink git does not track".to_owned()
            }
            Self::ProjectLink(ProjectLinkError::TrackedPathLink { target, .. }) => {
                link_hint(target, "enter its folder with `cd -P`")
            }
            Self::ProjectLink(ProjectLinkError::TrackedLink { target, .. }) => link_hint(
                target,
                "share the folder through a symlink git does not track",
            ),
            Self::LinkedWiki(LinkedWikiError::TrackedPathLink { target, .. }) => link_hint(
                target,
                "name the wiki by its real path, or enter its folder with `cd -P`",
            ),
            Self::LinkedWiki(LinkedWikiError::TrackedLink { .. }) => {
                "share a folder through a symlink git does not track".to_owned()
            }
            #[cfg(feature = "probe")]
            Self::Stdin(_) => return None,
            Self::Usage(_)
            | Self::Write(_)
            | Self::InstallSkills(_)
            | Self::LinkSkills(_)
            | Self::ProjectLink(_)
            | Self::EmptyPath
            | Self::ExclusiveOptions { .. }
            | Self::JsonWithOutputMode
            | Self::InvalidSlice { .. }
            | Self::BelowBound { .. }
            | Self::InvalidOptionValue { .. }
            | Self::InvalidDate(_)
            | Self::ResolveWiki(_)
            | Self::ResolveRoot(_)
            | Self::RefuseInit(_)
            | Self::InvalidSettings { .. }
            | Self::SettingsNotObject
            | Self::Init(_)
            | Self::Config(_)
            | Self::LinkedWiki(_)
            | Self::MergeDriver(_)
            | Self::ReadEntry(_)
            | Self::Match(_)
            | Self::Map(_)
            | Self::Update(_)
            | Self::Lint(_)
            | Self::Search(_)
            | Self::NotUtf8 { .. }
            | Self::New(_)
            | Self::Merge(_)
            | Self::PinnedClock(_)
            | Self::Threads(_)
            | Self::WatchSignals(_)
            | Self::Interrupted => return None,
        };
        Some(hint)
    }
}

impl From<Interrupted> for CommandError {
    fn from(_: Interrupted) -> Self {
        Self::Interrupted
    }
}

/// Maps a core error to its command variant while keeping interrupts
/// visible to the signal handler. For example, `from_interruptible!(MapError, Map)`.
macro_rules! from_interruptible {
    ($inner:ident, $variant:ident) => {
        impl From<$inner> for CommandError {
            fn from(error: $inner) -> Self {
                match error {
                    $inner::Interrupted(_) => Self::Interrupted,
                    error => Self::$variant(error),
                }
            }
        }
    };
}

from_interruptible!(ResolveRootError, ResolveRoot);
from_interruptible!(InitError, Init);
from_interruptible!(ConfigError, Config);
from_interruptible!(ProjectLinkError, ProjectLink);
from_interruptible!(LinkedWikiError, LinkedWiki);
from_interruptible!(MergeDriverError, MergeDriver);
from_interruptible!(ResolveWikiError, ResolveWiki);
from_interruptible!(ReadEntryError, ReadEntry);
from_interruptible!(MatchError, Match);
from_interruptible!(MapError, Map);
from_interruptible!(UpdateError, Update);
from_interruptible!(NewError, New);
from_interruptible!(SearchError, Search);
from_interruptible!(RunChildError, Merge);
from_interruptible!(LintError, Lint);
