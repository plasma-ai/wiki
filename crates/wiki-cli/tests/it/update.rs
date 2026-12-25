//! Publishing a tree, previewing repairs and recovering from a stopped update.

use std::fs;
use std::io;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::os::unix::process::ExitStatusExt as _;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use std::time::UNIX_EPOCH;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::git;
use crate::support::signal;
use crate::support::spawned::Spawned;
use crate::support::tree::tree;

/// The time of the first publication.
const NOW: &str = "2026-03-04T05:06:07Z";

/// The notice that accompanies every use of the fixed clock.
const PINNED: &str =
    "warning: WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n";

/// An empty root index with authored prose.
const INDEX: &str = "---\nname: wiki\ndesc: Notes.\ncreated: 2020-01-01T00:00:00Z\n\
    updated: 2020-01-01T00:00:00Z\n---\n\n# wiki\n\n***\n\nOverview.\n";

/// Enough writes to interrupt after the first page, with more notices than a pipe can hold.
const PAGES: usize = 1_200;

/// Checks that a preview, lint and publication agree on a new page and its two indexes.
#[test]
fn publishing_a_new_folder_keeps_the_authors_heading_and_body() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("wiki");
    let created = "2026-01-01T00:00:00Z";
    let init = frozen(&sandbox, &["init"], created)?;
    assert!(init.status.success(), "{init}");
    assert!(init.stderr.contains("OFFLINE_MODE"), "{init}");

    fs::create_dir(root.join("field"))?;
    let page = root.join("field/birds.md");
    let body = "# Winter birds\n\nTwo wrens.  \nOne owl.";
    fs::write(&page, body)?;
    fs::set_permissions(&page, fs::Permissions::from_mode(0o640))?;
    let before = tree(&root)?;

    // Pending paths and notices follow the same order regardless of worker count.
    for threads in ["1", "4"] {
        let mut command = sandbox.command(&["update", "--check", "--full"]);
        command
            .env("WIKI_THREADS", threads)
            .env("WIKI_FREEZE_TIME", NOW);
        let preview = sandbox.observe(command)?;
        assert_eq!(preview.status.code(), Some(1), "{preview}");
        assert_eq!(
            preview.stdout,
            "Would update: field/birds.md\n\
            Would update: field/_index.md\nWould update: _index.md\n"
        );
        assert_eq!(
            preview.stderr,
            format!(
                "{PINNED}\
                Would adopt bare page: field/birds.md (would seed title: from its H1)\n\
                Would create index: field/_index.md\n\
                Would add link: [[field/birds|birds]] in field/_index.md\n\
                Would add link: [[field/_index|field/]] in _index.md\n\n\
                3 files would change (run without --check to apply).\n"
            )
        );
        assert_eq!(tree(&root)?, before);
    }

    let lint = sandbox.run(&["lint", "--json"])?;
    assert_eq!(lint.status.code(), Some(1), "{lint}");
    let report: Value = serde_json::from_str(&lint.stdout)?;
    let issues: Vec<_> = report["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .map(|issue| json!([issue["path"], issue["kind"]]))
        .collect();
    assert_eq!(
        issues,
        [
            json!(["_index.md", "requires_update"]),
            json!(["field", "missing_index"]),
            json!(["field/birds.md", "requires_update"]),
            json!(["field/birds.md", "bare_page"]),
        ]
    );
    assert_eq!(tree(&root)?, before);

    let written = frozen(&sandbox, &["update"], NOW)?;
    assert!(written.status.success(), "{written}");
    assert_eq!(written.stdout, "");
    assert_eq!(
        written.stderr,
        format!(
            "{PINNED}Adopted 1 bare page (frontmatter added)\n\
            Created 1 new index (fill in its desc)\nAdded 2 new links\nUpdated 3 files.\n"
        )
    );
    let published = format!(
        "---\nname: field/birds\ntitle: Winter birds\ndesc: ...\n\
        tags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n---\n\n{body}"
    );
    assert_eq!(fs::read_to_string(&page)?, published);
    assert_eq!(fs::metadata(&page)?.permissions().mode() & 0o777, 0o640);
    assert_eq!(
        fs::read_to_string(root.join("field/_index.md"))?,
        format!(
            "---\nname: field\ndesc: ...\ntags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n\
            ---\n\n# field\n\n[[_index|..]]\n\n[[field/birds|birds]]: ...\n\n***\n"
        )
    );
    assert_eq!(
        fs::read_to_string(root.join("_index.md"))?,
        format!(
            "---\nname: work\ndesc: ...\ntags: []\nsources: []\ncreated: {created}\nupdated: {NOW}\n\
            ---\n\n# work\n\n[[field/_index|field/]]: ...\n\n***\n"
        )
    );

    let lint = sandbox.run(&["lint", "--json"])?;
    assert!(lint.status.success(), "{lint}");
    let report: Value = serde_json::from_str(&lint.stdout)?;
    assert_eq!(report["issues"], json!([]));
    assert_eq!(report["summary"], json!({"issues": 0, "notes": 5}));
    let read = sandbox.run(&["read", "field/birds"])?;
    assert!(read.status.success(), "{read}");
    assert_eq!(read.stdout, published);

    // Even replacing a file with identical bytes would move its timestamp.
    let old = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let files = [page, root.join("field/_index.md"), root.join("_index.md")];
    for path in &files {
        fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(old)?;
    }
    let map = sandbox.run(&["map", "--no-desc"])?;
    assert!(map.status.success(), "{map}");
    assert_eq!(map.stdout, "field/ (6/13)\n  birds (7)\n");
    let published = tree(&root)?;
    for args in [&["update", "--check"][..], &["update"]] {
        let run = frozen(&sandbox, args, "2027-01-01T00:00:00Z")?;
        assert!(run.status.success(), "{run}");
        assert_eq!(run.stdout, "");
        assert_eq!(run.stderr, format!("{PINNED}Nothing to update.\n"));
        assert_eq!(tree(&root)?, published);
        for path in &files {
            assert_eq!(fs::metadata(path)?.modified()?, old, "{}", path.display());
        }
    }
    Ok(())
}

