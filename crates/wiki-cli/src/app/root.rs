//! Wiki discovery and the paths a command must check before writing.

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
use wiki_core::root::ResolveRootError;
use wiki_core::tracked;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_pytext::codec;

use crate::app::outcome::CommandError;
use crate::app::output::Output;
use crate::config::Config;

// A doc comment here would replace the help of the command it is flattened
// into.
#[derive(Debug, Args)]
pub(crate) struct RootArgs {
    // The command supplies the diagnostic for an empty path.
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

/// A resolved wiki and the notices that `lint --json` includes in its notes.
#[derive(Debug)]
pub(crate) struct Resolved {
    /// The wiki's root, resolved.
    pub(crate) root: PathBuf,
    /// The paths the command reached it by, before resolving links.
    named: Vec<PathBuf>,
    /// The notices of the resolution, in the order they were printed.
    pub(crate) notices: Vec<Notice>,
}

/// Rejects an empty `--path "$WIKI"` before discovery can select a different wiki.
pub(crate) fn refuse_empty_path(path: Option<&Path>) -> Result<(), CommandError> {
    match path {
        Some(path) if path.as_os_str().is_empty() => Err(CommandError::EmptyPath),
        _ => Ok(()),
    }
}

/// Returns the working directory or its deferred lookup error.
pub(super) fn cwd(config: &Config) -> Result<&Path, ResolveRootError> {
    config
        .cwd
        .as_deref()
        .map_err(|error| ResolveRootError::Cwd {
            text: codec::os_error_text(error),
        })
}

/// Resolves the wiki and prints discovery notices even when resolution fails.
///
/// Commands that name a file to write can refuse a path inside the wiki.
/// Resolving it to the root would redirect the write.
pub(crate) fn resolve(
    output: &mut Output,
    config: &Config,
    path: Option<&Path>,
    inside: Inside,
    context: Context<'_>,
) -> Result<Resolved, CommandError> {
    let places = config.places();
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
    /// Rejects tracked or unverifiable symlinks on the way to the wiki and
    /// its write targets, including links in the shell's logical `PWD`.
    pub(crate) fn refuse_linked(
        &self,
        writes: Writes,
        links: &TrackedLinks<'_>,
    ) -> Result<(), CommandError> {
        tracked::refuse_linked_wiki(links, &self.named, &self.root, writes)?;
        Ok(())
    }
}
