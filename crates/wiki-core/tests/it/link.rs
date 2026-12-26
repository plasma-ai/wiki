//! Tests for the filesystem and policy boundaries of external links.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use test_case::test_case;
use wiki_core::Context;
use wiki_core::link;
use wiki_core::link::LinkWikiError;
use wiki_core::link::Links;
use wiki_core::link::Noticed;
use wiki_core::notice::Notice;
use wiki_core::root::Places;
use wiki_core::settings::Settings;

use crate::lint::findings;
use crate::lint::index;
use crate::lint::wiki;
use crate::support;
use crate::support::TestResult;
use crate::support::Wiki;

const MANUAL: &str = r#"{"links":{"external":["../manual"]}}"#;

/// Checks that lexical joins keep a double leading separator and clamp
/// parent steps at the filesystem root.
#[test_case("a/./b//c/", "/w/a/b/c"; "redundant components")]
#[test_case("../../../x", "/x"; "past the root")]
#[test_case("/abs/../path", "/path"; "absolute")]
#[test_case("//two/x", "//two/x"; "two separators")]
#[test_case("///three", "/three"; "three separators")]
fn a_target_is_normalized_before_containment(target: &str, expected: &str) {
    assert_eq!(link::joined(Path::new("/w"), target).as_os_str(), expected);
}

/// Checks that a suggested entry admits the target as narrowly as
/// possible and never points back into the wiki.
#[test]
fn outside_folders_are_suggested_only_when_they_can_be_allowed() -> TestResult {
    let wiki = wiki("{}", &[("../src/tool", ""), ("core/page.md", "")])?;
    let root = &wiki.root;
    unix::fs::symlink(root, root.join("../alias"))?;
    for (target, entry) in [
        ("../src", Some("../src")),
        ("../src/tool/below/file", Some("../src")),
        ("../src/missing/below/file", Some("../src/missing/below")),
        ("../alias/core/file", None),
        ("../alias/absent/file", None),
        (r"../src\other/file", None),
        ("../src/a\0b/file", None),
        ("/file", None),
    ] {
        let joined = link::joined(root, target);
        assert_eq!(
            link::outside_entry(root, &joined).as_deref(),
            entry,
            "{target}"
        );
    }
    Ok(())
}

/// Checks that a missing nested checkout suppresses stale reports for
/// its own links, and cannot supply a correction to an absolute path.
#[test]
fn a_missing_nested_checkout_shields_only_its_own_targets() -> TestResult {
    let wiki = wiki(
        r#"{"links":{"external":["../manual","../manual/lib","../manual/file"]}}"#,
        &[("../manual/file", "")],
    )?;
    let file = wiki
        .root
        .with_file_name("manual")
        .join("file")
        .display()
        .to_string();
    let prose = format!(
        "[[../manual/lib/topic]] [[../manual/file]] [[../manual/library/topic]] [[{file}]]"
    );
    fs::write(wiki.root.join("_index.md"), index("", &prose))?;
    let run = wiki.lint("");
    assert_eq!(run.result?, []);
    assert_eq!(
        run.notices,
        [
            Notice::LinkFolderMissing {
                folder: "../manual/lib".to_owned()
            },
            Notice::LinkFolderMissing {
                folder: "../manual/file".to_owned()
            },
            Notice::LinkStale {
                path: "_index.md".to_owned(),
                target: "../manual/library/topic".to_owned(),
                canonical: None,
            },
            Notice::LinkStale {
                path: "_index.md".to_owned(),
                target: file,
                canonical: None,
            },
        ]
    );
    Ok(())
}

/// Creates a guest with an indexed section.
fn with_guest() -> TestResult<Wiki> {
    wiki(
        MANUAL,
        &[
            ("../manual/.wiki/settings.json", "{}"),
            ("../manual/_index.md", ""),
            ("../manual/guides/_index.md", ""),
        ],
    )
}

