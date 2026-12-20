//! Tests for the plan's types: which texts a plan keeps of a file, the
//! order it holds its files in, and what an index sees of another file.
//!
//! No planner is behind these types here, so each test builds what a stage
//! would hand on.

use test_case::test_case;
use wiki_core::RelativePath;
use wiki_core::notice::Notice;
use wiki_core::plan::ChildFields;
use wiki_core::plan::Children;
use wiki_core::plan::Kept;
use wiki_core::plan::Listed;
use wiki_core::plan::Plan;
use wiki_core::plan::Position;
use wiki_core::plan::Source;
use wiki_core::plan::Staged;

use crate::support::TestResult;

/// The stamp of a test's plan.
const NOW: &str = "2026-01-02T03:04:05Z";

/// Returns what a stage read of a file that holds `text`.
fn source(text: &str, crlf: bool) -> Source {
    Source {
        text: Some(text.to_owned()),
        crlf,
    }
}

/// Returns what a stage hands on of the file `path` at `position`, with the
/// one notice that names the file.
fn staged(position: Position, path: &str, kept: Option<Kept>) -> TestResult<Staged> {
    Ok(Staged {
        position,
        path: RelativePath::new(path)?,
        conflicted: false,
        kept,
        notices: vec![Notice::PageAdopt {
            path: path.to_owned(),
            title: None,
        }],
    })
}

/// Returns the fields of a file whose category is `category`.
fn fields(category: &str) -> ChildFields {
    ChildFields {
        category: Ok(category.to_owned()),
        desc: Ok(None),
        planned_desc: Ok(None),
    }
}

/// Checks that a file a write leaves as it is keeps no text, unless git
/// lists it.
#[test_case(false, false ; "a file that stays as it is")]
#[test_case(false, true ; "a file git lists")]
#[test_case(true, false ; "a file with a carriage return")]
#[test_case(true, true ; "a listed file with a carriage return")]
fn an_unchanged_text_is_kept_only_for_a_later_reader(crlf: bool, listed: bool) {
    let kept = Kept::admit(source("text\n", crlf), "text\n".to_owned(), listed);
    assert_eq!(kept.is_some(), crlf || listed);
    if let Some(kept) = kept {
        assert_eq!(kept.baseline(), Some("text\n"));
        assert_eq!(kept.text(), "text\n");
        assert!(!kept.is_rewritten());
        assert_eq!(kept.changes(), crlf);
    }
}

/// Checks that a file whose planned text is not the text read keeps both,
/// whether or not git lists it.
#[test_case(false ; "an unlisted file")]
#[test_case(true ; "a file git lists")]
fn a_rewritten_file_keeps_both_texts(listed: bool) -> TestResult {
    let kept = Kept::admit(source("read\n", false), "planned\n".to_owned(), listed)
        .ok_or_else(|| anyhow::anyhow!("a rewritten file should be kept"))?;
    assert_eq!(kept.baseline(), Some("read\n"));
    assert_eq!(kept.text(), "planned\n");
    assert!(kept.is_rewritten());
    assert!(kept.changes());
    Ok(())
}

/// Checks that an index that is not there keeps the text to create it with,
/// and no baseline.
#[test]
fn a_missing_index_keeps_its_planned_text() -> TestResult {
    let absent = Source {
        text: None,
        crlf: false,
    };
    let kept = Kept::admit(absent, "fresh\n".to_owned(), false)
        .ok_or_else(|| anyhow::anyhow!("a file to create should be kept"))?;
    assert_eq!(kept.baseline(), None);
    assert_eq!(kept.text(), "fresh\n");
    assert!(kept.is_rewritten());
    Ok(())
}

/// Checks that a staged text replaces the planned one and leaves the text
/// read, and that staging the text read leaves nothing to write.
#[test]
fn a_staged_text_replaces_the_planned_one() -> TestResult {
    let mut kept = Kept::admit(source("read\n", false), "read\n".to_owned(), true)
        .ok_or_else(|| anyhow::anyhow!("a listed file should be kept"))?;
    kept.stage("stamped\n".to_owned());
    assert_eq!(kept.baseline(), Some("read\n"));
    assert_eq!(kept.text(), "stamped\n");
    assert!(kept.changes());

    kept.stage("again\n".to_owned());
    assert_eq!(kept.baseline(), Some("read\n"));
    assert_eq!(kept.text(), "again\n");

    kept.stage("read\n".to_owned());
    assert_eq!(kept.baseline(), Some("read\n"));
    assert!(!kept.is_rewritten());
    assert!(!kept.changes());
    Ok(())
}

