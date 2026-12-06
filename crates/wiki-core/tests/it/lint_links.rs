//! Tests for the checks `lint` makes of a file's wikilinks: where a run of
//! files checked on several threads places a fence's notice and a guest's
//! failure, and the stop of a run.
//!
//! What the check of one file reports is held to v1's by the probe's
//! `lint_stale_links`, on the fixture families and on the pages of the
//! corpora. These tests pin what one file's check cannot show: the order a
//! run of files places what they noticed in.

use std::collections::HashSet;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::git::Git;
use wiki_core::link::LinkWikiError;
use wiki_core::link::Links;
use wiki_core::link::SharedFence;
use wiki_core::lint;
use wiki_core::lint::Issue;
use wiki_core::lint::LinkCheck;
use wiki_core::notice::Notice;
use wiki_core::root::Places;
use wiki_core::settings::Settings;
use wiki_core::walk::PatternSource;

use crate::support::TestResult;

/// The flag of a run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The flag of a run that has been asked to stop.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The settings of a wiki that names the folder `manual` beside it.
const LINKS_MANUAL: &str = r#"{"links": {"external": ["../manual"]}}"#;

/// A temporary folder that holds a wiki `w`, and the home directory its
/// questions are given.
struct Sandbox {
    _guard: TempDir,
    /// The folder, resolved.
    top: PathBuf,
    /// The home directory: a folder of the sandbox.
    home: PathBuf,
}

/// What a run of the link checks found: the line of each issue, the kind
/// of each notice, and the failure that ended it.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    /// The line of each issue, in order.
    issues: Vec<String>,
    /// The kind of each notice, in order.
    notices: Vec<&'static str>,
    /// The failure, where the run ended on one.
    failure: Option<String>,
}

impl Sandbox {
    /// Makes a sandbox that holds `files`, each a path below its folder and
    /// its text, with the folders they are in.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made, and writes the files of its tree"
    )]
    fn new(files: &[(&str, &str)]) -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let top = guard.path().canonicalize()?;
        let home = top.join("home");
        fs::create_dir(&home)?;
        for (relative, text) in files {
            let path = top.join(relative);
            fs::create_dir_all(path.parent().unwrap_or(&top))?;
            fs::write(path, text)?;
        }
        Ok(Self {
            _guard: guard,
            top,
            home,
        })
    }

    /// Makes a sandbox whose wiki `w` is the root of a repository, with a
    /// folder `guides` the walk indexes.
    fn in_repository() -> TestResult<Self> {
        let sandbox = Self::new(&[
            ("w/.wiki/settings.json", "{}"),
            ("w/_index.md", ""),
            ("w/guides/_index.md", ""),
        ])?;
        let made = git(None).run(
            &sandbox.top.join("w"),
            &["init", "-q"],
            None,
            Context::new(&RUNNING),
        )?;
        assert!(made.is_some_and(|made| made.status.success()));
        Ok(sandbox)
    }

    /// Returns the wiki's places, its home directory among them.
    fn places(&self) -> Places<'_> {
        Places {
            cwd: Ok(&self.top),
            home: Some(&self.home),
            config_dir: None,
        }
    }
}

/// Returns how a run runs git, found on `path`, or on the test's own
/// `PATH`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test finds git on its own `PATH`"
)]
fn git(path: Option<&Path>) -> Git {
    let path = path.map_or_else(
        || env::var_os("PATH").unwrap_or_default(),
        |path| path.as_os_str().to_owned(),
    );
    Git::new([(OsString::from("PATH"), path)])
}

/// Returns what `run` found.
fn found(run: Run<Vec<Issue>, LinkWikiError>) -> Found {
    let (issues, failure) = match run.result {
        Ok(issues) => (issues, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    Found {
        issues: issues.iter().map(|issue| issue.text().to_owned()).collect(),
        notices: run.notices.iter().map(Notice::kind).collect(),
        failure,
    }
}

/// Returns the paths and the prose of `files`, each below the wiki's root.
fn files<'t>(files: &[(&str, &'t str)]) -> TestResult<Vec<(RelativePath, &'t str)>> {
    files
        .iter()
        .map(|&(path, content)| Ok((RelativePath::new(path)?, content)))
        .collect()
}

