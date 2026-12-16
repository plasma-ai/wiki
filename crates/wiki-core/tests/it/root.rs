//! Tests for the resolution of a wiki's root.
//!
//! The first six are v1's tests of its resolver, routed here: no command of
//! the binary resolves a root yet, so v1's command tests reach the resolver
//! only once one does. The rest pin the refusal of a wiki with a hook,
//! which v1 has no counterpart of, and each refusal and notice of the
//! resolution once. Every tree is built in a temporary folder of its own,
//! which is also the home directory the resolution is given, so no test
//! reads the user's home.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::slice;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::notice::Notice;
use wiki_core::root;
use wiki_core::root::Inside;
use wiki_core::root::Places;
use wiki_core::root::ResolveRootError;
use wiki_core::root::ResolveWikiError;

use crate::support;
use crate::support::TestResult;

/// A temporary folder that holds a test's trees, and the home directory the
/// resolution is given.
struct Sandbox {
    _guard: TempDir,
    /// The folder, resolved.
    top: PathBuf,
    /// The home directory: a folder of the sandbox, which holds a config
    /// file named as a root's marker, as a user's home does.
    home: PathBuf,
}

impl Sandbox {
    /// Makes a sandbox, with its home directory.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made, and writes the files of its tree"
    )]
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let top = guard.path().canonicalize()?;
        let home = top.join("home");
        fs::create_dir_all(home.join(".wiki"))?;
        fs::write(home.join(".wiki/settings.json"), "{}\n")?;
        Ok(Self {
            _guard: guard,
            top,
            home,
        })
    }

    /// Returns where the resolution reads from, with `cwd` as the working
    /// folder.
    fn places<'a>(&'a self, cwd: &'a Path) -> Places<'a> {
        Places {
            cwd: Ok(cwd),
            home: Some(&self.home),
        }
    }
}

/// Declares `root` a wiki's root, with an index where `index` says so, as
/// v1's tests do.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn declare(root: &Path, index: bool) -> TestResult {
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    if index {
        fs::write(root.join("_index.md"), "root\n")?;
    }
    Ok(())
}

/// Gives `folder` an index, making it first where it is missing.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn index(folder: &Path) -> TestResult {
    fs::create_dir_all(folder)?;
    fs::write(folder.join("_index.md"), "x\n")?;
    Ok(())
}

/// What stands at the hook's path of a wiki, and whether it refuses the
/// wiki.
struct Hook {
    /// The name of the case, and of the wiki's folder.
    name: &'static str,
    /// Makes what stands at the hook's path.
    make: fn(&Path) -> io::Result<()>,
    /// Whether the wiki is refused.
    refused: bool,
}

/// Resolves the wiki at `path`, or from `places`' working folder where no
/// path is given, and returns the root and the lines of the notices.
fn resolve(
    path: Option<&Path>,
    fallbacks: &[PathBuf],
    places: &Places<'_>,
) -> (Result<PathBuf, ResolveWikiError>, Vec<String>) {
    let Run { result, notices } =
        root::resolve_wiki(path, fallbacks, Inside::Resolve, places, support::running());
    (result, notices.iter().map(Notice::description).collect())
}

/// Checks that a root resolves from a path as it is given, by a climb from
/// the working folder to the top of its chain of indexes, and from the
/// working folder's own `wiki` folder.
#[test]
fn resolve_wiki_root_takes_a_path_then_walks_up_then_tries_a_wiki_subdir() -> TestResult {
    let sandbox = Sandbox::new()?;
    let top = &sandbox.top;
    assert_eq!(
        root::resolve_wiki_root(Some(top), &[], &sandbox.places(top), support::running())?,
        *top
    );

    let tree = top.join("tree");
    let nested = tree.join("a/b");
    index(&tree)?;
    index(&tree.join("a"))?;
    index(&nested)?;
    assert_eq!(
        root::resolve_wiki_root(None, &[], &sandbox.places(&nested), support::running())?,
        tree
    );

    // A folder of the tree that is not indexed climbs from its nearest
    // indexed ancestor, as `--path .` does.
    let raw = nested.join("raw/deep");
    fs::create_dir_all(&raw)?;
    assert_eq!(
        root::resolve_wiki_root(None, &[], &sandbox.places(&raw), support::running())?,
        tree
    );

    let clean = top.join("clean_project");
    index(&clean.join("wiki"))?;
    assert_eq!(
        root::resolve_wiki_root(None, &[], &sandbox.places(&clean), support::running())?,
        clean.join("wiki")
    );
    Ok(())
}

