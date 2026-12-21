//! Tests for the targets, corrections and notices of prose wikilinks.

use std::collections::HashSet;
use std::fs;
use std::os::unix;

use test_case::test_case;
use wiki_core::RelativePath;
use wiki_core::link::LinkWikiError;
use wiki_core::link::Links;
use wiki_core::link::SharedFence;
use wiki_core::lint::LinkCheck;
use wiki_core::lint::LintError;
use wiki_core::notice::Notice;
use wiki_core::settings::Settings;
use wiki_core::walk::PatternSource;

use crate::lint::STAMPS;
use crate::lint::Wiki;
use crate::lint::findings;
use crate::lint::index;
use crate::support;
use crate::support::TestResult;

/// Checks that a link sample cannot consume the first real link after its region.
#[test_case("[[unfinished"; "open target")]
#[test_case("[[example|unfinished"; "open alias")]
fn an_unfinished_sample_stops_at_the_end_of_its_region(sample: &str) -> TestResult {
    let prose = format!(
        "[[./before]]\n<!-- start: no-lint -->\n[[./hidden]] {sample}\n<!-- end: no-lint -->\n\
         [[../other/file]] [[./before]]"
    );
    let wiki = Wiki::new("{}", &[("_index.md", &index("", &prose))])?;
    let run = wiki.lint("");
    let issues = run.result?;
    assert_eq!(
        findings(&issues),
        [
            ("relative_link", "_index.md"),
            ("outside_link", "_index.md")
        ]
    );
    assert_eq!(
        issues[1].fields(),
        [
            ("target", "../other/file".into()),
            ("folder", "../other".into())
        ]
    );
    assert!(run.notices.is_empty());
    Ok(())
}

/// Checks that links in a scoped page still resolve from the wiki root
/// and that the suggested spellings make the same scope clean.
#[test]
fn scoped_fixes_preserve_anchors_and_table_aliases() -> TestResult {
    let wiki = Wiki::new(
        "{}",
        &[
            ("_index.md", &index("", "[[outside_the_scope]]")),
            ("root.md", "# Outside the scope\n"),
            (
                "notes/_index.md",
                &format!(
                    "---\nname: notes\ndesc: Notes.\n{STAMPS}\n---\n\n# notes\n\n[[_index|..]]\n\n\
                     [[notes/peer|peer]]: Peer.\n\n[[notes/sample|sample]]: Sample.\n\n***\n\n[[root]]\n"
                ),
            ),
            (
                "notes/peer.md",
                &format!("---\nname: notes/peer\ndesc: Peer.\n{STAMPS}\n---\n\n# notes/peer\n"),
            ),
        ],
    )?;
    let path = "notes/sample.md";
    let page = |body: &str| {
        format!(
            "---\nname: notes/sample\ndesc: Sample.\n{STAMPS}\n---\n\n# notes/sample\n\n{body}\n"
        )
    };
    let absolute = wiki.root.join("root").display().to_string();
    let prose = format!(
        "[[peer#steps\\|Peer]] [[peer#steps|repeat]] [[./peer]] [[./peer|again]] \
         [[{absolute}]] [[{absolute}|again]] [[notes#top\\|T]] [[notes#top|repeat]]"
    );
    fs::write(wiki.root.join(path), page(&prose))?;
    let run = wiki.lint("notes");
    let issues = run.result?;
    assert_eq!(
        findings(&issues),
        [
            ("relative_link", path),
            ("absolute_link", path),
            ("directory_link", path),
        ]
    );
    for (issue, (target, canonical)) in issues.iter().zip([
        ("./peer", "notes/peer"),
        (absolute.as_str(), "root"),
        ("notes#top", "notes/_index#top"),
    ]) {
        assert_eq!(
            issue.fields(),
            [("target", target.into()), ("canonical", canonical.into())]
        );
    }
    assert!(issues[2].text().ends_with(r"(use [[notes/_index#top\|T]])"));
    assert_eq!(
        run.notices,
        [Notice::LinkStale {
            path: path.to_owned(),
            target: r"peer#steps\|Peer".to_owned(),
            canonical: Some(r"notes/peer#steps\|Peer".to_owned()),
        }]
    );

    let fixed =
        r"[[notes/peer#steps\|Peer]] [[notes/peer]] [[root]] [[notes/_index#top\|T]] [[#local]]";
    fs::write(wiki.root.join(path), page(fixed))?;
    let clean = wiki.lint("notes");
    assert_eq!(clean.result?, []);
    assert_eq!(clean.notices, []);
    Ok(())
}