/// Checks that a page wins over a directory index only inside the guest,
/// both in the verdict and in the suggested correction.
#[test]
fn only_pages_inside_the_guest_take_precedence_over_indexes() -> TestResult {
    let wiki = with_guest()?;
    support::files(
        &wiki.root,
        &[("../manual.md", ""), ("../manual/guides.md", "")],
    )?;
    let absolute = wiki.root.with_file_name("manual").display().to_string();
    let prose = format!("[[../manual]] [[{absolute}]] [[../manual/guides]] [[{absolute}/guides]]");
    fs::write(wiki.root.join("_index.md"), index("", &prose))?;
    let run = wiki.lint("");
    let issues = run.result?;
    assert_eq!(findings(&issues), [("directory_link", "_index.md")]);
    assert_eq!(
        issues[0].fields(),
        [
            ("target", "../manual".into()),
            ("canonical", "../manual/_index".into()),
        ]
    );
    assert_eq!(
        run.notices,
        [
            Notice::LinkStale {
                path: "_index.md".to_owned(),
                target: absolute.clone(),
                canonical: Some("../manual/_index".to_owned()),
            },
            Notice::LinkStale {
                path: "_index.md".to_owned(),
                target: format!("{absolute}/guides"),
                canonical: Some("../manual/guides".to_owned()),
            },
        ]
    );
    Ok(())
}

/// Checks that a folder ending in `.md` supplies neither a page by stem
/// nor a correction to a relative link.
#[test]
fn only_files_resolve_as_pages_by_stem() -> TestResult {
    let wiki = wiki(
        r#"{"exclude":{"patterns":["report.md/"]},"links":{"external":["../manual"]},"lint":{"strict":true}}"#,
        &[(
            "_index.md",
            &index("", "[[report]] [[../manual/report]] [[./report]]"),
        )],
    )?;
    fs::create_dir(wiki.root.join("report.md"))?;
    fs::create_dir_all(wiki.root.join("../manual/report.md"))?;
    let issues = wiki.lint("").result?;
    assert_eq!(
        findings(&issues),
        [
            ("link_stale", "_index.md"),
            ("link_stale", "_index.md"),
            ("relative_link", "_index.md"),
        ]
    );
    assert_eq!(issues[2].fields(), [("target", "./report".into())]);
    Ok(())
}

/// Checks that a hint and a verdict see the same guest policy. A repaired
/// settings file takes effect on the next run.
#[test]
fn hints_and_verdicts_share_a_guest_policy() -> TestResult {
    let wiki = with_guest()?;
    let folders = wiki.settings.links()?;
    let links = Links::new(&wiki.root, folders, wiki.places(), &[], &wiki.git);
    let marker = wiki.root.join("../manual/.wiki/settings.json");
    let target = link::joined(&wiki.root, "../manual/guides");
    let mut notices = Noticed::default();
    fs::write(&marker, "{")?;
    assert_eq!(
        links.external_spelling(&target, support::running(), &mut notices)?,
        None
    );
    fs::write(&marker, "{}")?;
    assert!(matches!(
        links.external_index_target(&target, support::running(), &mut notices),
        Err(LinkWikiError::Settings { .. })
    ));
    let links = Links::new(&wiki.root, folders, wiki.places(), &[], &wiki.git);
    assert_eq!(
        links
            .external_index_target(&target, support::running(), &mut notices)?
            .as_deref(),
        Some("../manual/guides/_index")
    );
    Ok(())
}

/// Checks that a broken guest marker prevents a spelling suggestion,
/// but fails a verdict that actually needs the guest's policy.
#[test_case("loop", libc::ELOOP; "marker symlink loop")]
#[test_case("file", libc::EACCES; "unreadable file")]
#[test_case("folder", libc::EACCES; "unsearchable control folder")]
fn an_unreadable_guest_is_named_relative_to_the_host(fault: &str, errno: i32) -> TestResult {
    let wiki = with_guest()?;
    let target = wiki.root.with_file_name("manual").join("guides");
    let prose = format!("[[{}]] [[../manual/guides]]", target.display());
    fs::write(wiki.root.join("_index.md"), index("", &prose))?;
    let control = wiki.root.join("../manual/.wiki");
    let marker = control.join("settings.json");
    let locked = if fault == "loop" {
        fs::remove_file(&marker)?;
        unix::fs::symlink("settings.json", &marker)?;
        None
    } else {
        let path = if fault == "file" { marker } else { control };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000))?;
        Some(path)
    };
    let run = wiki.lint("");
    if let Some(path) = locked {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    assert_eq!(
        run.notices,
        [Notice::LinkStale {
            path: "_index.md".to_owned(),
            target: target.display().to_string(),
            canonical: None,
        }]
    );
    let error = run.result.expect_err("unreadable guest policy");
    let reason = io::Error::from_raw_os_error(errno);
    let expected =
        format!("links.external wiki '../manual': Cannot read .wiki/settings.json: {reason}");
    assert!(error.to_string().starts_with(&expected), "{error}");
    Ok(())
}