/// Checks that a scoped repair sorts and prunes rows without losing authored text.
#[test]
fn a_scope_repairs_a_renamed_page_and_preserves_placeholder_descriptions() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let notes = root.join("notes");
    fs::create_dir(&notes)?;
    let index = notes.join("_index.md");
    let page = notes.join("zinc.md");
    let stamp = "2020-02-03T04:05:06Z";
    fs::write(
        &index,
        format!(
            "---\nname: notes\ndesc: Notes.\ncreated: {stamp}\nupdated: {stamp}\n---\n\n# notes\n\n\
            [[_index|..]]\n\n[[notes/air|air]]: Keep this.\n\n[[notes/gone|gone]]: Gone.\n\n\
            [[notes/zinc|zinc]]: Edit here.\n\n***\n\nThis is my overview.\n"
        ),
    )?;
    fs::write(
        &page,
        format!(
            "---\nname: notes/metal\ndesc: A metal.\ncategory: element\ncolor: blue # custom\n\
            created: {stamp}\nupdated: {stamp}\n---\n\n# notes/metal\n\nProse.\n"
        ),
    )?;
    let air = format!(
        "---\nname: notes/air\ndesc: ...\ncreated: {stamp}\nupdated: {stamp}\n---\n\n# notes/air\n"
    );
    fs::write(notes.join("air.md"), air.replace('\n', "\r\n"))?;
    fs::write(root.join("outside.md"), "Later.\n")?;
    let before = tree(&root)?;

    let check = sandbox.run(&["update", "notes", "--check"])?;
    assert_eq!(check.status.code(), Some(1), "{check}");
    assert_eq!(
        check.stdout,
        "Would update: notes/air.md\nWould update: notes/zinc.md\n\
        Would update: notes/_index.md\n"
    );
    assert!(
        check.stderr.contains("Would prune 1 broken link\n"),
        "{check}"
    );
    assert!(
        check
            .stderr
            .contains("warning: Would overwrite 1 link desc"),
        "{check}"
    );
    let count = sandbox.run(&["update", "notes", "--check", "--count"])?;
    assert_eq!(count.status.code(), Some(1), "{count}");
    assert_eq!(count.stdout, check.stdout);
    assert_eq!(count.stderr, check.stderr);
    assert_eq!(tree(&root)?, before);

    let write = frozen(&sandbox, &["update", "notes", "--full"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert!(
        write
            .stderr
            .contains("Pruned link: [[notes/gone|gone]] from notes/_index.md\n"),
        "{write}"
    );
    assert!(
        write.stderr.contains(
            "warning: Overwrote desc: [[notes/zinc|[element] zinc]] in notes/_index.md \
            (the page frontmatter desc wins; edit it in notes/zinc.md)\n"
        ),
        "{write}"
    );
    assert_eq!(
        fs::read_to_string(page)?,
        format!(
            "---\nname: notes/zinc\ndesc: A metal.\ncategory: element\ncolor: blue # custom\n\
            created: {stamp}\nupdated: {NOW}\n---\n\n# notes/zinc\n\nProse.\n"
        )
    );
    assert_eq!(fs::read_to_string(notes.join("air.md"))?, air);
    assert_eq!(
        fs::read_to_string(index)?,
        format!(
            "---\nname: notes\ndesc: Notes.\ncreated: {stamp}\nupdated: {NOW}\n---\n\n# notes\n\n\
            [[_index|..]]\n\n[[notes/zinc|[element] zinc]]: A metal.\n\n[[notes/air|air]]: Keep this.\n\n\
            ***\n\nThis is my overview.\n"
        )
    );
    assert_eq!(fs::read(root.join("outside.md"))?, b"Later.\n");
    assert_eq!(fs::read_to_string(root.join("_index.md"))?, INDEX);
    Ok(())
}

/// Checks that a rule in the introduction cannot stand in for a lost delimiter after a parent.
#[test]
fn a_parent_row_keeps_the_introduction_before_a_later_break() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let notes = root.join("notes");
    fs::create_dir(&notes)?;
    let index = notes.join("_index.md");
    let prefix = format!(
        "---\nname: notes\ndesc: Notes.\ncreated: {NOW}\nupdated: {NOW}\n---\n\n\
        # notes\n\n[[_index|..]]"
    );
    let prose = "Intro.\n\n***\n\nTail.\n";
    fs::write(&index, format!("{prefix}\n{prose}"))?;

    let write = frozen(&sandbox, &["update", "notes"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert_eq!(
        fs::read_to_string(&index)?,
        format!("{prefix}\n\n***\n\n{prose}")
    );
    let check = sandbox.run(&["update", "notes", "--check"])?;
    assert!(check.status.success(), "{check}");
    Ok(())
}

/// Checks that separate descriptions cannot form a conflict with each other or the prose.
#[test]
fn descriptions_cannot_assemble_a_conflict() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let index = root.join("_index.md");
    let prose = "Overview.\n\nHeading\n===\n\n>>> example()\n";
    fs::write(&index, INDEX.replace("Overview.\n", prose))?;
    for (name, desc) in [
        ("a", "Latency.\n  < 20 ms."),
        ("b", "Details.\n  =\n  > See guide."),
        ("c", "Examples.\n  <<< input."),
        ("d", "<< Inline.\n  ==\n  >> Quotation."),
    ] {
        fs::write(
            root.join(format!("{name}.md")),
            format!(
                "---\nname: {name}\ndesc: |-\n  {desc}\ncreated: {NOW}\nupdated: {NOW}\n---\n\n# {name}\n"
            ),
        )?;
    }
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    let written = fs::read_to_string(&index)?;
    let rows = "[[a|a]]: Latency.\n< 20 ms.\n\n[[b|b]]: Details.\n\\=\n> See guide.\n\n\
        [[c|c]]: Examples.\n\\<<< input.\n\n[[d|d]]: << Inline.\n==\n>> Quotation.";
    assert_eq!(
        written,
        INDEX
            .replace("updated: 2020-01-01T00:00:00Z", &format!("updated: {NOW}"))
            .replace("***\n\nOverview.\n", &format!("{rows}\n\n***\n\n{prose}"))
    );
    let check = sandbox.run(&["update", "--check"])?;
    assert!(check.status.success(), "{check}");
    assert_eq!(check.stdout, "");
    assert_eq!(check.stderr, "Nothing to update.\n");
    Ok(())
}

/// Checks that repairing a damaged delimiter and propagating marker examples converge together.
#[test]
fn a_description_cannot_turn_into_a_conflict_or_a_lint_region() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let index = root.join("_index.md");
    let page = root.join("example.md");
    let desc = concat!(
        "  Example.\n  <<<<<<< HEAD\n  <!-- start: no-lint -->\n",
        "  >>>>>>> topic\n  <!-- end: no-lint -->\n  Done.",
    );
    let source = format!(
        "---\nname: example\ndesc: |-\n{desc}\ncreated: {NOW}\nupdated: {NOW}\n---\n\n# example\n"
    );
    fs::write(&page, &source)?;
    let prose = "Overview.  \n\n[[example|Read the example]]\n\n***\n\nKeep this too.";
    let damaged = INDEX.replace(
        "***\n\nOverview.",
        &format!("[[example|example]]: ...\n\n---\n\n{prose}"),
    );
    fs::write(&index, &damaged)?;

    let lint = sandbox.run(&["lint", "--json"])?;
    assert_eq!(lint.status.code(), Some(1), "{lint}");
    let report: Value = serde_json::from_str(&lint.stdout)?;
    assert!(
        report["issues"]
            .as_array()
            .expect("issues")
            .iter()
            .any(|issue| issue["kind"] == "missing_delimiter"),
        "{lint}"
    );
    assert_eq!(fs::read_to_string(&index)?, damaged);

    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert_eq!(fs::read_to_string(&page)?, source);
    let row = "[[example|example]]: Example.\n\\<<<<<<< HEAD\n\\<!-- start: no-lint -->\n\
        \\>>>>>>> topic\n\\<!-- end: no-lint -->\nDone.";
    assert_eq!(
        fs::read_to_string(&index)?,
        INDEX
            .replace("updated: 2020-01-01T00:00:00Z", &format!("updated: {NOW}"))
            .replace("***\n\nOverview.", &format!("{row}\n\n***\n\n{prose}"))
    );
    let check = sandbox.run(&["update", "--check"])?;
    assert!(check.status.success(), "{check}");
    assert_eq!(check.stdout, "");
    Ok(())
}