/// Checks that where git cannot draw the wiki's fence, its notice comes
/// once, at the first file in the run's order whose link asks the fence and
/// after what that file noticed before it, on one thread and on four, as
/// v1's one pass emits it where it first asks the fence.
#[test_case(1; "one thread")]
#[test_case(4; "four threads")]
fn a_fence_git_cannot_draw_is_noticed_where_the_first_file_asks_it(threads: usize) -> TestResult {
    let sandbox = Sandbox::in_repository()?;
    let root = sandbox.top.join("w");
    let nowhere = sandbox.top.join("nobin");
    fs::create_dir(&nowhere)?;
    let git = git(Some(&nowhere));
    let settings = Settings::new(root.clone(), Vec::new());
    let links = Links::new(&root, settings.links()?, sandbox.places(), &[], &git);
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, false);
    let files = files(&[
        ("plain.md", "No link."),
        ("a.md", "[[missing]] then [[guides]]."),
        ("b.md", "[[guides]] again."),
    ])?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let run = pool.install(|| lint::lint_links(&check, &files, Context::new(&RUNNING)));
    let folder = "targets a folder, not a page (use [[guides/_index]])";
    let expected = Found {
        issues: vec![
            format!("a.md: Link [[guides]] {folder}"),
            format!("b.md: Link [[guides]] {folder}"),
        ],
        notices: vec!["link_stale", "git_fence_unavailable"],
        failure: None,
    };
    assert_eq!(found(run), expected);
    Ok(())
}

/// Checks that the notice of a fence that a later file's check drew is
/// placed at an earlier file in the run's order that asked it too, and not
/// again at the file that drew it.
#[test]
fn a_fence_drawn_by_a_later_file_is_noticed_at_the_earlier_one() -> TestResult {
    let sandbox = Sandbox::in_repository()?;
    let root = sandbox.top.join("w");
    let nowhere = sandbox.top.join("nobin");
    fs::create_dir(&nowhere)?;
    let git = git(Some(&nowhere));
    let settings = Settings::new(root.clone(), Vec::new());
    let links = Links::new(&root, settings.links()?, sandbox.places(), &[], &git);
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, false);
    let context = Context::new(&RUNNING);
    let first = RelativePath::new("a.md")?;
    let second = RelativePath::new("b.md")?;
    let drawn = check.lint_stale_links(&second, "[[guides]]", context);
    let asked = check.lint_stale_links(&first, "[[missing]] then [[guides]]", context);
    let mut placed = HashSet::new();
    let asked = found(asked.place(&mut placed));
    let drawn = found(drawn.place(&mut placed));
    assert_eq!(asked.notices, ["link_stale", "git_fence_unavailable"]);
    assert_eq!(drawn.notices, Vec::<&str>::new());
    Ok(())
}

/// Checks that a run ends at the first file in its order whose link needs a
/// guest wiki whose settings fail, with the notices of the files before it,
/// as v1 raises where its one pass first needs the guest.
#[test_case(1; "one thread")]
#[test_case(4; "four threads")]
fn a_guest_whose_settings_fail_ends_the_run_at_the_first_file_that_needs_it(
    threads: usize,
) -> TestResult {
    let sandbox = Sandbox::new(&[
        ("w/.wiki/settings.json", LINKS_MANUAL),
        ("w/_index.md", ""),
        ("manual/.wiki/settings.json", "{"),
        ("manual/guides/_index.md", ""),
    ])?;
    let root = sandbox.top.join("w");
    let git = git(None);
    let settings = Settings::new(root.clone(), Vec::new());
    let links = Links::new(&root, settings.links()?, sandbox.places(), &[], &git);
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, false);
    let files = files(&[
        ("a.md", "[[missing]]"),
        ("b.md", "[[other]] then [[../manual/guides]]"),
        ("c.md", "[[../manual/guides]] and [[gone]]"),
    ])?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let run = pool.install(|| lint::lint_links(&check, &files, Context::new(&RUNNING)));
    let found = found(run);
    assert_eq!(found.notices, ["link_stale", "link_stale"]);
    let failure = found.failure.unwrap_or_default();
    assert!(
        failure.starts_with("links.external wiki '../manual': Malformed JSON"),
        "{failure}"
    );
    Ok(())
}

/// Checks that a run asked to stop checks no file and ends as interrupted.
#[test]
fn a_run_asked_to_stop_checks_no_file() -> TestResult {
    let sandbox = Sandbox::new(&[("w/.wiki/settings.json", "{}"), ("w/_index.md", "")])?;
    let root = sandbox.top.join("w");
    let git = git(None);
    let settings = Settings::new(root.clone(), Vec::new());
    let links = Links::new(&root, settings.links()?, sandbox.places(), &[], &git);
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, false);
    let files = files(&[("a.md", "[[missing]]")])?;
    let run = lint::lint_links(&check, &files, Context::new(&STOPPED));
    assert!(matches!(run.result, Err(LinkWikiError::Interrupted(_))));
    assert!(run.notices.is_empty());
    Ok(())
}
