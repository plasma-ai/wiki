//! The one step that finds the wiki a command runs on, which every command
//! that runs on a wiki calls.

use std::path::Path;
use std::path::PathBuf;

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

/// The wiki a command runs on: its root, and the notices its resolution
/// printed, which `lint --json` reports among its notes.
#[derive(Debug)]
pub(crate) struct Resolved {
    /// The wiki's root, resolved.
    pub(crate) root: PathBuf,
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
    let root = result?;
    Ok(Resolved { root, notices })
}

/// Refuses, before a command's first write, a symlink git tracks, or one git
/// cannot tell of, on a path the command names its wiki at `root` by, `path`
/// being its `--path`, or where it writes in `.wiki`, as `writes` says
/// ([`tracked::refuse_linked_wiki`]), as v1's command does. The working
/// folder counts as the shell reached it, where `PWD` names it.
/// `links` keeps each repository's links for the run.
pub(crate) fn refuse_linked(
    config: &Config,
    path: Option<&Path>,
    root: &Path,
    writes: Writes,
    links: &TrackedLinks<'_>,
) -> Result<(), CommandError> {
    let places = Places {
        cwd: config.cwd.as_deref(),
        home: config.user_home.as_deref(),
    };
    let named = root::named_paths(path, root, &places, config.pwd.as_deref())?;
    tracked::refuse_linked_wiki(links, &named, root, writes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use tempfile::TempDir;
    use wiki_core::git::Git;

    use super::*;

    /// Checks that only an empty `--path` is refused, and with v1's words.
    #[test]
    fn an_empty_path_is_refused_and_no_path_is_not() {
        let refused = refuse_empty_path(Some(Path::new("")));
        assert_eq!(
            refused.map_err(|error| error.to_string()),
            Err("Invalid value: --path must not be empty.".to_owned())
        );
        assert!(refuse_empty_path(Some(Path::new("wiki"))).is_ok());
        assert!(refuse_empty_path(None).is_ok());
    }

    /// Checks that the resolution keeps the notices it printed, and that a
    /// failure follows them.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves and populates its own temporary directory"
    )]
    fn resolution_keeps_its_notices_and_fails_after_them() -> anyhow::Result<()> {
        let folder = TempDir::new()?;
        let top = folder.path().canonicalize()?;
        let wiki = top.join("wiki");
        fs::create_dir(&wiki)?;
        fs::write(wiki.join("_index.md"), "x\n")?;
        let config = config(&top);
        let mut output = Output::new(Arc::default())?;
        let running = AtomicBool::new(false);
        let context = Context::new(&running);

        let resolved = resolve(&mut output, &config, Some(&wiki), Inside::Resolve, context)?;
        assert_eq!(resolved.root, wiki);
        let texts: Vec<String> = resolved.notices.iter().map(Notice::description).collect();
        assert_eq!(
            texts,
            [format!(
                "{}: .wiki/settings.json missing; restore it from git, or run `wiki update` to recreate it with default settings",
                wiki.display()
            )]
        );

        fs::create_dir(wiki.join(".wiki"))?;
        fs::write(wiki.join(".wiki/wiki.py"), "")?;
        let refused = resolve(&mut output, &config, Some(&wiki), Inside::Resolve, context);
        assert!(matches!(
            refused,
            Err(CommandError::ResolveWiki(root::ResolveWikiError::Hook { path }))
                if path == PathBuf::from(&wiki).join(".wiki/wiki.py")
        ));
        Ok(())
    }

    /// Checks that a resolution asked to stop during a walk below a folder
    /// is the run's interrupt, not a wiki that is not found.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves its temporary folder as the engine does"
    )]
    fn an_interrupted_resolution_is_the_runs_interrupt() -> anyhow::Result<()> {
        let folder = TempDir::new()?;
        let top = folder.path().canonicalize()?;
        let config = config(&top);
        let mut output = Output::new(Arc::default())?;
        let stopped = AtomicBool::new(true);

        let resolved = resolve(
            &mut output,
            &config,
            None,
            Inside::Resolve,
            Context::new(&stopped),
        );
        assert!(
            matches!(resolved, Err(CommandError::Interrupted)),
            "{resolved:?}"
        );
        Ok(())
    }

    /// Returns a configuration whose home and working folder are `top`.
    fn config(top: &Path) -> Config {
        Config {
            user_home: Some(top.to_path_buf()),
            trace: None,
            tzpath: Vec::new(),
            #[cfg(feature = "probe")]
            temp: top.to_path_buf(),
            cwd: Ok(top.to_path_buf()),
            pwd: None,
            freeze_time: None,
            git: Git::new([]),
            threads: None,
            timings: None,
            env: Vec::new(),
        }
    }
}