/// Checks that a declared root wins over an index chain that runs above it.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn resolve_wiki_root_prefers_declared_marker() -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::write(sandbox.top.join("_index.md"), "foreign\n")?;
    let root = sandbox.top.join("docs");
    let nested = root.join("a");
    declare(&root, true)?;
    index(&nested)?;
    assert_eq!(
        root::resolve_wiki_root(None, &[], &sandbox.places(&nested), support::running())?,
        root
    );
    Ok(())
}

/// Checks that the project's `wiki` folder is found by its marker alone, and
/// that the resolution names the index it is missing.
#[test]
fn resolve_wiki_root_falls_back_to_declared_subdir() -> TestResult {
    let sandbox = Sandbox::new()?;
    let project = sandbox.top.join("project");
    let wiki = project.join("wiki");
    declare(&wiki, false)?;
    let places = sandbox.places(&project);
    assert_eq!(
        root::resolve_wiki_root(None, &[], &places, support::running())?,
        wiki
    );

    let (resolved, notices) = resolve(None, &[], &places);
    assert_eq!(resolved?, wiki);
    assert_eq!(
        notices,
        [format!(
            "{}: wiki root is missing its _index.md; restore it from git or run `wiki update` to rebuild it",
            wiki.display()
        )]
    );
    Ok(())
}

/// Checks that a caller's nomination wins only where it is declared or
/// indexed, ahead of the project's `wiki` folder, and that a nominated root
/// is resolved as any other.
#[test]
fn resolve_wiki_root_fallback_nominations() -> TestResult {
    let sandbox = Sandbox::new()?;
    let project = sandbox.top.join("project");
    fs::create_dir(&project)?;
    let elsewhere = sandbox.top.join("elsewhere/wiki");
    declare(&elsewhere, true)?;
    let places = sandbox.places(&project);
    let nominated = [elsewhere.clone()];
    assert_eq!(
        root::resolve_wiki_root(None, &nominated, &places, support::running())?,
        elsewhere
    );

    let wiki = project.join("wiki");
    index(&wiki)?;
    assert_eq!(
        root::resolve_wiki_root(None, &nominated, &places, support::running())?,
        elsewhere
    );
    let missing = [sandbox.top.join("missing/wiki")];
    assert_eq!(
        root::resolve_wiki_root(None, &missing, &places, support::running())?,
        wiki
    );
    assert_eq!(
        root::resolve_wiki_root(None, &[], &places, support::running())?,
        wiki
    );

    let indexed = sandbox.top.join("indexed");
    index(&indexed)?;
    fs::remove_dir_all(&wiki)?;
    let (resolved, notices) = resolve(None, slice::from_ref(&indexed), &places);
    assert_eq!(resolved?, indexed);
    assert_eq!(notices, [missing_settings(&indexed)]);
    Ok(())
}

/// Checks that two declared roots on one path refuse the resolution from
/// below both, naming both, and the search for a root above a path too.
#[test]
fn resolver_refuses_ambiguous_root() -> TestResult {
    let sandbox = Sandbox::new()?;
    let outer = sandbox.top.join("outer");
    let inner = outer.join("inner");
    let deep = inner.join("deep");
    fs::create_dir_all(&deep)?;
    declare(&outer, true)?;
    declare(&inner, true)?;
    let places = sandbox.places(&deep);
    let refused = root::resolve_wiki_root(None, &[], &places, support::running());
    let Err(error @ ResolveRootError::Ambiguous { .. }) = refused else {
        panic!("the resolution should be ambiguous, and gave {refused:?}");
    };
    assert_eq!(
        error.to_string(),
        format!(
            "Ambiguous wiki root: {} is nested inside the wiki at {} (two .wiki/settings.json markers on one path).",
            inner.display(),
            outer.display()
        )
    );
    assert!(matches!(
        root::enclosing_wiki_root(&deep, &places),
        Err(ResolveRootError::Ambiguous { .. })
    ));
    Ok(())
}