/// Checks that listing the parent admits a sibling, leaves the host
/// internal and never treats home settings as guest policy.
#[test_case(false; "home")]
#[test_case(true; "linked configuration")]
fn home_settings_do_not_turn_siblings_into_guest_wikis(linked: bool) -> TestResult {
    let wiki = wiki(
        r#"{"links":{"external":[".."]}}"#,
        &[("../sub/_index.md", ""), ("../.wiki/settings.json", "{")],
    )?;
    let config = wiki.root.with_file_name(".wiki");
    let other = wiki.root.join("other");
    if linked {
        fs::create_dir(&other)?;
        unix::fs::symlink(&config, other.join(".wiki"))?;
    }
    let places = Places {
        home: Some(if linked { &other } else { wiki.dir.path() }),
        ..wiki.places()
    };
    let links = Links::new(&wiki.root, wiki.settings.links()?, places, &[], &wiki.git);
    let target = wiki.root.with_file_name("sub");
    fs::set_permissions(&config, fs::Permissions::from_mode(0o000))?;
    let spelling = links.external_spelling(&target, support::running(), &mut Noticed::default());
    fs::set_permissions(config, fs::Permissions::from_mode(0o700))?;
    assert_eq!(spelling?.as_deref(), Some("../sub"));
    let host = wiki.root.join(".wiki/settings.json");
    assert_eq!(
        links.external_spelling(&host, support::running(), &mut Noticed::default())?,
        None
    );
    Ok(())
}

/// Checks that a guest above the host can index a sibling, even when
/// an intermediate directory name cannot be decoded.
#[cfg_attr(target_os = "linux", test_case(OsStr::from_bytes(b"caf\xe9"); "non UTF-8 path"))]
#[test_case(OsStr::new("shelf"); "ordinary path")]
fn a_guest_above_the_host_can_index_a_sibling(name: &OsStr) -> TestResult {
    let wiki = wiki("{}", &[])?;
    let shelf = wiki.root.join(name);
    support::files(
        &shelf,
        &[
            ("host/.wiki/settings.json", MANUAL),
            ("manual/_index.md", ""),
        ],
    )?;
    let root = shelf.join("host");
    let settings = Settings::new(root.clone(), Vec::new());
    let links = Links::new(&root, settings.links()?, wiki.places(), &[], &wiki.git);
    let target = shelf.join("manual");
    let spelling = links.external_spelling(&target, support::running(), &mut Noticed::default())?;
    assert_eq!(spelling.as_deref(), Some("../manual/_index"));
    Ok(())
}

/// Checks that a looping home still lets the guest resolve, while
/// missing home information, cancellation and Git launch errors propagate.
#[test]
fn a_spelling_suggestion_preserves_failures_outside_guest_policy() -> TestResult {
    let wiki = with_guest()?;
    wiki.git(&["init", "-q", "../manual"])?;
    let settings = &wiki.settings;
    let target = link::joined(&wiki.root, "../manual/guides");
    let home = wiki.root.join("../loop");
    unix::fs::symlink("loop", &home)?;
    let places = Places {
        cwd: Ok(&wiki.root),
        home: Some(&home),
    };
    let links = Links::new(&wiki.root, settings.links()?, places, &[], &wiki.git);
    let mut notices = Noticed::default();
    let spelling = links.external_spelling(&target, support::running(), &mut notices)?;
    assert_eq!(spelling.as_deref(), Some("../manual/guides/_index"));

    let stopped = AtomicBool::new(true);
    assert!(matches!(
        links.external_spelling(&target, Context::new(&stopped), &mut notices),
        Err(LinkWikiError::Interrupted(_))
    ));
    let places = Places {
        cwd: Ok(&wiki.root),
        home: None,
    };
    let links = Links::new(&wiki.root, settings.links()?, places, &[], &wiki.git);
    assert!(matches!(
        links.external_spelling(&target, support::running(), &mut notices),
        Err(LinkWikiError::Home(_))
    ));
    fs::write(wiki.dir.path().join("git"), "")?;
    let git = support::git_on(wiki.dir.path().as_os_str());
    let links = Links::new(&wiki.root, settings.links()?, wiki.places(), &[], &git);
    assert!(matches!(
        links.external_spelling(&target, support::running(), &mut notices),
        Err(LinkWikiError::Walk(_))
    ));
    Ok(())
}