/// Checks that a break in a page description stays in that row, even in the last row.
#[test_case(""; "last row")]
#[test_case("[[b|b]]: B.\n\n"; "between rows")]
fn a_thematic_break_stays_with_its_page(following: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let index = root.join("_index.md");
    let rows = format!("[[a|a]]: First.\n\n---\n\nSecond.\n\n{following}***");
    fs::write(&index, INDEX.replace("***", &rows))?;
    let mut pages = vec![("a", "|-\n  First.\n\n  ---\n\n  Second.")];
    if !following.is_empty() {
        pages.push(("b", "B."));
    }
    for (name, desc) in pages {
        fs::write(
            root.join(format!("{name}.md")),
            format!(
                "---\nname: {name}\ndesc: {desc}\ncreated: {NOW}\nupdated: {NOW}\n---\n\n# {name}\n"
            ),
        )?;
    }
    let map = sandbox.run(&["map", "--no-words"])?;
    assert!(map.status.success(), "{map}");
    assert_eq!(map.stderr, "");
    assert!(map.stdout.starts_with("a: First. --- Second.\n"), "{map}");
    let lint = sandbox.run(&["lint", "--json"])?;
    assert_eq!(lint.status.code(), Some(1), "{lint}");
    let report: Value = serde_json::from_str(&lint.stdout)?;
    let issues = report["issues"].as_array().expect("issues");
    assert_eq!(issues.len(), 1, "{lint}");
    assert_eq!(issues[0]["kind"], "requires_update", "{lint}");
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    let expected = INDEX
        .replace("updated: 2020-01-01T00:00:00Z", &format!("updated: {NOW}"))
        .replace("***", &rows.replace("---", "\\---"));
    assert_eq!(fs::read_to_string(&index)?, expected);

    // A formatter can also damage the delimiter after the row was escaped.
    fs::write(&index, expected.replace("***", "---"))?;
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert_eq!(fs::read_to_string(&index)?, expected);
    let check = sandbox.run(&["update", "--check"])?;
    assert!(check.status.success(), "{check}");
    assert_eq!(check.stdout, "");
    Ok(())
}

/// Checks that the same spaced rule can appear in a description and end the listing.
#[test_case("- - -"; "dashes")]
#[test_case("*\t* **"; "asterisks with tabs and spaces")]
#[test_case("_  _ _"; "underscores")]
fn a_spaced_rule_keeps_the_overview_out_of_the_description(rule: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let index = root.join("_index.md");
    fs::write(
        root.join("a.md"),
        format!("---\nname: a\ndesc: |-\n  First.\n\n  {rule}\n\n  Second.\n---\n\n# a\n"),
    )?;
    let row = format!("[[a|a]]: First.\n\n{rule}\n\nSecond.");
    let original = INDEX.replace("***", &format!("{row}\n\n{rule}\n\nIntroduction.\n\n***"));
    fs::write(&index, original)?;

    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    let expected = INDEX
        .replace("updated: 2020-01-01T00:00:00Z", &format!("updated: {NOW}"))
        .replace(
            "***",
            &format!("[[a|a]]: First.\n\n\\{rule}\n\nSecond.\n\n***\n\nIntroduction.\n\n***"),
        );
    assert_eq!(fs::read_to_string(index)?, expected);
    let check = sandbox.run(&["update", "--check"])?;
    assert!(check.status.success(), "{check}");
    Ok(())
}