/// Checks that the resolution names a missing settings file, a missing
/// index and an index above a declared root, and refuses a folder that is
/// neither declared nor indexed.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn resolve_wiki_corroboration_notices() -> TestResult {
    let sandbox = Sandbox::new()?;
    let places = sandbox.places(&sandbox.top);
    let undeclared = sandbox.top.join("undeclared");
    index(&undeclared)?;
    let (resolved, notices) = resolve(Some(&undeclared), &[], &places);
    assert_eq!(resolved?, undeclared);
    assert_eq!(notices, [missing_settings(&undeclared)]);

    let damaged = sandbox.top.join("damaged");
    declare(&damaged, false)?;
    let (resolved, notices) = resolve(Some(&damaged), &[], &places);
    assert_eq!(resolved?, damaged);
    assert_eq!(
        notices,
        [format!(
            "{}: wiki root is missing its _index.md; restore it from git or run `wiki update` to rebuild it",
            damaged.display()
        )]
    );

    let site = sandbox.top.join("site");
    let docs = site.join("docs");
    declare(&docs, true)?;
    fs::write(site.join("_index.md"), "foreign\n")?;
    let (resolved, notices) = resolve(Some(&docs), &[], &places);
    assert_eq!(resolved?, docs);
    assert_eq!(
        notices,
        [format!(
            "{} extends above the wiki root at {} (a foreign or damaged outer index; the root is declared by .wiki/settings.json)",
            site.join("_index.md").display(),
            docs.display()
        )]
    );

    let empty = sandbox.top.join("empty");
    fs::create_dir(&empty)?;
    let (refused, _) = resolve(Some(&empty), &[], &places);
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!(
            "No wiki at: {} (missing .wiki/settings.json and _index.md).",
            empty.display()
        ))
    );
    Ok(())
}

/// Checks that a wiki with a hook is refused once it is resolved, with a
/// message that names the hook, after the notices of its resolution, and
/// that the refusal leaves the tree as it was.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_wiki_with_a_hook_is_refused_and_left_untouched() -> TestResult {
    let sandbox = Sandbox::new()?;
    let wiki = sandbox.top.join("wiki");
    declare(&wiki, false)?;
    fs::write(wiki.join(".wiki/wiki.py"), "__all__ = ['Wiki']\n")?;
    let inside = wiki.join("a");
    fs::create_dir(&inside)?;
    let before = read_tree(&sandbox.top)?;

    let (refused, notices) = resolve(Some(&inside), &[], &sandbox.places(&sandbox.top));
    let hook = wiki.join(".wiki/wiki.py");
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!(
            "the wiki has a hook, {hook:?}, and this version of wiki runs no hook"
        ))
    );
    assert_eq!(
        notices,
        [
            format!(
                "{}: inside the wiki at {}; using that root",
                inside.display(),
                wiki.display()
            ),
            format!(
                "{}: wiki root is missing its _index.md; restore it from git or run `wiki update` to rebuild it",
                wiki.display()
            ),
        ]
    );
    assert_eq!(read_tree(&sandbox.top)?, before);
    Ok(())
}

