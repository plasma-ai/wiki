//! Tests for the link folders of a wiki and the wikis there.
//!
//! The probe holds every function here to v1's answers on the fixture
//! families, among them one whose wiki links into another wiki, a plain
//! folder and an absent one. These tests hold what those trees do not
//! show, each with v1's answer for the same tree: a guest whose settings
//! cannot be read, a guest with a hook, the user's homes, a guest's fence
//! that git cannot draw, the entries a target outside every folder would
//! need, and the refusal of a folder an alias leads back into the wiki.
//! Every tree is built in a temporary folder of its own, which also holds
//! the home directory the questions are given, so no test reads the user's
//! home.

use std::collections::HashSet;
use std::env;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::os::unix;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::git::Git;
use wiki_core::link;
use wiki_core::link::LinkWikiError;
use wiki_core::link::Links;
use wiki_core::link::Noticed;
use wiki_core::notice::Notice;
use wiki_core::root::Places;
use wiki_core::settings::Settings;

use crate::support::TestResult;

/// The flag of a run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The settings of a wiki that names the folder `manual` beside it.
const LINKS_MANUAL: &str = r#"{"links": {"external": ["../manual"]}}"#;

/// A temporary folder that holds a test's trees, and the home directory the
/// questions are given.
struct Sandbox {
    _guard: TempDir,
    /// The folder, resolved.
    top: PathBuf,
    /// The home directory: a folder of the sandbox.
    home: PathBuf,
    /// The config home, where the test names one.
    config_dir: Option<PathBuf>,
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
            config_dir: None,
        })
    }

    /// Makes a sandbox whose wiki `w` names the folder `manual` beside it,
    /// a wiki of its own whose folder `guides` holds an index.
    fn with_manual() -> TestResult<Self> {
        Self::new(&[
            ("w/.wiki/settings.json", LINKS_MANUAL),
            ("w/_index.md", ""),
            ("manual/.wiki/settings.json", "{}"),
            ("manual/_index.md", ""),
            ("manual/guides/_index.md", ""),
            ("manual/guides/page.md", ""),
        ])
    }

    /// Returns what v1's `lint` makes of the link target `target` of the
    /// wiki at `root` below the sandbox, as the probe's `external_target`
    /// answers it, with git found on `path`: the folder that holds it, the
    /// entry that would admit it, its spelling, the index of a folder its
    /// wiki indexes, and the kind of each notice; or the error's text.
    fn external_target(
        &self,
        root: &Path,
        target: &str,
        path: Option<&Path>,
    ) -> TestResult<Result<Answer, String>> {
        let root = self.top.join(root);
        let settings = Settings::new(root.clone(), Vec::new());
        let folders = settings.links()?;
        let git = git(path);
        let places = Places {
            cwd: Ok(&self.top),
            home: Some(&self.home),
            config_dir: self.config_dir.as_deref(),
        };
        let links = Links::new(&root, folders, places, &[], &git);
        let context = Context::new(&RUNNING);
        let joined = link::joined(&root, target);
        let folder = links.external_folder(&joined);
        let entry = folder
            .is_none()
            .then(|| link::outside_entry(&root, &joined))
            .flatten();
        let mut noticed = Noticed::default();
        let spelling = match links.external_spelling(&joined, context, &mut noticed) {
            Ok(spelling) => spelling,
            Err(error) => return Ok(Err(error.to_string())),
        };
        let index = match folder {
            Some(folder) if folder.joined.is_dir() => {
                match links.external_index_target(&joined, context, &mut noticed) {
                    Ok(index) => index,
                    Err(error) => return Ok(Err(error.to_string())),
                }
            }
            _ => None,
        };
        let notices = noticed.place(&mut HashSet::new());
        Ok(Ok(Answer {
            folder: folder.map(|folder| folder.folder.clone()),
            entry,
            spelling,
            index,
            notices: notices.iter().map(Notice::kind).collect(),
        }))
    }
}

