//! What a command returns: its own answer, or the failure the binary reports.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt as _;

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

/// A command's own answer, which the exit status reports.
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

/// Every failure the binary reports, one variant per kind.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CommandError {
    /// The command line is not one the parser takes, or names no command;
    /// the parser's own message reports it.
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
    /// The skills of the development clone could not be linked.
    #[error(transparent)]
    LinkSkills(#[from] LinkSkillsError),
    /// A project install would write the skill through a symlink git tracks,
    /// or one git cannot tell of.
    #[error(transparent)]
    ProjectLink(ProjectLinkError),
    /// `--path` is given an empty value, which v1 refuses as a value its
    /// parser takes and its command does not, in its parser's words.
    #[error("Invalid value: --path must not be empty.")]
    EmptyPath,
    /// Two options that exclude each other are given together, which v1
    /// refuses in its parser's words.
    #[error("Invalid value: {first} and {second} are mutually exclusive.")]
    ExclusiveOptions {
        /// The option v1 checks first.
        first: &'static str,
        /// The other.
        second: &'static str,
    },
    /// `--json` is given with `--full` or `--count`, which v1 refuses in its
    /// parser's words.
    #[error("Invalid value: --json cannot combine with --full/--count.")]
    JsonWithOutputMode,
    /// A slice option is given a value that is no slice, which v1 refuses in
    /// its parser's words.
    #[error(
        "Invalid value: Invalid slice format: {} (expected n:m, n:, or :m).",
        repr::py_repr_code_points(codec::decode_surrogateescape(.value.as_bytes()))
    )]
    InvalidSlice {
        /// The value, as given.
        value: OsString,
    },
    /// A number option is given a value below the least it takes, which v1
    /// refuses in its parser's words.
    #[error("Invalid value: {option} must be >= {bound}.")]
    BelowBound {
        /// The option.
        option: &'static str,
        /// The least value it takes.
        bound: i64,
    },
    /// The wiki a command runs on is not found, or is refused.
    #[error(transparent)]
    ResolveWiki(ResolveWikiError),
    /// The root `init` is given cannot be resolved.
    #[error(transparent)]
    ResolveRoot(ResolveRootError),
    /// `init` is given a root inside a wiki, or the home directory.
    #[error(transparent)]
    RefuseInit(#[from] RefuseInitError),
    /// `--settings` is no JSON a settings file may hold, which v1 refuses in
    /// its parser's words.
    #[error("Invalid value: --settings must be valid JSON ({reason}).")]
    InvalidSettings {
        /// Why the strict reader refuses it.
        reason: String,
    },
    /// `--settings` is JSON that is no object, which v1 refuses in its
    /// parser's words.
    #[error("Invalid value: --settings must be a JSON object.")]
    SettingsNotObject,
    /// The wiki `init` makes cannot be made.
    #[error(transparent)]
    Init(InitError),
    /// The Obsidian config cannot be installed.
    #[error(transparent)]
    Config(ConfigError),
    /// A command that writes in the wiki would write through a symlink git
    /// tracks, or one git cannot tell of.
    #[error(transparent)]
    LinkedWiki(LinkedWikiError),
    /// git's merge driver cannot be wired.
    #[error(transparent)]
    MergeDriver(MergeDriverError),
    /// The entry `read` is given is not found, or cannot be read.
    #[error(transparent)]
    ReadEntry(ReadEntryError),
    /// The lines `match` searches cannot be searched.
    #[error(transparent)]
    Match(MatchError),
    /// The tree `map` draws cannot be drawn.
    #[error(transparent)]
    Map(MapError),
    /// The files `update` would change cannot be found.
    #[error(transparent)]
    Update(UpdateError),
    /// The issues `lint` reports cannot be found.
    #[error(transparent)]
    Lint(LintError),
    /// The pages `search` ranks cannot be found.
    #[error(transparent)]
    Search(SearchError),
    /// An argument that lands in a file is not UTF-8, which v1 refuses as a
    /// value its parser takes and its command does not, in its parser's
    /// words.
    #[error("Invalid value: {option} is not valid UTF-8.")]
    NotUtf8 {
        /// The argument, as v1 names it.
        option: &'static str,
    },
    /// The index `new` writes cannot be written, or its sweep fails.
    #[error(transparent)]
    New(NewError),
    /// Neither `HOME` nor the user database names a home directory, or
    /// `HOME` is `~`, as `pathlib` words it.
    #[error("Could not determine home directory.")]
    NoHomeDirectory,
    /// The merge the merge driver runs cannot be started or run.
    #[error(transparent)]
    Merge(RunChildError),
    /// `WIKI_FREEZE_TIME` holds no instant v1 takes.
    #[error(transparent)]
    PinnedClock(#[from] PinnedClockError),
    /// The engine's thread pool could not be built.
    #[error(transparent)]
    Threads(#[from] ThreadsError),
    /// The signals that stop a run could not be watched.
    #[error("cannot watch for signals")]
    WatchSignals(#[source] io::Error),
    /// A signal asked the run to stop.
    #[error("the run was asked to stop")]
    Interrupted,
}

impl CommandError {
    /// Returns whether v1 reports this failure too, so its message, its own
    /// and each cause's after it, prints whole on its line, as v1 prints it.
    /// A failure only the binary has gives each cause a line of its own.
    pub(crate) fn reported_by_v1(&self) -> bool {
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

    /// Returns the remedies the command line knows for this failure, which
    /// print after it, each on a `hint:` line. The remedy for a link git
    /// tracks on the path that names the wiki names where the link leads, as
    /// a clone's committed link leads where the clone chose, and shows it as
    /// Python's `repr` does, as the clone chose its text too.
    pub(crate) fn hints(&self) -> Vec<String> {
        let fixed: &[&str] = match self {
            Self::NoHomeDirectory => &["pass `--project` to install into the current directory"],
            Self::LinkSkills(LinkSkillsError::ReadSource(_)) => &[
                "`--link` works only for a binary built in a development clone; run `install` without it to copy the skill",
            ],
            Self::Config(ConfigError::TrackedLink { .. }) => {
                &["share a folder or file through a symlink git does not track"]
            }
            Self::ProjectLink(ProjectLinkError::TrackedPathLink { target, .. }) => {
                return vec![format!(
                    "this link leads to {}; if you made it, enter its folder with `cd -P`",
                    path::py_repr(target)
                )];
            }
            Self::ProjectLink(ProjectLinkError::TrackedLink { target, .. }) => {
                return vec![format!(
                    "this link leads to {}; if you made it, share the folder through a symlink \
                    git does not track",
                    path::py_repr(target)
                )];
            }
            Self::LinkedWiki(LinkedWikiError::TrackedPathLink { target, .. }) => {
                return vec![format!(
                    "this link leads to {}; if you made it, name the wiki by its real path, or \
                    enter its folder with `cd -P`",
                    path::py_repr(target)
                )];
            }
            Self::LinkedWiki(LinkedWikiError::TrackedLink { .. }) => {
                &["share a folder through a symlink git does not track"]
            }
            #[cfg(feature = "probe")]
            Self::Stdin(_) => &[],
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
            | Self::Interrupted => &[],
        };
        fixed.iter().map(|&hint| hint.to_owned()).collect()
    }
}

impl From<Interrupted> for CommandError {
    fn from(_: Interrupted) -> Self {
        Self::Interrupted
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<ResolveRootError> for CommandError {
    fn from(error: ResolveRootError) -> Self {
        match error {
            ResolveRootError::Interrupted(_) => Self::Interrupted,
            error => Self::ResolveRoot(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<InitError> for CommandError {
    fn from(error: InitError) -> Self {
        match error {
            InitError::Interrupted(_) => Self::Interrupted,
            error => Self::Init(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<ConfigError> for CommandError {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::Interrupted(_) => Self::Interrupted,
            error => Self::Config(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<ProjectLinkError> for CommandError {
    fn from(error: ProjectLinkError) -> Self {
        match error {
            ProjectLinkError::Interrupted(_) => Self::Interrupted,
            error => Self::ProjectLink(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<LinkedWikiError> for CommandError {
    fn from(error: LinkedWikiError) -> Self {
        match error {
            LinkedWikiError::Interrupted(_) => Self::Interrupted,
            error => Self::LinkedWiki(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<MergeDriverError> for CommandError {
    fn from(error: MergeDriverError) -> Self {
        match error {
            MergeDriverError::Interrupted(_) => Self::Interrupted,
            error => Self::MergeDriver(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<ResolveWikiError> for CommandError {
    fn from(error: ResolveWikiError) -> Self {
        match error {
            ResolveWikiError::Interrupted(_) => Self::Interrupted,
            error => Self::ResolveWiki(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<ReadEntryError> for CommandError {
    fn from(error: ReadEntryError) -> Self {
        match error {
            ReadEntryError::Interrupted(_) => Self::Interrupted,
            error => Self::ReadEntry(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<MatchError> for CommandError {
    fn from(error: MatchError) -> Self {
        match error {
            MatchError::Interrupted(_) => Self::Interrupted,
            error => Self::Match(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<MapError> for CommandError {
    fn from(error: MapError) -> Self {
        match error {
            MapError::Interrupted(_) => Self::Interrupted,
            error => Self::Map(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<UpdateError> for CommandError {
    fn from(error: UpdateError) -> Self {
        match error {
            UpdateError::Interrupted(_) => Self::Interrupted,
            error => Self::Update(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<NewError> for CommandError {
    fn from(error: NewError) -> Self {
        match error {
            NewError::Interrupted(_) => Self::Interrupted,
            error => Self::New(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<SearchError> for CommandError {
    fn from(error: SearchError) -> Self {
        match error {
            SearchError::Interrupted(_) => Self::Interrupted,
            error => Self::Search(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<RunChildError> for CommandError {
    fn from(error: RunChildError) -> Self {
        match error {
            RunChildError::Interrupted(_) => Self::Interrupted,
            error => Self::Merge(error),
        }
    }
}

/// The engine's interrupt is the run's own, [`CommandError::Interrupted`].
impl From<LintError> for CommandError {
    fn from(error: LintError) -> Self {
        match error {
            LintError::Interrupted(_) => Self::Interrupted,
            error => Self::Lint(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use wiki_core::PathError;
    use wiki_core::sweep::SweepError;

    use super::*;

    /// Checks that the failures of `install` whose remedy the command line
    /// knows name it, and that other failures name none.
    #[test]
    fn a_failure_names_the_remedy_the_command_line_knows() {
        let unread = || PathError {
            path: PathBuf::from("skills"),
            source: io::Error::other("gone"),
        };
        let cases = [
            (CommandError::NoHomeDirectory, "--project"),
            (
                CommandError::LinkSkills(LinkSkillsError::ReadSource(unread())),
                "without it",
            ),
            (
                CommandError::ProjectLink(ProjectLinkError::TrackedPathLink {
                    path: PathBuf::from("/clone/proj"),
                    target: PathBuf::from("/decoy"),
                }),
                "leads to '/decoy'; if you made it, enter its folder with `cd -P`",
            ),
            (
                CommandError::ProjectLink(ProjectLinkError::TrackedLink {
                    path: PathBuf::from(".claude"),
                    target: PathBuf::from("/shared"),
                }),
                "leads to '/shared'; if you made it, share the folder",
            ),
            (
                CommandError::LinkedWiki(LinkedWikiError::TrackedPathLink {
                    path: PathBuf::from("/home/work"),
                    target: PathBuf::from("/ext/work"),
                }),
                "leads to '/ext/work'; if you made it, name the wiki by its real path",
            ),
            (
                CommandError::LinkedWiki(LinkedWikiError::TrackedLink {
                    path: PathBuf::from(".wiki"),
                }),
                "symlink git does not track",
            ),
        ];
        for (error, remedy) in cases {
            let hints = error.hints();
            assert!(hints.len() == 1 && hints[0].contains(remedy), "{error:?}");
        }
        assert!(CommandError::EmptyPath.hints().is_empty());
        assert!(
            CommandError::LinkSkills(LinkSkillsError::PrepareDirectory(unread()))
                .hints()
                .is_empty()
        );
    }

    /// Checks that an interrupt from the engine's steps of `init` and
    /// `config` becomes the run's own, which ends by the signal, and that
    /// any other failure keeps its step's variant.
    #[test]
    fn an_interrupt_from_the_setup_steps_is_the_runs_own() {
        let stopped = [
            CommandError::from(ResolveRootError::Interrupted(Interrupted)),
            CommandError::from(InitError::Interrupted(Interrupted)),
            CommandError::from(ConfigError::Interrupted(Interrupted)),
            CommandError::from(LinkedWikiError::Interrupted(Interrupted)),
            CommandError::from(ProjectLinkError::Interrupted(Interrupted)),
            CommandError::from(MergeDriverError::Interrupted(Interrupted)),
        ];
        for error in stopped {
            assert!(matches!(error, CommandError::Interrupted), "{error:?}");
        }
        assert!(matches!(
            CommandError::from(ResolveRootError::NotFound),
            CommandError::ResolveRoot(_)
        ));
        assert!(matches!(
            CommandError::from(InitError::Sweep(SweepError::LegacyLayout)),
            CommandError::Init(_)
        ));
        assert!(matches!(
            CommandError::from(ConfigError::Settings(SweepError::LegacyLayout)),
            CommandError::Config(_)
        ));
        let unchecked = LinkedWikiError::UncheckedLink {
            path: PathBuf::from(".wiki"),
            failure: "git was not found".to_owned(),
        };
        assert!(matches!(
            CommandError::from(unchecked),
            CommandError::LinkedWiki(_)
        ));
        let unchecked = ProjectLinkError::UncheckedLink {
            path: PathBuf::from(".claude"),
            failure: "git was not found".to_owned(),
        };
        assert!(matches!(
            CommandError::from(unchecked),
            CommandError::ProjectLink(_)
        ));
        let failed = RunChildError::Io(io::Error::other("no git"));
        assert!(matches!(
            CommandError::from(MergeDriverError::Git(failed)),
            CommandError::MergeDriver(_)
        ));
    }
}