/// Checks that whatever stands at the hook's path refuses the wiki, as v1
/// loads whatever exists there, and that a wiki with no hook, or with a
/// link to no file in its place, is not refused.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn only_a_hook_that_exists_refuses_its_wiki() -> TestResult {
    let sandbox = Sandbox::new()?;
    let places = sandbox.places(&sandbox.top);
    let hooks = [
        Hook {
            name: "file",
            make: |hook| fs::write(hook, ""),
            refused: true,
        },
        Hook {
            name: "folder",
            make: |hook| fs::create_dir(hook),
            refused: true,
        },
        Hook {
            name: "none",
            make: |_| Ok(()),
            refused: false,
        },
        Hook {
            name: "dangling",
            make: |hook| unix::fs::symlink("missing.py", hook),
            refused: false,
        },
    ];
    let mut wrong = Vec::new();
    for Hook {
        name,
        make,
        refused,
    } in hooks
    {
        let wiki = sandbox.top.join(name);
        declare(&wiki, true)?;
        make(&wiki.join(".wiki/wiki.py"))?;
        let (resolved, notices) = resolve(Some(&wiki), &[], &places);
        let was_refused = matches!(resolved, Err(ResolveWikiError::Hook { .. }));
        if (was_refused != refused) || !notices.is_empty() {
            wrong.push((name, resolved, notices));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// Checks that a path inside a wiki resolves to its root with a notice, or
/// is refused where the command asks, for a declared wiki and for the top
/// of a chain of indexes.
#[test]
fn a_path_inside_a_wiki_resolves_to_its_root_or_is_refused() -> TestResult {
    let sandbox = Sandbox::new()?;
    let places = sandbox.places(&sandbox.top);
    let declared = sandbox.top.join("declared");
    declare(&declared, true)?;
    let chained = sandbox.top.join("chained");
    index(&chained)?;
    index(&chained.join("a"))?;
    for (wiki, inside, notices) in [
        (&declared, declared.join("a"), 1),
        (&chained, chained.join("a"), 2),
        (&chained, chained.join("raw"), 2),
    ] {
        let (resolved, said) = resolve(Some(&inside), &[], &places);
        assert_eq!(resolved?, *wiki);
        assert_eq!(said.len(), notices, "{said:?}");
        assert_eq!(
            said[0],
            format!(
                "{}: inside the wiki at {}; using that root",
                inside.display(),
                wiki.display()
            )
        );
        let Run { result, notices } = root::resolve_wiki(
            Some(&inside),
            &[],
            Inside::Refuse,
            &places,
            support::running(),
        );
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err(format!(
                "Path is inside the wiki at: {}; pass --path {} and the root-relative name.",
                wiki.display(),
                wiki.display()
            ))
        );
        assert!(notices.is_empty());
    }
    Ok(())
}

/// Checks that an undeclared root is refused where it would take in a
/// declared wiki below it, or an indexed one that a folder with no index
/// cuts off from it.
#[test]
fn an_undeclared_root_takes_in_no_other_wiki() -> TestResult {
    let sandbox = Sandbox::new()?;
    let places = sandbox.places(&sandbox.top);
    let enclosing = sandbox.top.join("enclosing");
    index(&enclosing)?;
    let nested = enclosing.join("a/nested");
    declare(&nested, true)?;
    let (refused, _) = resolve(Some(&enclosing), &[], &places);
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!(
            "Path encloses the wiki at: {}; run the command from that declared root.",
            nested.display()
        ))
    );

    let host = sandbox.top.join("host");
    index(&host)?;
    index(&host.join("b"))?;
    let island = host.join("raw/island");
    index(&island)?;
    index(&host.join("a/raw/other"))?;
    let (refused, _) = resolve(Some(&host), &[], &places);
    // The search reads the folders it meets last first.
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!(
            "Path encloses the wiki at: {}, islanded from this tree by an unindexed folder; run the command with --path {}, or index the folder between them to make it part of this wiki.",
            island.display(),
            island.display()
        ))
    );
    Ok(())
}

/// Checks that the search for an islanded wiki sorts a folder's names as
/// Python does, by their code points: a byte that does not decode is its
/// surrogate and sorts after every other name here, so its folder, met
/// last, is read first.
#[cfg(target_os = "linux")]
#[test]
fn the_island_search_sorts_a_name_that_is_not_utf8_as_its_surrogate() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let sandbox = Sandbox::new()?;
    let places = sandbox.places(&sandbox.top);
    let host = sandbox.top.join("host");
    index(&host)?;
    index(&host.join("\u{e9}/island"))?;
    index(&host.join(OsStr::from_bytes(b"\x80")).join("island"))?;
    let (refused, _) = resolve(Some(&host), &[], &places);
    let refused = refused.map_err(|error| error.to_string());
    assert!(
        refused
            .as_ref()
            .is_err_and(|text| text.starts_with(&format!(
                "Path encloses the wiki at: {}/\\udc80/island,",
                host.display()
            ))),
        "{refused:?}"
    );
    Ok(())
}

/// Checks that the home directory and the parent of the config home are no
/// roots, though each holds a file named as a root's marker, wherever a
/// symlink at `.wiki` in the home directory puts the config home.
#[test]
fn the_homes_are_never_roots() -> TestResult {
    let sandbox = Sandbox::new()?;
    let below = sandbox.home.join("project/a");
    index(&below)?;
    assert_eq!(
        root::resolve_wiki_root(None, &[], &sandbox.places(&below), support::running())?,
        below
    );

    let config = sandbox.top.join("config");
    declare(&config, false)?;
    let inside = config.join("a");
    fs::create_dir(&inside)?;
    let home = sandbox.top.join("linked");
    fs::create_dir(&home)?;
    unix::fs::symlink(config.join(".wiki"), home.join(".wiki"))?;
    let places = Places {
        home: Some(&home),
        ..sandbox.places(&inside)
    };
    assert!(matches!(
        root::resolve_wiki_root(None, &[], &places, support::running()),
        Err(ResolveRootError::NotFound)
    ));
    assert_eq!(root::enclosing_wiki_root(&inside, &places)?, None);
    Ok(())
}