/// What the questions about one external target answer.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    /// The link folder that holds the target, as written.
    folder: Option<String>,
    /// The entry that would admit a target no folder holds.
    entry: Option<String>,
    /// The spelling from the root of what the target names.
    spelling: Option<String>,
    /// The index of a folder the wiki enclosing the target indexes.
    index: Option<String>,
    /// The kind of each notice, in the order emitted.
    notices: Vec<&'static str>,
}

/// The answer for a target into the folder `guides` of the wiki `manual`,
/// which that wiki indexes.
fn indexed_guides(notices: Vec<&'static str>) -> Answer {
    Answer {
        folder: Some("../manual".to_owned()),
        entry: None,
        spelling: Some("../manual/guides/_index".to_owned()),
        index: Some("../manual/guides/_index".to_owned()),
        notices,
    }
}

/// Returns how a run runs git, found on `path`, or on the test's own `PATH`.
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

/// Checks that a guest whose settings cannot be read, or do not read as
/// JSON, fails the question that needs it with the host's own message
/// behind a prefix that names the guest, and never its absolute path, as
/// v1's `test_lint_other_wiki_unreadable_settings_fail_loudly` holds; and
/// that the spelling alone passes such a guest over.
#[test_case("malformed", "Malformed JSON in .wiki/settings.json: "; "malformed")]
#[test_case("looped", "Cannot read .wiki/settings.json (Too many levels of symbolic links)."; "looped marker")]
#[test_case("file", "Cannot read .wiki/settings.json (Permission denied)."; "unreadable file")]
#[test_case("folder", "Cannot read .wiki/settings.json (Permission denied)."; "unreadable folder")]
fn a_guest_whose_settings_fail_fails_naming_it(fault: &str, error: &str) -> TestResult {
    let sandbox = Sandbox::with_manual()?;
    let settings = sandbox.top.join("manual/.wiki/settings.json");
    let locked = match fault {
        "malformed" => {
            #[expect(
                clippy::disallowed_methods,
                reason = "the test writes the files of the tree it builds, which nothing reads yet"
            )]
            fs::write(&settings, "{")?;
            None
        }
        "looped" => {
            fs::remove_file(&settings)?;
            unix::fs::symlink("settings.json", &settings)?;
            None
        }
        "file" => Some(settings.clone()),
        _ => Some(sandbox.top.join("manual/.wiki")),
    };
    if let Some(locked) = &locked {
        fs::set_permissions(locked, fs::Permissions::from_mode(0o000))?;
    }
    let answer = sandbox.external_target(Path::new("w"), "../manual/guides", None);
    if let Some(locked) = &locked {
        fs::set_permissions(locked, fs::Permissions::from_mode(0o700))?;
    }
    let Err(message) = answer? else {
        panic!("a guest whose settings fail should fail the question");
    };
    let expected = format!("links.external wiki '../manual': {error}");
    assert!(message.starts_with(&expected), "{message}");
    assert!(
        !message.contains(&*sandbox.top.to_string_lossy()),
        "{message}"
    );
    // The spelling alone passes the guest over, and judges it again.
    let root = sandbox.top.join("w");
    let settings = Settings::new(root.clone(), Vec::new());
    let git = git(None);
    let places = Places {
        cwd: Ok(&sandbox.top),
        home: Some(&sandbox.home),
        config_dir: None,
    };
    let links = Links::new(&root, settings.links()?, places, &[], &git);
    let joined = link::joined(&root, "../manual/guides");
    let context = Context::new(&RUNNING);
    let mut noticed = Noticed::default();
    if let Some(locked) = &locked {
        fs::set_permissions(locked, fs::Permissions::from_mode(0o000))?;
    }
    let spelling = links.external_spelling(&joined, context, &mut noticed);
    let again = links.external_index_target(&joined, context, &mut noticed);
    if let Some(locked) = &locked {
        fs::set_permissions(locked, fs::Permissions::from_mode(0o700))?;
    }
    assert_eq!(spelling?, None);
    assert!(
        matches!(again, Err(LinkWikiError::Settings { .. })),
        "{again:?}"
    );
    Ok(())
}