/// Checks that an example row below a reformatted delimiter stays in the introduction.
#[test_case("First.", "", "[[a|a]]: First.", "First.", "***\n\n"; "ordinary row")]
#[test_case("First.", "Preface.\n\n", "[[a|a]]: First.", "First.", "***\n\n"; "preface before the rows")]
#[test_case("|-\n  First.\n\n  ---\n\n  Second.", "", "\\[\\[a|a\\]\\]: First.\n\n---\n\nSecond.", "First. --- Second.", "***\n\n"; "escaped row with a break")]
#[test_case("|-\n  First.\n\n  ---\n\n  Second.", "", "[[a|a]]: First.\n\n---\n\nSecond.", "First. --- Second.", ""; "no literal delimiter")]
fn an_example_row_cannot_extend_a_description_past_a_damaged_delimiter(
    desc: &str,
    preface: &str,
    row: &str,
    shown: &str,
    later: &str,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let index = root.join("_index.md");
    let prose = format!("Important.  \n\n[[sample|sample]]: Example.\n\n{later}Overview.");
    fs::write(
        root.join("a.md"),
        format!("---\nname: a\ndesc: {desc}\n---\n\n# a\n"),
    )?;
    fs::write(
        &index,
        INDEX.replace(
            "***\n\nOverview.",
            &format!("{preface}{row}\n\n---\n\n{prose}"),
        ),
    )?;

    let map = sandbox.run(&["map", "--no-words"])?;
    assert!(map.status.success(), "{map}");
    assert_eq!(map.stdout, format!("a: {shown}\n"));
    assert!(map.stderr.contains("missing its *** delimiter"), "{map}");
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    let repaired = row.replace('\\', "").replace("---", "\\---");
    assert_eq!(
        fs::read_to_string(&index)?,
        INDEX
            .replace("updated: 2020-01-01T00:00:00Z", &format!("updated: {NOW}"))
            .replace(
                "***\n\nOverview.",
                &format!("{repaired}\n\n***\n\n{preface}{prose}")
            )
    );
    let check = sandbox.run(&["update", "--check"])?;
    assert!(check.status.success(), "{check}");
    Ok(())
}

/// Checks that a rule before the first child cannot move an asset's description into the prose.
#[test_case("wiki", "", ""; "root")]
#[test_case("notes", "notes/", ""; "subfolder")]
#[test_case("notes", "notes/", "[[_index|..]]\n\n"; "after the parent row")]
fn a_leading_break_keeps_the_original_asset_row(
    name: &str,
    prefix: &str,
    parent: &str,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let folder = root.join(prefix);
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("map.png"), "")?;
    let index = folder.join("_index.md");
    let original = INDEX.replace("wiki", name).replace(
        "***",
        &format!("{parent}---\n\n[[{prefix}map.png|map.png]]: Street map.\n\n***"),
    );
    fs::write(&index, &original)?;

    for _ in 0..2 {
        let write = frozen(&sandbox, &["update"], NOW)?;
        assert!(write.status.success(), "{write}");
        assert_eq!(fs::read_to_string(&index)?, original);
        assert!(
            write
                .stderr
                .contains(&format!("Ambiguous index delimiter in {prefix}_index.md")),
            "{write}"
        );
    }
    Ok(())
}

/// Checks that readers agree on a listed child whose only description may be in the row.
#[test_case("[[café.png|café.png]]"; "composed alias")]
#[test_case("[[notes/_index|notes/]]"; "missing child index")]
fn a_leading_break_warns_before_replacing_a_child_description(row: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::write(root.join("cafe\u{301}.png"), "")?;
    fs::create_dir(root.join("notes"))?;
    let index = root.join("_index.md");
    let original = INDEX.replace("***", &format!("---\n\n{row}:\nKeep this.\n\n***"));
    fs::write(&index, &original)?;

    let map = sandbox.run(&["map", "--no-words"])?;
    assert!(map.status.success(), "{map}");
    let warning = "Ambiguous index delimiter in _index.md. Put *** after the listing. \
        Remove stray rules or escape breaks in descriptions with a backslash";
    assert_eq!(map.stderr, format!("warning: {warning}\n"));
    let lint = sandbox.run(&["lint", "--json"])?;
    assert_eq!(lint.status.code(), Some(1), "{lint}");
    let report: Value = serde_json::from_str(&lint.stdout)?;
    let issue = &report["issues"][0];
    assert_eq!(issue["kind"], "missing_delimiter", "{lint}");
    assert_eq!(issue["path"], "_index.md", "{lint}");
    assert_eq!(issue["text"], warning, "{lint}");
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert_eq!(fs::read_to_string(index)?, original);
    Ok(())
}

/// Checks that a damaged empty listing leaves an example row and a later rule in the prose.
#[test]
fn a_leading_break_keeps_an_example_in_the_prose() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let index = root.join("_index.md");
    let prose = "Intro.\n\n[[map.png|map.png]]: Example.\n\n***\n\nOverview.";
    fs::write(
        &index,
        INDEX.replace("***\n\nOverview.", &format!("---\n\n{prose}")),
    )?;

    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    let expected = INDEX
        .replace("updated: 2020-01-01T00:00:00Z", &format!("updated: {NOW}"))
        .replace("Overview.", prose);
    assert_eq!(fs::read_to_string(index)?, expected);
    Ok(())
}

/// Checks that an example in the prose cannot replace an asset's only description.
#[test_case("\\[\\[map.png|map.png\\]\\]: Example."; "escaped duplicate")]
#[test_case("[[map.png|map.png]]: Example."; "duplicate")]
#[test_case("[[cafe\u{301}|café]]: Key.\n\n[[café|café]]: Key."; "duplicate Unicode spelling")]
#[test_case("\\[\\[legend|legend\\]\\]: Key."; "escaped example of a listed page")]
#[test_case("[[legend|legend]]: Example."; "listed page with a different description")]
#[test_case("[[legend|legend]]: Key.\n\nImportant."; "example with further prose")]
fn an_example_cannot_confirm_the_end_of_an_asset_description(example: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let index = root.join("_index.md");
    fs::write(root.join("map.png"), "")?;
    fs::write(
        root.join("café.md"),
        "---\nname: café\ndesc: Key.\n---\n\n# café\n",
    )?;
    fs::write(
        root.join("legend.md"),
        "---\nname: legend\ndesc: Key.\n---\n\n# legend\n",
    )?;
    let original = INDEX.replace(
        "***",
        &format!("[[map.png|map.png]]: Keep.\n\n---\n\nImportant.\n\n{example}\n\n***"),
    );
    fs::write(&index, &original)?;
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert_eq!(fs::read_to_string(index)?, original);
    assert!(
        write.stderr.contains("Ambiguous index delimiter"),
        "{write}"
    );
    Ok(())
}