/// Checks that a `~` that opens a path is the home directory, and that a
/// home the resolution cannot find, or a working folder it cannot read,
/// fails it with Python's words.
#[test]
fn a_path_opens_with_the_home_and_needs_what_it_reads() -> TestResult {
    let sandbox = Sandbox::new()?;
    let wiki = sandbox.home.join("wiki");
    declare(&wiki, true)?;
    let places = sandbox.places(&sandbox.top);
    for spelled in ["~/wiki", ".//~/wiki/", "~/wiki/a/.."] {
        let (resolved, _) = resolve(Some(Path::new(spelled)), &[], &places);
        assert_eq!(resolved?, wiki, "{spelled}");
    }

    let homeless = Places {
        home: None,
        ..places
    };
    let unreadable = io::Error::from_raw_os_error(2);
    let lost = Places {
        cwd: Err(&unreadable),
        ..places
    };
    let unnumbered = io::Error::other("the folder is gone");
    let gone = Places {
        cwd: Err(&unnumbered),
        ..places
    };
    let tilde_home = Path::new("~home");
    let tilded = Places {
        home: Some(tilde_home),
        ..places
    };
    for (spelled, places, message) in [
        ("~/wiki", &homeless, "Could not determine home directory."),
        ("~user/wiki", &places, "Could not determine home directory."),
        ("~/wiki", &tilded, "Could not determine home directory."),
        ("wiki", &lost, "[Errno 2] No such file or directory"),
        ("wiki", &gone, "the folder is gone"),
    ] {
        let (resolved, _) = resolve(Some(Path::new(spelled)), &[], places);
        assert_eq!(
            resolved.map_err(|error| error.to_string()),
            Err(message.to_owned()),
            "{spelled}"
        );
    }
    // A home of `~` alone is no home, and an empty one, or one of
    // separators alone, is `/`.
    for (home, resolved) in [
        ("~/", None),
        ("//", Some(wiki.clone())),
        ("", Some(wiki.clone())),
    ] {
        let places = Places {
            home: Some(Path::new(home)),
            ..places
        };
        let (answer, _) = resolve(Some(&wiki), &[], &places);
        assert_eq!(answer.ok(), resolved, "{home}");
    }
    let (resolved, _) = resolve(Some(&wiki), &[], &homeless);
    assert!(matches!(
        resolved,
        Err(ResolveWikiError::Root(ResolveRootError::NoHome))
    ));
    Ok(())
}

/// Checks the folders the searches below an undeclared root pass by: a
/// link to a declared wiki is a wiki below the root, as v1's walk finds it;
/// a settings file that is no file is neither a marker nor missing; and a
/// folder that cannot be listed is passed over by the walk and refused by
/// the search for an islanded wiki, with Python's words.
#[test]
fn the_searches_below_a_root_read_links_markers_and_locked_folders_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let places = sandbox.places(&sandbox.top);
    let host = sandbox.top.join("host");
    index(&host)?;
    declare(&sandbox.top.join("other"), false)?;
    unix::fs::symlink("../other", host.join("link"))?;
    let (refused, _) = resolve(Some(&host), &[], &places);
    assert!(
        matches!(&refused, Err(ResolveWikiError::Encloses { nested }) if *nested == host.join("link")),
        "{refused:?}"
    );

    let folder = sandbox.top.join("folder");
    index(&folder)?;
    fs::create_dir_all(folder.join(".wiki/settings.json"))?;
    let (resolved, notices) = resolve(Some(&folder), &[], &places);
    assert_eq!(resolved?, folder);
    assert!(notices.is_empty(), "{notices:?}");

    let locked = sandbox.top.join("locked");
    index(&locked)?;
    let shut = locked.join("z");
    fs::create_dir(&shut)?;
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000))?;
    let (refused, _) = resolve(Some(&locked), &[], &places);
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o755))?;
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!(
            "[Errno 13] Permission denied: '{}'",
            shut.display()
        ))
    );
    Ok(())
}

/// Checks that a resolution from a working folder that finds no wiki says
/// where it looked, in v1's words.
#[test]
fn a_working_folder_with_no_wiki_is_refused() -> TestResult {
    let sandbox = Sandbox::new()?;
    let (resolved, notices) = resolve(None, &[], &sandbox.places(&sandbox.top));
    assert_eq!(
        resolved.map_err(|error| error.to_string()),
        Err(
            "Could not locate .wiki/settings.json, _index.md, or wiki/_index.md from the current directory."
                .to_owned()
        )
    );
    assert!(notices.is_empty());
    Ok(())
}