/// Checks that a guest is judged by its own exclude patterns alone: its hook
/// is never loaded or refused, and its links block, which names the host
/// back with a value that fails the check, is never read, as v1 builds a
/// guest's plain `Wiki` and reads only its exclude block.
#[test_case(".wiki/wiki.py", "raise SystemExit('a guest runs no hook')\n"; "hook")]
#[test_case(".wiki/settings.json", r#"{"links": {"external": 7}, "exclude": {"patterns": ["drafts/"]}}"#; "links back")]
fn a_guest_is_judged_by_its_exclude_patterns_alone(file: &str, text: &str) -> TestResult {
    let sandbox = Sandbox::with_manual()?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(sandbox.top.join("manual").join(file), text)?;
    let answer = sandbox.external_target(Path::new("w"), "../manual/guides", None)?;
    assert_eq!(answer, Ok(indexed_guides(Vec::new())));
    Ok(())
}

/// Checks that the home directory and the parent of the config home never
/// make a wiki, readable or not, so a folder beside the wiki below them is
/// a plain folder whose bare form is the spelling, as v1's
/// `test_links_home_marker_is_not_a_wiki` holds.
#[test_case(false, true; "home")]
#[test_case(false, false; "home unreadable")]
#[test_case(true, true; "config home")]
#[test_case(true, false; "config home unreadable")]
fn a_home_marker_is_not_a_wiki(config_home: bool, readable: bool) -> TestResult {
    let mut sandbox = Sandbox::new(&[
        (
            "home/wiki/.wiki/settings.json",
            r#"{"links": {"external": [".."]}}"#,
        ),
        ("home/wiki/_index.md", ""),
        ("home/sub/_index.md", ""),
        ("home/.wiki/settings.json", "{}"),
    ])?;
    if config_home {
        sandbox.config_dir = Some(sandbox.home.join(".wiki"));
        sandbox.home = sandbox.top.join("elsewhere");
    }
    let marker = sandbox.top.join("home/.wiki");
    if !readable {
        fs::set_permissions(&marker, fs::Permissions::from_mode(0o000))?;
    }
    let answer = sandbox.external_target(Path::new("home/wiki"), "../sub", None);
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o700))?;
    let expected = Answer {
        folder: Some("..".to_owned()),
        entry: None,
        spelling: Some("../sub".to_owned()),
        index: None,
        notices: Vec::new(),
    };
    assert_eq!(answer?, Ok(expected));
    Ok(())
}

/// Checks that a guest above the wiki, whose folder the wiki's own path
/// runs through, indexes a folder beside the wiki, as v1 reads the names
/// between the guest and the target from the wiki's path.
#[test]
fn a_guest_above_the_wiki_indexes_a_folder_beside_it() -> TestResult {
    a_guest_above_the_wiki_indexes(OsStr::new("shelf"))
}

/// Checks [`a_guest_above_the_wiki_indexes_a_folder_beside_it`] where the
/// wiki's path runs through a folder whose name is not UTF-8, which only a
/// Linux file system holds.
#[cfg(target_os = "linux")]
#[test]
fn a_guest_above_the_wiki_reads_a_name_that_is_not_utf8() -> TestResult {
    a_guest_above_the_wiki_indexes(OsStr::from_bytes(b"caf\xe9"))
}

/// Checks that the guest `outer`, whose folder `between` holds the wiki `w`
/// and the folder `manual` it names, indexes `manual`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_guest_above_the_wiki_indexes(between: &OsStr) -> TestResult {
    let sandbox = Sandbox::new(&[("outer/.wiki/settings.json", "{}")])?;
    let shelf = Path::new("outer").join(between);
    for (relative, text) in [
        ("w/.wiki/settings.json", LINKS_MANUAL),
        ("w/_index.md", ""),
        ("manual/_index.md", ""),
    ] {
        let path = sandbox.top.join(&shelf).join(relative);
        fs::create_dir_all(path.parent().unwrap_or(&sandbox.top))?;
        fs::write(path, text)?;
    }
    let expected = Answer {
        folder: Some("../manual".to_owned()),
        entry: None,
        spelling: Some("../manual/_index".to_owned()),
        index: Some("../manual/_index".to_owned()),
        notices: Vec::new(),
    };
    assert_eq!(
        sandbox.external_target(&shelf.join("w"), "../manual", None)?,
        Ok(expected)
    );
    Ok(())
}

