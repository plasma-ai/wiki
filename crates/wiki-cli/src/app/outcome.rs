//! What a command returns: its own answer, or the failure the binary reports.

use std::io;

use wiki_core::Interrupted;
use wiki_core::root::ResolveWikiError;
use wiki_core::skill::InstallSkillsError;
use wiki_core::skill::LinkSkillsError;

use crate::app::clock::PinnedClockError;
use crate::app::output::WriteError;
use crate::app::probe::ReadStdinError;
use crate::app::threads::ThreadsError;

/// A command's own answer, which the exit status reports.
#[derive(Debug)]
#[must_use]
pub(crate) enum CommandOutcome {
    /// The command did what was asked, or its answer is yes.
    Success,
    /// The command's answer is no.
    #[expect(dead_code, reason = "no command of the binary answers no")]
    Negative,
}

/// Every failure the binary reports, one variant per kind.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CommandError {
    /// The command line is not one the parser takes, or names no command;
    /// the parser's own message reports it.
    #[error(transparent)]
    Usage(clap::Error),
    /// A write of what the parser answers itself, help or the version,
    /// failed.
    #[error(transparent)]
    Answer(WriteError),
    /// A write to stdout or stderr failed.
    #[error(transparent)]
    Write(#[from] WriteError),
    /// A read of stdin failed.
    #[error(transparent)]
    Stdin(#[from] ReadStdinError),
    /// The bundled skills could not be installed.
    #[error(transparent)]
    InstallSkills(#[from] InstallSkillsError),
    /// The skills of the development clone could not be linked.
    #[error(transparent)]
    LinkSkills(#[from] LinkSkillsError),
    /// `--path` is given an empty value, which v1 refuses as a value its
    /// parser takes and its command does not, in its parser's words.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no command of the binary takes `--path` yet")
    )]
    #[error("Invalid value: --path must not be empty.")]
    EmptyPath,
    /// The wiki a command runs on is not found, or is refused.
    #[error(transparent)]
    ResolveWiki(ResolveWikiError),
    /// The environment names no home directory.
    #[error("cannot find the home directory, because `HOME` is not set")]
    NoHomeDirectory,
    /// `WIKI_FREEZE_TIME` holds no instant v1 takes.
    #[error(transparent)]
    PinnedClock(#[from] PinnedClockError),
    /// The engine's thread pool could not be built.
    #[error(transparent)]
    Threads(#[from] ThreadsError),
    /// SIGINT and SIGTERM could not be watched.
    #[error("cannot watch for signals")]
    WatchSignals(#[source] io::Error),
    /// A signal asked the run to stop.
    #[error("the run was asked to stop")]
    Interrupted,
}

impl From<Interrupted> for CommandError {
    fn from(_: Interrupted) -> Self {
        Self::Interrupted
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