/// Checks that a live external target wins over a match relative
/// to the page's folder.
#[test]
fn link_repairs_depend_on_which_reading_reaches_a_target() -> TestResult {
    let wiki = Wiki::new(
        r#"{"links":{"external":["../manual"]}}"#,
        &[
            ("guide.md", ""),
            ("manual/page.md", ""),
            ("manual/local.md", ""),
            ("../manual/page.md", ""),
            ("../manual/picture.png", ""),
        ],
    )?;
    let settings = Settings::new(wiki.root.clone(), Vec::new());
    let links = Links::new(&wiki.root, settings.links()?, wiki.places(), &[], &wiki.git);
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, true);
    let path = RelativePath::new("notes/page.md")?;
    unix::fs::symlink(&wiki.root, wiki.root.join("../alias"))?;
    let absolute = wiki
        .root
        .join("../manual/picture.png")
        .canonicalize()?
        .display()
        .to_string();
    let prose = format!(
        "[[../manual/page]] [[../manual/local]] [[../guide|G]] [[../guide|again]] \
         [[./absent]] [[a/../guide]] [[{absolute}#front|pic]] [[a[b]] [[a[b|again]] \
         [[../manual/page.md]] [[..]] [[../alias/missing]]"
    );
    let run = check
        .lint_stale_links(&path, &prose, support::running())
        .place(&mut HashSet::new());
    let issues = run.result?;
    assert!(run.notices.is_empty());
    assert_eq!(
        findings(&issues),
        [
            ("relative_link", "notes/page.md"),
            ("outside_link", "notes/page.md"),
            ("relative_link", "notes/page.md"),
            ("relative_link", "notes/page.md"),
            ("link_stale", "notes/page.md"),
            ("link_stale", "notes/page.md"),
            ("outside_link", "notes/page.md"),
            ("outside_link", "notes/page.md"),
        ]
    );
    assert_eq!(
        issues[0].fields(),
        [
            ("target", "../manual/local".into()),
            ("canonical", "manual/local".into())
        ]
    );
    assert_eq!(
        issues[1].fields(),
        [
            ("target", "../guide".into()),
            ("folder", "..".into()),
            ("canonical", "guide".into()),
        ]
    );
    assert!(issues[1].text().contains("use [[guide|G]]"));
    assert_eq!(issues[2].fields(), [("target", "./absent".into())]);
    assert_eq!(
        issues[3].fields(),
        [
            ("target", "a/../guide".into()),
            ("canonical", "guide".into())
        ]
    );
    assert_eq!(
        issues[4].fields(),
        [
            ("target", format!("{absolute}#front|pic").into()),
            ("canonical", "../manual/picture.png#front|pic".into()),
        ]
    );
    assert_eq!(issues[5].fields(), [("target", "a[b".into())]);
    assert_eq!(
        issues[6].fields(),
        [("target", "..".into()), ("folder", "..".into())]
    );
    assert_eq!(issues[7].fields(), [("target", "../alias/missing".into())]);
    assert!(
        issues[7]
            .text()
            .ends_with("outside every links.external folder")
    );
    Ok(())
}

/// Checks that a guest error stops the report at the first failing
/// file, retaining only notes up through the failing link.
#[test_case(1; "one worker")]
#[test_case(4; "four workers")]
fn guest_errors_and_notes_follow_document_order(threads: usize) -> TestResult {
    let wiki = Wiki::new(
        r#"{"links":{"external":["../first","../second"]}}"#,
        &[
            ("_index.md", &index("", "See [[early]].")),
            ("a.md", "[[before]] [[../first/miss]] [[after]]"),
            ("b.md", "[[later]] [[../second/miss]]"),
            ("../first/.wiki/settings.json", r#"{"exclude":1}"#),
            ("../second/.wiki/settings.json", "{"),
        ],
    )?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let run = pool.install(|| wiki.lint(""));
    let Err(LintError::Links(LinkWikiError::Settings { folder, .. })) = run.result else {
        anyhow::bail!("expected a guest settings error, got {:?}", run.result);
    };
    assert_eq!(folder, "../first");
    assert_eq!(
        run.notices,
        [
            Notice::LinkStale {
                path: "_index.md".to_owned(),
                target: "early".to_owned(),
                canonical: None
            },
            Notice::LinkStale {
                path: "a.md".to_owned(),
                target: "before".to_owned(),
                canonical: None
            },
        ]
    );
    Ok(())
}

/// Checks that even when a later page runs first, an unavailable Git
/// fence is noted at its earliest use, once per guest spelling.
#[test]
fn guest_fence_warnings_follow_the_first_link_in_reading_order() -> TestResult {
    let wiki = Wiki::new(
        r#"{"links":{"external":["../manual","../mirror"]}}"#,
        &[
            ("../manual/.wiki/settings.json", "{}"),
            ("../manual/guides/_index.md", ""),
        ],
    )?;
    wiki.git(&["init", "-q", ".."])?;
    unix::fs::symlink("manual", wiki.root.join("../mirror"))?;
    let git = support::git_on(wiki.home.as_os_str());
    let settings = Settings::new(wiki.root.clone(), Vec::new());
    let links = Links::new(&wiki.root, settings.links()?, wiki.places(), &[], &git);
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, false);
    let later = check.lint_stale_links(
        &RelativePath::new("b.md")?,
        "[[../manual/guides]] [[../manual/guides|again]] [[../mirror/guides]]",
        support::running(),
    );
    let first = check.lint_stale_links(
        &RelativePath::new("a.md")?,
        "[[missing]] [[../manual/guides]]",
        support::running(),
    );
    let mut placed = HashSet::new();
    let first = first.place(&mut placed);
    let later = later.place(&mut placed);
    assert_eq!(findings(&first.result?), [("directory_link", "a.md")]);
    assert_eq!(
        first.notices,
        [
            Notice::LinkStale {
                path: "a.md".to_owned(),
                target: "missing".to_owned(),
                canonical: None
            },
            Notice::GitFenceUnavailable,
        ]
    );
    assert_eq!(findings(&later.result?), [("directory_link", "b.md"); 2]);
    assert_eq!(later.notices, [Notice::GitFenceUnavailable]);
    Ok(())
}
