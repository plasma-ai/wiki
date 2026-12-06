//! Tests for the checks `lint` makes of a file's wikilinks: the verdict of
//! each kind of link on one file's prose, as v1 gives it, where a run of
//! files checked on several threads places a fence's notice and a guest's
//! failure, and the stop of a run.
//!
//! The probe's `lint_stale_links` holds the check of one file to v1's on
//! the fixture families and on the pages of the corpora; the verdict table
//! here states one link of each kind, with v1's answer for it.

use std::collections::HashSet;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::symlink;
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
use wiki_core::lint::IssueValue;
use wiki_core::lint::LinkCheck;
use wiki_core::notice::Notice;
use wiki_core::root::Places;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support::TestResult;

/// The flag of a run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The flag of a run that has been asked to stop.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The settings of a wiki that names the folder `manual` beside it.
const LINKS_MANUAL: &str = r#"{"links": {"external": ["../manual"]}}"#;

/// The tree of the verdict table: a wiki `w` that names the guest wiki
/// `manual` and the absent folder `gone` beside it, with a folder `guides`
/// the walk indexes and a folder `manual` of its own.
const VERDICT_TREE: &[(&str, &str)] = &[
    (
        "w/.wiki/settings.json",
        r#"{"links": {"external": ["../manual", "../gone"]}}"#,
    ),
    ("w/_index.md", ""),
    ("w/notes.md", ""),
    ("w/guides/_index.md", ""),
    ("w/guides/setup.md", ""),
    ("w/manual/x.md", ""),
    ("manual/.wiki/settings.json", "{}"),
    ("manual/_index.md", ""),
    ("manual/topics/_index.md", ""),
    ("manual/topics/a.md", ""),
];

/// An issue as v1 gives it: its kind, its line and its fields after the
/// path, `{top}` standing for the sandbox's folder and `{up}` for enough
/// `../` parts to climb past the file system's root.
type Expected = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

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