/// Checks that removing the last row cannot move a retained description into the prose.
#[test_case("a.png", "a.png"; "asset")]
#[test_case("a.md", "a"; "bare page")]
fn a_retained_description_stays_together_when_the_following_row_goes(
    file: &str,
    target: &str,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let index = root.join("_index.md");
    let row = format!("[[{target}|{target}]]: First.\n\n---\n\nSecond.");
    fs::write(root.join(file), "An attachment.")?;
    fs::write(root.join("b.md"), "---\nname: b\ndesc: B.\n---\n\n# b\n")?;
    fs::write(
        &index,
        INDEX.replace("***", &format!("{row}\n\n[[b|b]]: B.\n\n***")),
    )?;
    let map = sandbox.run(&["map", "--no-words"])?;
    assert!(map.status.success(), "{map}");
    assert_eq!(map.stderr, "");
    assert_eq!(map.stdout, format!("{target}: First. --- Second.\nb: B.\n"));
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    fs::remove_file(root.join("b.md"))?;
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    let check = sandbox.run(&["update", "--check"])?;
    assert!(check.status.success(), "{check}");
    assert_eq!(
        fs::read_to_string(&index)?,
        INDEX
            .replace("updated: 2020-01-01T00:00:00Z", &format!("updated: {NOW}"))
            .replace(
                "***",
                &format!("[[{target}|{target}]]: First.\n\n\\---\n\nSecond.\n\n***")
            )
    );
    Ok(())
}

/// Checks that update leaves an ambiguous index alone when no page confirms either reading.
#[test_case("[[a|a]]: First.\n\n---\n\nSecond.\n\n***"; "literal delimiter")]
#[test_case("Preface.\n\n[[a|a]]: First.\n\n---\n\nSecond.\n\n***"; "preface before the rows")]
#[test_case("[[a|a]]: First.\n\n\\---\n\nSecond.\n\n---"; "escaped description without a literal delimiter")]
fn an_ambiguous_delimiter_keeps_the_original_index(rows: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let index = root.join("_index.md");
    fs::write(root.join("a.md"), "---\nname: a\ndesc: ...\n---\n\n# a\n")?;
    let original = INDEX.replace("***", rows).replace('\n', "\r\n");
    fs::write(&index, &original)?;
    let lint = sandbox.run(&["lint", "--json"])?;
    assert_eq!(lint.status.code(), Some(1), "{lint}");
    let report: Value = serde_json::from_str(&lint.stdout)?;
    assert_eq!(report["issues"][0]["kind"], "missing_delimiter", "{lint}");
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert!(
        write.stderr.contains("Ambiguous index delimiter"),
        "{write}"
    );
    assert_eq!(fs::read_to_string(index)?, original);
    Ok(())
}

/// Checks that a tracked hand edit becomes pending at sixty seconds and never blocks lint.
#[test]
fn only_an_edit_past_the_grace_with_its_committed_stamp_is_restamped() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let initial = "2026-01-01T00:00:00Z";
    let epoch = 1_767_225_600;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    for name in ["early", "late", "stamped"] {
        fs::write(root.join(format!("{name}.md")), "Draft.\n")?;
    }
    let setup = frozen(&sandbox, &["update"], initial)?;
    assert!(setup.status.success(), "{setup}");
    sandbox.git(&sandbox.work(), &["add", "wiki"])?;
    sandbox.git(&sandbox.work(), &["commit", "-qm", "Drafts"])?;
    for (name, seconds, stamp) in [
        ("early", 59, initial),
        ("late", 60, initial),
        ("stamped", 120, "2026-01-01T00:00:01Z"),
    ] {
        let path = root.join(format!("{name}.md"));
        let text = fs::read_to_string(&path)?
            .replace("Draft.", "Published.")
            .replace(&format!("updated: {initial}"), &format!("updated: {stamp}"));
        fs::write(&path, text)?;
        fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(UNIX_EPOCH + Duration::from_secs(epoch + seconds))?;
    }
    sandbox.git(&sandbox.work(), &["add", "wiki/late.md"])?;
    let lint = sandbox.run(&["lint", "--json"])?;
    assert!(lint.status.success(), "{lint}");
    let report: Value = serde_json::from_str(&lint.stdout)?;
    assert_eq!(report["issues"], json!([]));
    let check = frozen(&sandbox, &["update", "--check", "--full"], NOW)?;
    assert_eq!(check.status.code(), Some(1), "{check}");
    assert_eq!(check.stdout, "Would update: late.md\n");
    assert!(
        check
            .stderr
            .contains("Would restamp late.md: edited since its updated: stamp\n"),
        "{check}"
    );
    let write = frozen(&sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert!(
        write
            .stderr
            .ends_with("Restamped 1 file edited since its stamp\nUpdated 1 file.\n"),
        "{write}"
    );
    for (name, stamp) in [
        ("early", initial),
        ("late", NOW),
        ("stamped", "2026-01-01T00:00:01Z"),
    ] {
        assert_eq!(
            fs::read_to_string(root.join(format!("{name}.md")))?,
            format!(
                "---\nname: {name}\ndesc: ...\ntags: []\nsources: []\ncreated: {initial}\nupdated: {stamp}\n\
                ---\n\n# {name}\n\nPublished.\n"
            )
        );
    }
    let after = frozen(&sandbox, &["update", "--check"], "2027-01-01T00:00:00Z")?;
    assert!(after.status.success(), "{after}");
    assert_eq!(after.stdout, "");
    Ok(())
}

/// Checks that a broken policy stops a sweep before scope resolution but leaves pages readable.
#[test]
fn update_validates_unused_settings_before_resolving_the_folder() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"map":{"indent":false}}"#,
    )?;
    fs::write(root.join("draft.md"), "Draft.\n")?;
    let before = tree(&root)?;
    for args in [&["update", "--check", "absent"][..], &["update"]] {
        let run = sandbox.run(args)?;
        assert_eq!(run.status.code(), Some(2), "{run}");
        assert_eq!(run.stdout, "");
        assert!(
            run.stderr.starts_with("error: map.indent must be a string"),
            "{run}"
        );
    }
    let read = sandbox.run(&["read", "draft"])?;
    assert!(read.status.success(), "{read}");
    assert_eq!(read.stdout, "Draft.\n");
    assert_eq!(tree(&root)?, before);
    Ok(())
}

