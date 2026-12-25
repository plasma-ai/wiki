//! Tests for the targets, corrections and notices of prose wikilinks.

use std::collections::HashSet;
use std::fs;
use std::os::unix;

use test_case::test_case;
use wiki_core::RelativePath;
use wiki_core::link::Links;
use wiki_core::link::SharedFence;
use wiki_core::lint::LinkCheck;
use wiki_core::notice::Notice;
use wiki_core::walk::PatternSource;

use crate::lint::findings;
use crate::lint::header;
use crate::lint::index;
use crate::lint::wiki;
use crate::lint_wiki::section;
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
    let wiki = wiki("{}", &[("_index.md", &index("", &prose))])?;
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

/// Returns the second page of the indexed section with the given prose.
fn page(body: &str) -> String {
    format!("{}\n{body}\n", header("notes/b", "Other."))
}

/// Checks that links in a scoped page still resolve from the wiki root
/// and that the suggested spellings make the same scope clean.
#[test]
fn scoped_fixes_preserve_anchors_and_table_aliases() -> TestResult {
    let wiki = section("{}")?;
    fs::write(wiki.root.join("root.md"), "# Outside the scope\n")?;
    let path = "notes/b.md";
    let absolute = wiki.root.join("root").display().to_string();
    let prose = format!(
        "[[a#steps\\|Peer]] [[a#steps|repeat]] [[./a]] [[./a|again]] \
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
        ("./a", "notes/a"),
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
            target: r"a#steps\|Peer".to_owned(),
            canonical: Some(r"notes/a#steps\|Peer".to_owned()),
        }]
    );

    let fixed = r"[[notes/a#steps\|Peer]] [[notes/a]] [[root]] [[notes/_index#top\|T]] [[#local]]";
    fs::write(wiki.root.join(path), page(fixed))?;
    let clean = wiki.lint("notes");
    assert_eq!(clean.result?, []);
    assert_eq!(clean.notices, []);
    Ok(())
}

/// Checks that a live external target wins over a match relative
/// to the page's folder, and ambiguous misses offer only usable fixes.
#[test]
fn link_repairs_depend_on_which_reading_reaches_a_target() -> TestResult {
    let wiki = section(r#"{"links":{"external":["../manual"]},"lint":{"strict":true}}"#)?;
    support::files(
        &wiki.root,
        &[
            ("guide.md", ""),
            ("manual/page.md", ""),
            ("manual/local.md", ""),
            ("../manual/.wiki/settings.json", "{}"),
            ("../manual/page.md", ""),
            ("../manual/picture.png", ""),
        ],
    )?;
    unix::fs::symlink(&wiki.root, wiki.root.join("../alias"))?;
    let picture = wiki.root.with_file_name("manual").join("picture.png");
    let absolute = format!("{}#front|pic", picture.display());
    let prose = format!(
        "[[../manual/page]] [[../manual/local]] [[../guide|G]] [[../guide|again]] \
         [[./absent]] [[a/../guide]] [[{absolute}]] [[a[b]] [[a[b|again]] \
         [[../manual/page.md]] [[..]] [[../alias/missing]]"
    );
    fs::write(wiki.root.join("notes/b.md"), page(&prose))?;
    let run = wiki.lint("notes");
    let issues = run.result?;
    assert!(run.notices.is_empty());
    let expected = [
        (
            "relative_link",
            vec![("target", "../manual/local"), ("canonical", "manual/local")],
        ),
        (
            "outside_link",
            vec![
                ("target", "../guide"),
                ("folder", ".."),
                ("canonical", "guide"),
            ],
        ),
        ("relative_link", vec![("target", "./absent")]),
        (
            "relative_link",
            vec![("target", "a/../guide"), ("canonical", "guide")],
        ),
        (
            "link_stale",
            vec![
                ("target", &absolute),
                ("canonical", "../manual/picture.png#front|pic"),
            ],
        ),
        ("link_stale", vec![("target", "a[b")]),
        ("outside_link", vec![("target", ".."), ("folder", "..")]),
        ("outside_link", vec![("target", "../alias/missing")]),
    ];
    assert_eq!(issues.len(), expected.len(), "{issues:?}");
    for (issue, (kind, fields)) in issues.iter().zip(expected) {
        assert_eq!((issue.kind().name(), issue.path()), (kind, "notes/b.md"));
        let fields: Vec<_> = fields
            .into_iter()
            .map(|(name, value)| (name, value.into()))
            .collect();
        assert_eq!(issue.fields(), fields);
    }
    assert_eq!(
        issues[1].text(),
        "notes/b.md: Link [[../guide|G]] points outside every links.external folder \
         (add '..' to links.external in .wiki/settings.json to allow it, or use [[guide|G]])"
    );
    assert_eq!(
        issues[7].text(),
        "notes/b.md: Link [[../alias/missing]] points outside every links.external folder"
    );
    Ok(())
}

/// Checks that even when a later page runs first, an unavailable Git
/// fence is noted at its earliest use, once per guest spelling.
#[test]
fn guest_fence_warnings_follow_the_first_link_in_reading_order() -> TestResult {
    let wiki = wiki(
        r#"{"links":{"external":["../manual","../mirror"]}}"#,
        &[
            ("../manual/.wiki/settings.json", "{}"),
            ("../manual/guides/_index.md", ""),
        ],
    )?;
    wiki.git(&["init", "-q", ".."])?;
    unix::fs::symlink("manual", wiki.root.join("../mirror"))?;
    let git = support::git_on(wiki.dir.path().as_os_str());
    let settings = &wiki.settings;
    let links = Links::new(&wiki.root, settings.links()?, wiki.places(), &[], &git);
    let fence = SharedFence::default();
    let check = LinkCheck::new(&links, PatternSource::Settings(settings), &fence, false);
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