/// Returns the kind, the line and the fields after the path of `issue`.
fn issue_parts(issue: &Issue) -> (&'static str, String, Vec<(&'static str, String)>) {
    let fields = issue
        .fields()
        .iter()
        .map(|(name, value)| match value {
            IssueValue::Text(text) => (*name, text.clone()),
            value => (*name, format!("{value:?}")),
        })
        .collect();
    (issue.kind().name(), issue.text().to_owned(), fields)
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

/// Checks the verdict of each kind of link on one file's prose, with v1's
/// lines and fields: the issue of each kind with its fix and without, each
/// rung of a stale link's fix, a repeat of each kind and the links passed
/// over, and a stale link under `lint.strict`.
#[test_case(
    "page.md",
    "[[{top}/w/notes]] and [[{top}/w/nothing]]",
    false,
    &[
        (
            "absolute_link",
            "page.md: Link [[{top}/w/notes]] points inside the wiki through an absolute path (use [[notes]])",
            &[("target", "{top}/w/notes"), ("canonical", "notes")],
        ),
        (
            "absolute_link",
            "page.md: Link [[{top}/w/nothing]] points inside the wiki through an absolute path",
            &[("target", "{top}/w/nothing")],
        ),
    ],
    &[];
    "absolute links with a fix and without"
)]
#[test_case(
    "page.md",
    "[[./notes]] [[guides/../notes#top|N]] [[./nothing]]",
    false,
    &[
        (
            "relative_link",
            "page.md: Link [[./notes]] points inside the wiki through './' or '../' (use [[notes]])",
            &[("target", "./notes"), ("canonical", "notes")],
        ),
        (
            "relative_link",
            "page.md: Link [[guides/../notes#top|N]] points inside the wiki through './' or '../' (use [[notes#top|N]])",
            &[("target", "guides/../notes#top"), ("canonical", "notes#top")],
        ),
        (
            "relative_link",
            "page.md: Link [[./nothing]] points inside the wiki through './' or '../'",
            &[("target", "./nothing")],
        ),
    ],
    &[];
    "relative links read from the root"
)]
#[test_case(
    "guides/page.md",
    "[[./setup]] [[../manual/x]]",
    false,
    &[
        (
            "relative_link",
            "guides/page.md: Link [[./setup]] points inside the wiki through './' or '../' (use [[guides/setup]])",
            &[("target", "./setup"), ("canonical", "guides/setup")],
        ),
        (
            "relative_link",
            "guides/page.md: Link [[../manual/x]] points inside the wiki through './' or '../' (use [[manual/x]])",
            &[("target", "../manual/x"), ("canonical", "manual/x")],
        ),
    ],
    &[];
    "relative links read from the page's folder"
)]
#[test_case(
    "page.md",
    "[[guides]] [[guides#top|G]] [[guides\\|T]] [[../manual/topics]]",
    false,
    &[
        (
            "directory_link",
            "page.md: Link [[guides]] targets a folder, not a page (use [[guides/_index]])",
            &[("target", "guides"), ("canonical", "guides/_index")],
        ),
        (
            "directory_link",
            "page.md: Link [[guides#top|G]] targets a folder, not a page (use [[guides/_index#top|G]])",
            &[("target", "guides#top"), ("canonical", "guides/_index#top")],
        ),
        (
            "directory_link",
            "page.md: Link [[../manual/topics]] targets a folder, not a page (use [[../manual/topics/_index]])",
            &[("target", "../manual/topics"), ("canonical", "../manual/topics/_index")],
        ),
    ],
    &[];
    "directory links in the wiki and in a guest"
)]
#[test_case(
    "guides/page.md",
    "[[../notes]] [[../elsewhere/x]] [[..]]",
    false,
    &[
        (
            "outside_link",
            "guides/page.md: Link [[../notes]] points outside every links.external folder (add '..' to links.external in .wiki/settings.json to allow it, or use [[notes]])",
            &[("target", "../notes"), ("folder", ".."), ("canonical", "notes")],
        ),
        (
            "outside_link",
            "guides/page.md: Link [[../elsewhere/x]] points outside every links.external folder (add '../elsewhere' to links.external in .wiki/settings.json to allow it)",
            &[("target", "../elsewhere/x"), ("folder", "../elsewhere")],
        ),
        (
            "outside_link",
            "guides/page.md: Link [[..]] points outside every links.external folder (add '..' to links.external in .wiki/settings.json to allow it)",
            &[("target", ".."), ("folder", "..")],
        ),
    ],
    &[];
    "outside links"
)]
#[test_case(
    "guides/page.md",
    "[[{up}x]]",
    false,
    &[(
        "outside_link",
        "guides/page.md: Link [[{up}x]] points outside every links.external folder",
        &[("target", "{up}x")],
    )],
    &[];
    "an outside link no folder would admit"
)]
#[test_case(
    "page.md",
    "[[notes]] [[../manual/topics/a]] [[../gone/x]] [[#top]] `[[nothing]]`",
    false,
    &[],
    &[];
    "live links, an absent link folder, an anchor and code"
)]
#[test_case(
    "page.md",
    "[[{top}/w/notes]] [[{top}/w/notes|x]] [[./notes]] [[./notes]] [[guides]] [[guides|x]] \
     [[../elsewhere/x]] [[../elsewhere/x]] [[../manual/topics]] [[../manual/topics]] \
     [[a[b]] [[a[b]]\n<!-- start: no-lint -->\n[[nothing]]\n<!-- end: no-lint -->\n\
     [[../manual/topics/a.md]]",
    false,
    &[
        (
            "absolute_link",
            "page.md: Link [[{top}/w/notes]] points inside the wiki through an absolute path (use [[notes]])",
            &[("target", "{top}/w/notes"), ("canonical", "notes")],
        ),
        (
            "relative_link",
            "page.md: Link [[./notes]] points inside the wiki through './' or '../' (use [[notes]])",
            &[("target", "./notes"), ("canonical", "notes")],
        ),
        (
            "directory_link",
            "page.md: Link [[guides]] targets a folder, not a page (use [[guides/_index]])",
            &[("target", "guides"), ("canonical", "guides/_index")],
        ),
        (
            "outside_link",
            "page.md: Link [[../elsewhere/x]] points outside every links.external folder (add '../elsewhere' to links.external in .wiki/settings.json to allow it)",
            &[("target", "../elsewhere/x"), ("folder", "../elsewhere")],
        ),
        (
            "directory_link",
            "page.md: Link [[../manual/topics]] targets a folder, not a page (use [[../manual/topics/_index]])",
            &[("target", "../manual/topics"), ("canonical", "../manual/topics/_index")],
        ),
    ],
    &["page.md: Stale link [[a[b]]"];
    "a repeat of each kind, a no-lint region and a guest's file"
)]
#[test_case(
    "guides/page.md",
    "[[nothing]] [[setup]] [[a[b]] [[nothing|again]]",
    false,
    &[],
    &[
        "guides/page.md: Stale link [[nothing]]",
        "guides/page.md: Stale link [[setup]] (use [[guides/setup]])",
        "guides/page.md: Stale link [[a[b]]",
    ];
    "stale links in the wiki"
)]
#[test_case(
    "page.md",
    "[[/nowhere/x]] [[{top}/manual/topics/a]] [[../manual/nothing]]",
    false,
    &[],
    &[
        "page.md: Stale link [[/nowhere/x]]",
        "page.md: Stale link [[{top}/manual/topics/a]] (use [[../manual/topics/a]])",
        "page.md: Stale link [[../manual/nothing]]",
    ];
    "stale links outside the wiki"
)]
#[test_case(
    "guides/page.md",
    "[[nothing]] [[setup\\|S]]",
    true,
    &[
        (
            "link_stale",
            "guides/page.md: Stale link [[nothing]]",
            &[("target", "nothing")],
        ),
        (
            "link_stale",
            "guides/page.md: Stale link [[setup\\|S]] (use [[guides/setup\\|S]])",
            &[("target", "setup\\|S"), ("canonical", "guides/setup\\|S")],
        ),
    ],
    &[];
    "stale links under lint.strict"
)]
fn a_link_gets_v1s_verdict(
    path: &str,
    prose: &str,
    strict: bool,
    issues: &[Expected],
    notes: &[&str],
) -> TestResult {
    let sandbox = Sandbox::new(VERDICT_TREE)?;
    let top = sandbox.top.display().to_string();
    let up = "../".repeat(40);
    let fill = |text: &str| text.replace("{top}", &top).replace("{up}", &up);
    let root = sandbox.top.join("w");
    let git = git(None);
    let settings = Settings::new(root.clone(), Vec::new());
    let links = Links::new(&root, settings.links()?, sandbox.places(), &[], &git);
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, strict);
    let prose = fill(prose);
    let run = check
        .lint_stale_links(&RelativePath::new(path)?, &prose, Context::new(&RUNNING))
        .place(&mut HashSet::new());
    let found = run.result?;
    let expected: Vec<_> = issues
        .iter()
        .map(|(kind, text, fields)| {
            let fields = fields
                .iter()
                .map(|(name, value)| (*name, fill(value)))
                .collect();
            (*kind, fill(text), fields)
        })
        .collect();
    assert_eq!(found.iter().map(issue_parts).collect::<Vec<_>>(), expected);
    let noted: Vec<_> = run.notices.iter().map(Notice::description).collect();
    let notes: Vec<_> = notes.iter().map(|note| fill(note)).collect();
    assert_eq!(noted, notes);
    Ok(())
}