/// Checks that a bad scope never falls back to a root sweep.
#[test_case("draft", " (a scope is a folder and this is a page in the wiki root)" ; "a page as a scope")]
#[test_case("absent/..", "" ; "missing parent")]
#[test_case("alias", "" ; "unreachable link")]
fn an_unreachable_scope_leaves_pending_work_alone(scope: &str, hint: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::write(root.join("draft.md"), "Draft.\n")?;
    symlink("absent/..", root.join("alias"))?;
    let before = tree(&sandbox.work())?;
    let run = sandbox.run(&["update", scope])?;
    assert_eq!(run.status.code(), Some(2), "{run}");
    assert_eq!(run.stdout, "");
    assert_eq!(
        run.stderr,
        format!("error: Wiki folder not found: '{scope}'{hint}\n")
    );
    assert_eq!(tree(&sandbox.work())?, before);
    if scope != "draft" {
        fs::create_dir(root.join("absent"))?;
        let retry = sandbox.run(&["update", scope])?;
        assert!(retry.status.success(), "{retry}");
        assert!(fs::read_to_string(root.join("draft.md"))?.starts_with("---\nname: draft\n"));
    }
    Ok(())
}

/// Checks that a refusal after reading a good page suppresses all planned changes.
#[test_case("z.md", b"\xff", "z.md: not valid UTF-8 at byte 0" ; "invalid bytes")]
#[test_case("z/.wiki/settings.json", b"{}", "Path encloses the wiki at: [ROOT]/work/wiki/z" ; "nested root")]
#[test_case("_config/settings.json", b"{}", "Legacy wiki layout" ; "legacy settings")]
#[test_case("z.md", b"<<<<<<< HEAD\n", "Merge conflict markers in: y.md, z.md" ; "conflicts")]
fn refused_sweeps_report_earlier_warnings_and_write_nothing(
    name: &str,
    bytes: &[u8],
    reason: &str,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::write(root.join(".wiki/settings.json"), r#"{"typo":1}"#)?;
    fs::write(root.join("draft.md"), "Draft.\n")?;
    let path = root.join(name);
    fs::create_dir_all(path.parent().expect("under root"))?;
    fs::write(path, bytes)?;
    if bytes.starts_with(b"<<<<<<<") {
        fs::write(root.join("y.md"), ">>>>>>> topic\n")?;
    }
    let before = tree(&root)?;
    for args in [&["update", "--check"][..], &["update"]] {
        let run = sandbox.run(args)?;
        assert_eq!(run.status.code(), Some(2), "{run}");
        assert_eq!(run.stdout, "");
        assert!(
            run.stderr.starts_with(&format!(
                "warning: .wiki/settings.json: unknown key 'typo' (ignored)\nerror: {reason}"
            )),
            "{run}"
        );
        assert_eq!(tree(&root)?, before);
    }
    Ok(())
}

/// Checks that malformed files keep their bytes while the same sweep repairs a neighbor.
#[test]
fn a_skip_does_not_cancel_adoption() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::create_dir(root.join("torn"))?;
    let skipped = [
        (
            "open.md",
            "---\ndesc: unfinished\n",
            "Malformed frontmatter (no closing ---)",
        ),
        (
            "flow.md",
            "---\n{name: old}\n---\n",
            "keys are not column-0 key: value lines",
        ),
        (
            "torn/_index.md",
            "Prose survives.\n",
            "Empty or truncated index",
        ),
    ];
    for (name, bytes, _) in skipped {
        fs::write(root.join(name), bytes)?;
    }
    fs::write(root.join("draft.md"), "Draft.\n")?;
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"naming":{"validate":["identifier"]}}"#,
    )?;
    fs::write(root.join("bad name.md"), "Unlisted.\n")?;
    let check = sandbox.run(&["update", "--check"])?;
    assert_eq!(check.status.code(), Some(1), "{check}");
    assert!(
        check
            .stderr
            .contains("warning: Skipping bad name.md: invalid name"),
        "{check}"
    );
    assert!(
        check
            .stderr
            .contains("warning: 2 files with malformed frontmatter\n"),
        "{check}"
    );
    assert!(
        check
            .stderr
            .contains("hint: Run with --full to list each line.\n"),
        "{check}"
    );

    let write = sandbox.run(&["update", "--full"])?;
    assert!(write.status.success(), "{write}");
    assert_eq!(write.stdout, "");
    for (name, bytes, why) in skipped {
        assert!(
            write
                .stderr
                .lines()
                .any(|line| line.contains(name) && line.contains(why)),
            "{write}"
        );
        assert_eq!(fs::read_to_string(root.join(name))?, bytes);
    }
    for name in ["draft", "bad name"] {
        assert!(
            fs::read_to_string(root.join(format!("{name}.md")))?
                .starts_with(&format!("---\nname: {name}\n"))
        );
    }
    let index = fs::read_to_string(root.join("_index.md"))?;
    assert!(index.contains("[[draft|draft]]: ...\n"), "{index}");
    assert!(!index.contains("bad name"), "{index}");
    let quiet = sandbox.run(&["--quiet", "update", "--check"])?;
    assert!(quiet.status.success(), "{quiet}");
    assert!(
        quiet
            .stderr
            .contains("warning: 2 files with malformed frontmatter\n"),
        "{quiet}"
    );
    assert!(
        !quiet.stderr.contains("hint:") && !quiet.stderr.contains("Nothing to update."),
        "{quiet}"
    );
    Ok(())
}

