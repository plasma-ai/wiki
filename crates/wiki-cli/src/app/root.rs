//! The one step that finds the wiki a command runs on, which every command
//! that runs on a wiki calls.

use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::notice::Notice;
use wiki_core::root;
use wiki_core::root::Inside;
use wiki_core::root::Places;
use wiki_core::tracked;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;

use crate::app::outcome::CommandError;
use crate::app::output::Output;
use crate::config::Config;

// A doc comment here would replace the help of the command it is flattened
// into.
#[derive(Debug, Args)]
pub(crate) struct RootArgs {
    // An empty value is taken, so the command refuses it in v1's words.
    #[arg(
        long,
        value_parser = OsStringValueParser::new().map(PathBuf::from),
        help = "Wiki root directory. Defaults to the enclosing wiki root (the \
            ancestor declaring .wiki/settings.json, else the outermost _index.md \
            chain), else {cwd}/wiki/"
    )]
    path: Option<PathBuf>,
}

impl RootArgs {
    /// Returns the root path, rejecting an empty value before other option checks.
    pub(crate) fn checked_path(&self) -> Result<Option<&Path>, CommandError> {
        let path = self.path.as_deref();
        refuse_empty_path(path)?;
        Ok(path)
    }
}

/// The wiki a command runs on: its root, and the notices its resolution
/// printed, which `lint --json` reports among its notes.
#[derive(Debug)]
pub(crate) struct Resolved {
    /// The wiki's root, resolved.
    pub(crate) root: PathBuf,
    /// The paths the command reached it by, before resolving links.
    named: Vec<PathBuf>,
    /// The notices of the resolution, in the order they were printed.
    pub(crate) notices: Vec<Notice>,
}

/// Refuses an empty `--path`, which a command checks before anything else
/// it checks, as v1 does.
///
/// An empty value taken as no `--path` would send a script whose variable is
/// unset (`--path "$WIKI"`) to whichever wiki the working folder resolves to.
pub(crate) fn refuse_empty_path(path: Option<&Path>) -> Result<(), CommandError> {
    match path {
        Some(path) if path.as_os_str().is_empty() => Err(CommandError::EmptyPath),
        _ => Ok(()),
    }
}

/// Finds the wiki a command runs on, from its `--path` or from the working
/// folder, and prints each notice of the resolution on stderr, as v1
/// streams each when it is emitted.
///
/// `inside` says what becomes of a path inside a wiki: it resolves to the
/// wiki's root, or, for a command whose argument names a file to write, it
/// is refused. A wiki with a hook is refused after its notices are printed.
/// `context` stops the walks below a folder that the resolution may need.
pub(crate) fn resolve(
    output: &mut Output,
    config: &Config,
    path: Option<&Path>,
    inside: Inside,
    context: Context<'_>,
) -> Result<Resolved, CommandError> {
    let places = Places {
        cwd: config.cwd.as_deref(),
        home: config.user_home.as_deref(),
    };
    let Run { result, notices } = root::resolve_wiki(path, &[], inside, &places, context);
    for notice in &notices {
        output.event(notice)?;
    }
    let wiki = result?;
    let named = root::named_paths(path, &wiki.selected, &places, config.pwd.as_deref())?;
    Ok(Resolved {
        root: wiki.root,
        named,
        notices,
    })
}

impl Resolved {
    /// Refuses a link git tracks or cannot check on the way to the wiki
    /// or where the command writes in `.wiki`. The working folder counts
    /// as the shell reached it, where `PWD` names it.
    pub(crate) fn refuse_linked(
        &self,
        writes: Writes,
        links: &TrackedLinks<'_>,
    ) -> Result<(), CommandError> {
        tracked::refuse_linked_wiki(links, &self.named, &self.root, writes)?;
        Ok(())
    }
}