/// Checks that a home directory that is a loop of links leaves a guest
/// found, as v1's `test_links_home_symlink_loop_never_raises` holds: the
/// homes are resolved as `realpath` resolves them, which keeps a loop.
#[test]
fn a_home_that_loops_leaves_a_guest_found() -> TestResult {
    let mut sandbox = Sandbox::with_manual()?;
    sandbox.home = sandbox.top.join("loop");
    unix::fs::symlink("loop", &sandbox.home)?;
    let answer = sandbox.external_target(Path::new("w"), "../manual/guides", None)?;
    assert_eq!(answer, Ok(indexed_guides(Vec::new())));
    Ok(())
}

/// Checks that where git cannot be run in a guest's repository, its fence's
/// notice is the host's, once however many questions need the fence, as
/// v1's `test_links_other_wiki_notices_ride_the_host_funnel` holds.
#[test]
fn a_guests_fence_notice_is_the_hosts_once() -> TestResult {
    let sandbox = Sandbox::with_manual()?;
    let manual = sandbox.top.join("manual");
    let made = git(None).run(&manual, &["init", "-q"], None, Context::new(&RUNNING))?;
    assert!(made.is_some_and(|made| made.status.success()));
    let nowhere = sandbox.top.join("nobin");
    fs::create_dir(&nowhere)?;
    let answer = sandbox.external_target(Path::new("w"), "../manual/guides", Some(&nowhere))?;
    assert_eq!(answer, Ok(indexed_guides(vec!["git_fence_unavailable"])));
    Ok(())
}

/// Checks that a question that needs a guest fails where the engine cannot
/// go on: no home is found for the folders that are never a wiki's root, git
/// is found and cannot be started for the guest's fence, or the run is
/// asked to stop. The spelling fails with each, as v1 raises each but a
/// guest's `ValueError` there.
#[test_case("home"; "no home")]
#[test_case("git"; "git cannot start")]
#[test_case("interrupt"; "interrupted")]
fn a_question_that_needs_a_guest_fails_where_the_run_cannot_go_on(fault: &str) -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let sandbox = Sandbox::with_manual()?;
    let manual = sandbox.top.join("manual");
    let made = git(None).run(&manual, &["init", "-q"], None, Context::new(&RUNNING))?;
    assert!(made.is_some_and(|made| made.status.success()));
    let unstartable = sandbox.top.join("bin");
    fs::create_dir(&unstartable)?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(unstartable.join("git"), "")?;
    let root = sandbox.top.join("w");
    let settings = Settings::new(root.clone(), Vec::new());
    let git = git((fault == "git").then_some(unstartable.as_path()));
    let places = Places {
        cwd: Ok(&sandbox.top),
        home: (fault != "home").then_some(sandbox.home.as_path()),
        config_dir: None,
    };
    let links = Links::new(&root, settings.links()?, places, &[], &git);
    let context = Context::new(if fault == "interrupt" {
        &STOPPED
    } else {
        &RUNNING
    });
    let joined = link::joined(&root, "../manual/guides");
    let mut noticed = Noticed::default();
    let error = links
        .external_spelling(&joined, context, &mut noticed)
        .err()
        .map(|error| match error {
            LinkWikiError::Home(_) => "home",
            LinkWikiError::Walk(_) => "git",
            LinkWikiError::Interrupted(_) => "interrupt",
            LinkWikiError::Settings { .. } => "settings",
        });
    assert_eq!(error, Some(fault));
    Ok(())
}