/// Checks that a scoped preview avoids sibling indexes but a write preflights them for counts.
#[cfg_attr(target_os = "linux", test_case("bytes", r"other/\udcff.md': name is not valid UTF-8 at byte 6" ; "bad name"))]
#[test_case("fifo", "not a regular file" ; "pipe")]
#[test_case("outside", "a symlink" ; "private target")]
#[test_case("dangling", "a broken link" ; "dangling link")]
fn a_bad_sibling_stops_a_scoped_write_before_adoption(kind: &str, reason: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::create_dir(root.join("notes"))?;
    fs::write(root.join("notes/draft.md"), "Draft.\n")?;
    fs::create_dir(root.join("other"))?;
    fs::write(sandbox.work().join("private.md"), "Secret.\n")?;
    let index = root.join("other/_index.md");
    match kind {
        "fifo" => {
            let status = Command::new("mkfifo").arg(index).status()?;
            anyhow::ensure!(status.success(), "mkfifo failed");
        }
        "outside" => symlink("../../private.md", index)?,
        "dangling" => symlink("gone.md", index)?,
        #[cfg(target_os = "linux")]
        "bytes" => {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt as _;

            fs::write(root.join(OsStr::from_bytes(b"other/\xff.md")), "Private.\n")?;
        }
        _ => anyhow::bail!("unknown fixture {kind}"),
    }
    let before = tree(&sandbox.work())?;
    let run = |args: &[&str]| {
        let mut command = sandbox.command(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        Spawned::new(command)?.finish()
    };
    let check = run(&["update", "notes", "--check"])?;
    assert_eq!(check.status.code(), Some(1), "{check:?}");
    assert_eq!(
        check.stdout,
        b"Would update: notes/draft.md\nWould update: notes/_index.md\n"
    );
    let write = run(&["update", "notes"])?;
    assert_eq!(write.status.code(), Some(2), "{write:?}");
    assert!(write.stdout.is_empty());
    let error = String::from_utf8(write.stderr)?;
    assert!(
        error.contains("other/") && error.contains(reason),
        "{error}"
    );
    assert_eq!(tree(&sandbox.work())?, before);
    Ok(())
}

/// Checks that filenames and rows use UTF-8 even under a different locale.
#[test]
fn a_non_utf8_locale_keeps_unicode_names() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let page = root.join("café.md");
    fs::write(&page, "Text.\n")?;
    let mut command = sandbox.command(&["update", "--full"]);
    command
        .env("LC_ALL", "en_US.ISO8859-1")
        .env("PYTHONIOENCODING", "latin-1");
    let run = sandbox.observe(command)?;
    assert!(run.status.success(), "{run}");
    assert!(
        run.stderr
            .contains("Adopted bare page: café.md (frontmatter added)\n"),
        "{run}"
    );
    assert!(fs::read_to_string(page)?.contains("\nname: café\n"));
    assert!(fs::read_to_string(root.join("_index.md"))?.contains("[[café|café]]: ...\n"));
    Ok(())
}

/// Checks that a named zone comes from TZDIR and its offset reaches both timestamps.
#[test]
fn a_named_zone_uses_tzdir() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"timestamp":{"timezone":"Test/Zone"}}"#,
    )?;
    fs::write(root.join("page.md"), "Text.\n")?;
    let zones = sandbox.work().join("zones");
    fs::create_dir_all(zones.join("Test"))?;
    fs::write(zones.join("Test/Zone"), crate::support::east_zone())?;

    let before = tree(&root)?;
    let mut command = sandbox.command(&["update"]);
    command.env("PYTHONTZPATH", &zones);
    let refused = sandbox.observe(command)?;
    assert_eq!(refused.status.code(), Some(2), "{refused}");
    assert!(
        refused
            .stderr
            .contains("Unknown timestamp.timezone 'Test/Zone'"),
        "{refused}"
    );
    assert_eq!(tree(&root)?, before);

    let mut command = sandbox.command(&["update"]);
    command.env("TZDIR", zones).env("WIKI_FREEZE_TIME", NOW);
    let written = sandbox.observe(command)?;
    assert!(written.status.success(), "{written}");
    assert!(
        fs::read_to_string(root.join("page.md"))?
            .contains("\ncreated: 2026-03-04T10:51:07+05:45\nupdated: 2026-03-04T10:51:07+05:45\n")
    );
    Ok(())
}

/// Checks that a short write leaves whole files and a retry completes the pending work.
#[test]
fn a_file_size_limit_keeps_earlier_writes_and_removes_the_temporary_file() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let big = format!("# Big\n\n{}\n", "w".repeat(200 * 1_024));
    fs::write(root.join("a.md"), "First.\n")?;
    fs::write(root.join("big.md"), &big)?;
    fs::write(root.join("z.md"), "Last.\n")?;
    // The same limit would truncate the coverage profile. Keep it out of the report.
    let output = sandbox
        .shell("ulimit -f 64 && exec \"$0\" update")
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .env("WIKI_FREEZE_TIME", NOW)
        .output()?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr)?;
    assert_eq!(
        error,
        format!(
            "{PINNED}Adopted 1 bare page (frontmatter added)\nerror: [Errno 27] File too large\n"
        )
    );
    assert_eq!(
        fs::read_to_string(root.join("a.md"))?,
        format!(
            "---\nname: a\ndesc: ...\ntags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n\
            ---\n\n# a\n\nFirst.\n"
        )
    );
    assert_eq!(fs::read_to_string(root.join("big.md"))?, big);
    assert_eq!(fs::read(root.join("z.md"))?, b"Last.\n");
    assert_eq!(fs::read_to_string(root.join("_index.md"))?, INDEX);
    assert!(!root.join(".wiki/cache").exists());
    assert_eq!(fs::read_dir(&root)?.count(), 5);
    let retry = sandbox.run(&["update"])?;
    assert!(retry.status.success(), "{retry}");
    assert!(retry.stderr.ends_with("Updated 3 files.\n"), "{retry}");
    assert!(fs::read_to_string(root.join("big.md"))?.ends_with(&big));
    assert!(sandbox.run(&["update", "--check"])?.status.success());
    Ok(())
}

/// Checks that a write succeeds even if the reader of a pipe has already left.
#[test_case(true, &["update"] ; "stdout")]
#[test_case(false, &["update", "--full"] ; "stderr")]
fn a_closed_stream_does_not_cancel_the_write(stdout: bool, args: &[&str]) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::write(root.join("draft.md"), "Draft.\n")?;
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let mut command = sandbox.command(args);
    if stdout {
        command.stdout(writer);
    } else {
        command.stderr(writer);
    }
    let run = sandbox.observe(command)?;
    assert!(run.status.success(), "{run}");
    assert_eq!(run.stdout, "");
    if stdout {
        assert!(run.stderr.ends_with("Updated 2 files.\n"), "{run}");
    } else {
        assert_eq!(run.stderr, "");
    }
    assert!(fs::read_to_string(root.join("draft.md"))?.starts_with("---\nname: draft\n"));
    Ok(())
}