/// Checks that each folder that leads to a wiki notices its fence once, as
/// v1 holds a wiki for each: two link folders, one a link to the other, and
/// a guest folder that leads back to the host's root, beside the host.
#[test_case(
    r#"{"links": {"external": ["../manual", "../alias"]}}"#,
    &[
        ("manual/.wiki/settings.json", "{}"),
        ("manual/_index.md", ""),
        ("manual/guides/_index.md", ""),
    ],
    ("alias", "manual"),
    &[("a.md", "[[../manual/guides]]"), ("b.md", "[[../alias/guides]]")];
    "two link folders that lead to one guest"
)]
#[test_case(
    r#"{"links": {"external": ["../ext"]}}"#,
    &[("w/guides/_index.md", ""), ("ext/plain.md", "")],
    ("ext/back", "../w"),
    &[("a.md", "[[guides]]"), ("b.md", "[[../ext/back/guides]]")];
    "a guest folder that leads back to the host"
)]
fn each_wiki_a_link_reaches_notices_its_fence(
    settings: &str,
    tree: &[(&str, &str)],
    alias: (&str, &str),
    prose: &[(&str, &str)],
) -> TestResult {
    let mut tree = tree.to_vec();
    tree.extend([("w/.wiki/settings.json", settings), ("w/_index.md", "")]);
    let sandbox = Sandbox::new(&tree)?;
    let (alias, target) = alias;
    symlink(target, sandbox.top.join(alias))?;
    let made = git(None).run(&sandbox.top, &["init", "-q"], None, Context::new(&RUNNING))?;
    assert!(made.is_some_and(|made| made.status.success()));
    let root = sandbox.top.join("w");
    let nowhere = sandbox.top.join("nobin");
    fs::create_dir(&nowhere)?;
    let git = git(Some(&nowhere));
    let settings = Settings::new(root.clone(), Vec::new());
    let links = Links::new(&root, settings.links()?, sandbox.places(), &[], &git);
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, false);
    let files = files(prose)?;
    let found = found(lint::lint_links(&check, &files, Context::new(&RUNNING)));
    assert_eq!(found.issues.len(), 2, "{found:?}");
    assert_eq!(
        found.notices,
        ["git_fence_unavailable", "git_fence_unavailable"]
    );
    Ok(())
}

/// Checks that a fence the walk drew where git could not owes the link
/// checks no notice, since the walk emitted it, while a fence left to the
/// checks is noticed where they first ask it.
#[test_case(true, &[]; "drawn by the walk")]
#[test_case(false, &["git_fence_unavailable"]; "left to the checks")]
fn a_fence_the_walk_drew_is_not_noticed_again(walked: bool, notices: &[&str]) -> TestResult {
    let sandbox = Sandbox::in_repository()?;
    let root = sandbox.top.join("w");
    let nowhere = sandbox.top.join("nobin");
    fs::create_dir(&nowhere)?;
    let git = git(Some(&nowhere));
    let settings = Settings::new(root.clone(), Vec::new());
    let links = Links::new(&root, settings.links()?, sandbox.places(), &[], &git);
    let patterns = PatternSource::Settings(&settings);
    let fence = if walked {
        let mut listing = Listing::new(root.clone(), patterns, &git);
        let drawn = listing.fence(Context::new(&RUNNING));
        assert_eq!(drawn.notices, [Notice::GitFenceUnavailable]);
        drawn.result?;
        SharedFence::of(&listing)
    } else {
        SharedFence::default()
    };
    let check = LinkCheck::new(&links, patterns, &fence, false);
    let files = files(&[("a.md", "[[guides]]")])?;
    let found = found(lint::lint_links(&check, &files, Context::new(&RUNNING)));
    assert_eq!(found.issues.len(), 1, "{found:?}");
    assert_eq!(found.notices, notices);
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