/// Checks that a run asked to stop ends each walk below a folder before the
/// walk lists it: the search for a project's wiki below the working folder,
/// and the searches below an undeclared root.
#[test]
fn a_run_asked_to_stop_ends_the_walks_below_a_folder() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let stopped = Context::new(&STOPPED);
    let sandbox = Sandbox::new()?;
    let places = sandbox.places(&sandbox.top);
    let undeclared = sandbox.top.join("undeclared");
    index(&undeclared)?;
    assert!(matches!(
        root::resolve_wiki_root(None, &[], &places, stopped),
        Err(ResolveRootError::Interrupted(_))
    ));
    let Run { result, notices } =
        root::resolve_wiki(Some(&undeclared), &[], Inside::Resolve, &places, stopped);
    assert!(
        matches!(result, Err(ResolveWikiError::Interrupted(_))),
        "{result:?}"
    );
    assert!(notices.is_empty());
    Ok(())
}

/// Checks that a path that is not UTF-8 is written in a message and in a
/// notice as Python writes it on stderr: each byte that does not decode as
/// `\udcXX`.
#[test]
fn a_path_that_is_not_utf8_is_written_as_python_writes_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    let places = sandbox.places(&sandbox.top);
    let missing = sandbox.top.join(OsStr::from_bytes(b"\xffnope"));
    let (refused, _) = resolve(Some(&missing), &[], &places);
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!(
            "No wiki at: {}/\\udcffnope (missing .wiki/settings.json and _index.md).",
            sandbox.top.display()
        ))
    );

    let wiki = sandbox.top.join("wiki");
    declare(&wiki, true)?;
    let (resolved, notices) = resolve(Some(&wiki.join(OsStr::from_bytes(b"\xe9"))), &[], &places);
    assert_eq!(resolved?, wiki);
    assert_eq!(
        notices,
        [format!(
            "{}/\\udce9: inside the wiki at {}; using that root",
            wiki.display(),
            wiki.display()
        )]
    );
    Ok(())
}

/// Checks that a command names its wiki by its `--path`, whole where it is
/// absolute, read from the working folder where it is relative and from the
/// home directory where it opens with a `~`; with none, by the working
/// folder's `wiki` folder where that leads to the root, and by no other
/// path where the root lies elsewhere. The working folder as the shell
/// reached it opens the list wherever the working folder is read.
#[test]
fn a_command_names_its_wiki_by_its_path_or_its_working_folder() -> TestResult {
    let sandbox = Sandbox::new()?;
    let cwd = sandbox.top.join("project");
    let elsewhere = sandbox.top.join("elsewhere");
    fs::create_dir_all(&cwd)?;
    fs::create_dir_all(&elsewhere)?;
    unix::fs::symlink(&elsewhere, cwd.join("wiki"))?;
    let places = sandbox.places(&cwd);
    let logical = sandbox.top.join("logical");
    let named = |path: Option<&str>, root: &Path, logical: Option<&Path>| {
        root::named_paths(path.map(Path::new), root, &places, logical)
    };
    assert_eq!(
        named(Some("/a/wiki"), &elsewhere, Some(&logical))?,
        [PathBuf::from("/a/wiki")]
    );
    assert_eq!(
        named(Some("../w"), &elsewhere, Some(&logical))?,
        [logical.clone(), cwd.join("../w")]
    );
    assert_eq!(
        named(Some("~/w"), &elsewhere, None)?,
        [sandbox.home.join("w")]
    );
    assert_eq!(named(None, &elsewhere, None)?, [cwd.join("wiki")]);
    assert_eq!(named(None, &sandbox.top, Some(&logical))?, [logical]);
    Ok(())
}

/// Returns the notice that the undeclared root at `root` is missing its
/// settings file.
fn missing_settings(root: &Path) -> String {
    format!(
        "{}: .wiki/settings.json missing; restore it from git, or run `wiki update` to recreate it with default settings",
        root.display()
    )
}

/// Reads the tree under `root` as relative paths, each with its contents
/// when it is a file.
fn read_tree(root: &Path) -> TestResult<BTreeMap<PathBuf, Option<Vec<u8>>>> {
    let mut tree = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root)?.to_path_buf();
            if path.is_dir() {
                tree.insert(relative, None);
                pending.push(path);
            } else {
                tree.insert(relative, Some(fs::read(&path)?));
            }
        }
    }
    Ok(tree)
}