/// Checks that stopping an update leaves no live Git child and reports no pending changes.
#[test_case("INT", signal::SIGINT, false ; "interrupt")]
#[test_case("TERM", signal::SIGTERM, false ; "terminate")]
#[test_case("INT", signal::SIGINT, true ; "interrupt twice")]
fn a_signal_stops_git_status(name: &str, killed: i32, again: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::write(root.join(".wiki/settings.json"), r#"{"typo":1}"#)?;
    fs::write(root.join("draft.md"), "Draft.\n")?;
    sandbox.git(&root, &["init", "-q"])?;
    let bin = sandbox.work().join("bin");
    let started = sandbox.work().join("started");
    git::stand_in(&bin, &git::real_git()?, &started, "status")?;
    let mut command = sandbox.command(&["update", "--check"]);
    command
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut run = Spawned::new(command)?;
    let start = Instant::now();
    while !started.exists() {
        anyhow::ensure!(
            start.elapsed() < signal::DEADLINE,
            "git status did not start"
        );
        thread::sleep(signal::POLL);
    }
    signal::send(run.child(), name)?;
    if again {
        // Send a separate interrupt while Git still has time to exit on its own.
        thread::sleep(signal::POLL);
        signal::send(run.child(), name)?;
    }
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(killed));
    assert!(output.stdout.is_empty());
    if !again {
        assert_eq!(
            String::from_utf8(output.stderr)?,
            "warning: .wiki/settings.json: unknown key 'typo' (ignored)\n"
        );
    }
    let pid = fs::read_to_string(started)?;
    while signal::alive(pid.trim_end())? {
        anyhow::ensure!(
            start.elapsed() < signal::DEADLINE,
            "git {} is still running",
            pid.trim_end()
        );
        thread::sleep(signal::POLL);
    }
    Ok(())
}

/// Checks that a signal during publication leaves each page wholly old or wholly new.
#[test_case("INT", signal::SIGINT ; "interrupt")]
#[test_case("TERM", signal::SIGTERM ; "terminate")]
#[test_case("HUP", signal::SIGHUP ; "hangup")]
#[test_case("QUIT", signal::SIGQUIT ; "quit")]
fn a_stopped_publication_leaves_whole_pages(name: &str, killed: i32) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = many_pages(&sandbox)?;
    let mut command = sandbox.command(&["update"]);
    command
        .env("WIKI_FREEZE_TIME", NOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut run = Spawned::new(command)?;
    let start = Instant::now();
    while fs::read(root.join("p0000.md"))? == b"Draft.\n" {
        anyhow::ensure!(
            start.elapsed() < signal::DEADLINE,
            "the first page was never published"
        );
        thread::sleep(Duration::from_millis(1));
    }
    signal::send(run.child(), name)?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(killed));
    assert!(output.stdout.is_empty());
    assert_eq!(String::from_utf8(output.stderr)?, PINNED);
    let mut written = 0;
    for index in 0..PAGES {
        let page = format!("p{index:04}");
        let text = fs::read_to_string(root.join(format!("{page}.md")))?;
        if text != "Draft.\n" {
            assert_eq!(
                text,
                format!(
                    "---\nname: {page}\ndesc: ...\ntags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n\
                    ---\n\n# {page}\n\nDraft.\n"
                )
            );
            written += 1;
        }
    }
    assert!((1..PAGES).contains(&written), "{written} published");
    assert_eq!(fs::read_to_string(root.join("_index.md"))?, INDEX);
    assert_eq!(fs::read_dir(root)?.count(), PAGES + 2);
    Ok(())
}

/// Checks that a signal partway through full narration suppresses the closing summary.
#[test]
fn an_interrupt_during_notices_omits_the_total() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = many_pages(&sandbox)?;
    let mut command = sandbox.command(&["update", "--full"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut run = Spawned::new(command)?;
    let mut stderr = run.child().stderr.take().expect("piped stderr");
    // Stop draining as soon as narration begins so the pipe holds up the rest.
    let started = Instant::now();
    let first = thread::spawn(move || -> io::Result<_> {
        let mut byte = [0];
        stderr.read_exact(&mut byte)?;
        Ok((byte, stderr))
    });
    while !first.is_finished() {
        anyhow::ensure!(started.elapsed() < signal::DEADLINE, "no notices on stderr");
        thread::sleep(signal::POLL);
    }
    let (byte, stderr) = first.join().expect("reader thread")?;
    run.child().stderr = Some(stderr);
    signal::send(run.child(), "INT")?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(signal::SIGINT));
    assert!(output.stdout.is_empty());
    let notices = String::from_utf8([&byte[..], &output.stderr].concat())?;
    assert!(notices.starts_with("Adopted bare page:"));
    assert!(!notices.contains("\nUpdated "));
    assert!(fs::read_to_string(root.join("_index.md"))?.contains("[[p0000|p0000]]"));
    Ok(())
}

/// Makes the project's wiki without editor or Git integration.
fn wiki(sandbox: &Sandbox) -> TestResult<PathBuf> {
    let root = sandbox.work().join("wiki");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(root.join("_index.md"), INDEX)?;
    Ok(root)
}

/// Makes a wiki whose pages are all pending adoption.
fn many_pages(sandbox: &Sandbox) -> TestResult<PathBuf> {
    let root = wiki(sandbox)?;
    for index in 0..PAGES {
        fs::write(root.join(format!("p{index:04}.md")), "Draft.\n")?;
    }
    Ok(root)
}

/// Runs a command offline at an explicit instant.
fn frozen(sandbox: &Sandbox, args: &[&str], instant: &str) -> TestResult<RunOutput> {
    let mut command = sandbox.command(args);
    command.env("WIKI_FREEZE_TIME", instant);
    sandbox.observe(command)
}