/// Checks that a plan holds its files and their notices in v1's order,
/// every page and then every index, whatever order the stages hand them
/// over in, and that a notice emitted later comes last.
#[test]
fn a_plan_holds_its_files_in_the_order_v1_plans_them() -> TestResult {
    let rewritten = |text: &str| Kept::admit(source("read\n", false), text.to_owned(), false);
    let unchanged = Kept::admit(source("read\n", false), "read\n".to_owned(), true);
    let mut conflicted = staged(Position::Page(1), "a/y.md", None)?;
    conflicted.conflicted = true;
    let mut plan = Plan::new(
        NOW.to_owned(),
        vec![
            staged(Position::Index(1), "_index.md", rewritten("root\n"))?,
            conflicted,
            staged(Position::Index(0), "a/_index.md", unchanged)?,
            staged(Position::Page(0), "a/x.md", rewritten("x\n"))?,
        ],
    );
    assert_eq!(plan.now(), NOW);

    let files: Vec<_> = plan
        .files()
        .map(|(position, path)| (position, path.as_str()))
        .collect();
    assert_eq!(
        files,
        [
            (Position::Page(0), "a/x.md"),
            (Position::Page(1), "a/y.md"),
            (Position::Index(0), "a/_index.md"),
            (Position::Index(1), "_index.md"),
        ]
    );

    let changes: Vec<_> = plan
        .changes()
        .map(|(path, kept)| (path.as_str(), kept.text()))
        .collect();
    assert_eq!(changes, [("a/x.md", "x\n"), ("_index.md", "root\n")]);

    let marked: Vec<_> = plan.conflicted().map(RelativePath::as_str).collect();
    assert_eq!(marked, ["a/y.md"]);

    plan.emit(Notice::Restamp {
        path: "a/_index.md".to_owned(),
    });
    let named: Vec<_> = plan.notices().iter().map(Notice::description).collect();
    assert_eq!(
        named,
        [
            "Adopted bare page: a/x.md (frontmatter added)",
            "Adopted bare page: a/y.md (frontmatter added)",
            "Adopted bare page: a/_index.md (frontmatter added)",
            "Adopted bare page: _index.md (frontmatter added)",
            "Restamped a/_index.md: edited since its updated: stamp",
        ]
    );
    Ok(())
}

/// Checks that a plan gives the texts of a file by its position, none for a
/// file it kept nothing of or does not hold, and that a text staged for a
/// kept file makes the file one a write changes.
#[test]
fn a_plan_gives_a_files_texts_by_its_position() -> TestResult {
    let listed = Kept::admit(source("read\n", false), "read\n".to_owned(), true);
    let mut plan = Plan::new(
        NOW.to_owned(),
        vec![
            staged(Position::Page(0), "x.md", listed)?,
            staged(Position::Page(2), "z.md", None)?,
        ],
    );
    assert_eq!(
        plan.kept(Position::Page(0)).and_then(Kept::baseline),
        Some("read\n")
    );
    assert_eq!(plan.kept(Position::Page(1)), None);
    assert_eq!(plan.kept(Position::Page(2)), None);
    assert_eq!(plan.kept(Position::Index(0)), None);
    assert_eq!(plan.changes().count(), 0);
    assert!(plan.kept_mut(Position::Page(2)).is_none());

    plan.kept_mut(Position::Page(0))
        .ok_or_else(|| anyhow::anyhow!("the listed file should be kept"))?
        .stage("stamped\n".to_owned());
    let changes: Vec<_> = plan
        .changes()
        .map(|(path, kept)| (path.as_str(), kept.text()))
        .collect();
    assert_eq!(changes, [("x.md", "stamped\n")]);
    Ok(())
}

/// Checks that a file git lists is found under either normal form of its
/// name, and that no other file is.
#[test]
fn a_listed_file_is_found_under_either_normal_form() -> TestResult {
    let composed = "caf\u{e9}/note.md";
    let decomposed = "cafe\u{301}/note.md";
    for (listed, walked) in [
        (composed, composed),
        (composed, decomposed),
        (decomposed, composed),
    ] {
        let listing = Listed::new([listed]);
        assert!(
            listing.holds(&RelativePath::new(walked)?),
            "{listed:?} listed, {walked:?} walked"
        );
        assert!(!listing.holds(&RelativePath::new("cafe/note.md")?));
    }
    assert!(!Listed::default().holds(&RelativePath::new(composed)?));
    Ok(())
}

/// Checks that an index sees the fields of the files v1 plans before it,
/// every page and the indexes of the folders that come later in the walk,
/// and that a reader of the whole plan sees every file's.
#[test]
fn an_index_sees_the_files_planned_before_it() -> TestResult {
    let page = RelativePath::new("a/x.md")?;
    let deeper = RelativePath::new("a/b/_index.md")?;
    let own = RelativePath::new("a/_index.md")?;
    let above = RelativePath::new("_index.md")?;
    let pages = [
        (&page, Position::Page(7), fields("page")),
        (&deeper, Position::Index(0), fields("deeper")),
        (&own, Position::Index(1), fields("own")),
        (&above, Position::Index(2), fields("above")),
    ];
    let mut children = Children::default();
    for (path, position, fields) in &pages {
        children.insert(path, *position, fields);
    }

    let reader = Position::Index(1);
    assert_eq!(children.seen_from(reader, &page), Some(&fields("page")));
    assert_eq!(children.seen_from(reader, &deeper), Some(&fields("deeper")));
    assert_eq!(children.seen_from(reader, &own), None);
    assert_eq!(children.seen_from(reader, &above), None);
    assert_eq!(children.get(&above), Some(&fields("above")));

    let unplanned = RelativePath::new("a/gone.md")?;
    assert_eq!(children.seen_from(reader, &unplanned), None);
    assert_eq!(children.get(&unplanned), None);
    Ok(())
}