/// Checks the entry that would admit a target outside every link folder,
/// as v1's `_outside_entry` names it: the folder above a file on the path,
/// the target's folder where nothing is there, none for a folder an alias
/// leads into the wiki, a climb past the file system's root, or a name the
/// settings refuse, and the target itself where it is a folder.
#[test_case("../other/file.txt/below/x", Some("../other"); "file on the path")]
#[test_case("../other/missing/deeper/x", Some("../other/missing/deeper"); "absent folder")]
#[test_case("../alias/core", None; "alias into the wiki")]
#[test_case("../alias/core/x", None; "below an alias into the wiki")]
#[test_case(&"../".repeat(30), None; "past the root")]
#[test_case(r"../other\name/x", None; "backslash")]
#[test_case("../other/a\0b/x", None; "nul")]
#[test_case("../other", Some("../other"); "folder")]
#[test_case("../../x", Some("../.."); "above the folder of the wiki")]
fn a_target_outside_every_folder_names_its_entry(target: &str, entry: Option<&str>) -> TestResult {
    let sandbox = Sandbox::new(&[
        (
            "w/.wiki/settings.json",
            r#"{"links": {"external": ["../shelf"]}}"#,
        ),
        ("w/_index.md", ""),
        ("w/core/page.md", ""),
        ("shelf/file.txt", "x"),
        ("other/file.txt", "x"),
    ])?;
    unix::fs::symlink("w", sandbox.top.join("alias"))?;
    let expected = Answer {
        folder: None,
        entry: entry.map(str::to_owned),
        spelling: None,
        index: None,
        notices: Vec::new(),
    };
    assert_eq!(
        sandbox.external_target(Path::new("w"), target, None)?,
        Ok(expected)
    );
    Ok(())
}

/// Checks that a link folder an alias leads back into the wiki is refused in
/// v1's words, and that each folder absent from this machine, a file among
/// them, is noted once as written, a second spelling of one folder adding
/// nothing, as v1's `_refuse_aliased_link_folders` and
/// `_warn_missing_link_folders` do.
#[test]
fn an_aliased_folder_is_refused_and_each_absent_one_noted() -> TestResult {
    let sandbox = Sandbox::new(&[
        (
            "w/.wiki/settings.json",
            r#"{"links": {"external": ["../src", "../missing", "../missing/", "../gone/deeper", "../alias", "../file.txt"]}}"#,
        ),
        ("w/_index.md", ""),
        ("src/a.md", ""),
        ("file.txt", "x"),
    ])?;
    unix::fs::symlink("w", sandbox.top.join("alias"))?;
    let root = sandbox.top.join("w");
    let settings = Settings::new(root.clone(), Vec::new());
    let folders = settings.links()?;
    let refusal = link::refuse_aliased_link_folders(&root, folders)
        .err()
        .map(|error| error.to_string());
    assert_eq!(
        refusal.as_deref(),
        Some(
            "Invalid links.external folder '../alias': resolves inside the wiki root through an alias in .wiki/settings.json."
        )
    );
    let noted: Vec<String> = link::missing_link_folders(folders)
        .iter()
        .map(Notice::description)
        .collect();
    assert_eq!(
        noted,
        [
            "links.external entry '../missing' names no folder on this machine; links into it are not checked",
            "links.external entry '../gone/deeper' names no folder on this machine; links into it are not checked",
            "links.external entry '../file.txt' names no folder on this machine; links into it are not checked",
        ]
    );
    Ok(())
}

/// Checks that a target joins onto a folder as `os.path.normpath` of
/// `pathlib`'s join spells it: an absolute target in its place, two
/// separators that open it kept, a `..` taking out the name before it and
/// dropped at the file system's root, and `.` and empty names dropped.
#[test_case("/w", "a/./b//c/", "/w/a/b/c"; "names")]
#[test_case("/w", "../x/../y", "/y"; "climbs")]
#[test_case("/w", "../../../x", "/x"; "past the root")]
#[test_case("/w", "/abs/../path", "/path"; "absolute")]
#[test_case("/w", "//two/x", "//two/x"; "two separators")]
#[test_case("/w", "///three", "/three"; "three separators")]
#[test_case("/w", "", "/w"; "empty")]
#[test_case("/", "..", "/"; "the root")]
fn a_target_joins_as_v1_joins_it(base: &str, target: &str, expected: &str) {
    assert_eq!(link::joined(Path::new(base), target).as_os_str(), expected);
}
