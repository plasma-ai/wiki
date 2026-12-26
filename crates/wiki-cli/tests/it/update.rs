//! Publishing a tree, previewing repairs and recovering from a stopped update.

use std::fs;
use std::io;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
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

use crate::support::CLOCK_WARNING;
use crate::support::NOW;
use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;
use crate::support::spawned::Spawned;
use crate::support::tree::tree;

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
                "{CLOCK_WARNING}\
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

    assert_eq!(
        publish(&sandbox)?,
        format!(
            "{CLOCK_WARNING}Adopted 1 bare page (frontmatter added)\n\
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
        assert_eq!(run.stderr, format!("{CLOCK_WARNING}Nothing to update.\n"));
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
    let (sandbox, root) = wiki()?;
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

    let count = "Would prune 1 broken link\n\
        warning: Would overwrite 1 link desc (page frontmatter descs win)\n";
    let full = "Would prune link: [[notes/gone|gone]] from notes/_index.md\n\
        warning: Would overwrite desc: [[notes/zinc|[element] zinc]] in notes/_index.md \
        (the page frontmatter desc wins; edit it in notes/zinc.md)\n";
    for (options, notices) in [(&[][..], count), (&["--count"], count), (&["--full"], full)] {
        let mut command = sandbox.command(&["update", "notes", "--check"]);
        command.args(options);
        let check = sandbox.observe(command)?;
        assert_eq!(check.status.code(), Some(1), "{check}");
        assert_eq!(
            check.stdout,
            "Would update: notes/air.md\nWould update: notes/zinc.md\nWould update: notes/_index.md\n"
        );
        assert_eq!(
            check.stderr,
            format!("{notices}\n3 files would change (run without --check to apply).\n")
        );
        assert_eq!(tree(&root)?, before);
    }

    let write = frozen(&sandbox, &["update", "notes", "--full"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert_eq!(write.stdout, "");
    assert_eq!(
        write.stderr,
        format!(
            "{CLOCK_WARNING}Pruned link: [[notes/gone|gone]] from notes/_index.md\n\
             warning: Overwrote desc: [[notes/zinc|[element] zinc]] in notes/_index.md \
             (the page frontmatter desc wins; edit it in notes/zinc.md)\n\
             Recreated .wiki/cache/\nUpdated 3 files.\n"
        )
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
    let (sandbox, root) = wiki()?;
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

/// Checks that copying descriptions cannot create conflict markers or lint directives.
#[test]
fn descriptions_stay_literal_across_rows_and_prose() -> TestResult {
    let (sandbox, root) = wiki()?;
    let index = root.join("_index.md");
    for (name, desc) in [
        ("a", "Latency.\n  < 20 ms."),
        ("b", "Details.\n  =\n  > See guide."),
        ("c", "Examples.\n  <<< input."),
        ("d", "<< Inline.\n  ==\n  >> Quotation."),
        (
            "example",
            "Example.\n  <<<<<<< HEAD\n  <!-- start: no-lint -->\n  >>>>>>> topic\n  <!-- end: no-lint -->\n  Done.",
        ),
    ] {
        page(&root, name, &format!("|-\n  {desc}"))?;
    }
    let source = fs::read(root.join("example.md"))?;
    let prose =
        "Overview.  \n\n[[example|Read the example]]\n\n***\n\nHeading\n===\n\n>>> example()";
    fs::write(
        &index,
        INDEX.replace(
            "***\n\nOverview.",
            &format!("[[example|example]]: ...\n\n---\n\n{prose}"),
        ),
    )?;

    publish(&sandbox)?;
    let rows = "[[a|a]]: Latency.\n< 20 ms.\n\n[[b|b]]: Details.\n\\=\n> See guide.\n\n\
        [[c|c]]: Examples.\n\\<<< input.\n\n[[d|d]]: << Inline.\n==\n>> Quotation.\n\n\
        [[example|example]]: Example.\n\\<<<<<<< HEAD\n\\<!-- start: no-lint -->\n\
        \\>>>>>>> topic\n\\<!-- end: no-lint -->\nDone.";
    assert_eq!(fs::read(root.join("example.md"))?, source);
    assert_eq!(
        fs::read_to_string(index)?,
        updated_index(&format!("{rows}\n\n***\n\n{prose}"))
    );
    assert_clean(&sandbox)
}

/// Checks that the same rule can appear in a description and end the listing.
#[test_case("---"; "dashes")]
#[test_case("- - -"; "spaced dashes")]
#[test_case("*\t* **"; "asterisks with tabs and spaces")]
#[test_case("_  _ _"; "underscores")]
fn a_child_description_distinguishes_a_break_from_the_delimiter(rule: &str) -> TestResult {
    let (sandbox, root) = wiki()?;
    let index = root.join("_index.md");
    page(
        &root,
        "a",
        &format!("|-\n  First.\n\n  {rule}\n\n  Second."),
    )?;
    let row = format!("[[a|a]]: First.\n\n{rule}\n\nSecond.");
    let prose = "Introduction.\n\n***\n\nOverview.";
    let original = INDEX.replace("***", &format!("{row}\n\n{rule}\n\nIntroduction.\n\n***"));
    fs::write(&index, original)?;
    let expected = updated_index(&format!(
        "[[a|a]]: First.\n\n\\{rule}\n\nSecond.\n\n***\n\n{prose}"
    ));

    publish(&sandbox)?;
    assert_eq!(fs::read_to_string(&index)?, expected);
    // A formatter can damage the delimiter again after the row was escaped.
    fs::write(&index, expected.replacen("***", rule, 1))?;
    publish(&sandbox)?;
    assert_eq!(fs::read_to_string(&index)?, expected);
    assert_clean(&sandbox)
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
    let (sandbox, root) = wiki()?;
    let index = root.join("_index.md");
    let prose = format!("Important.  \n\n[[sample|sample]]: Example.\n\n{later}Overview.");
    page(&root, "a", desc)?;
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
    assert_eq!(
        map.stderr,
        "warning: _index.md is missing its *** delimiter; run `wiki update`\n"
    );
    publish(&sandbox)?;
    let repaired = row.replace('\\', "").replace("---", "\\---");
    assert_eq!(
        fs::read_to_string(&index)?,
        updated_index(&format!("{repaired}\n\n***\n\n{preface}{prose}"))
    );
    assert_clean(&sandbox)
}

/// Checks that a rule before the first child cannot separate an asset from its description.
#[test_case(""; "after the heading")]
#[test_case("[[_index|..]]\n\n"; "after the parent row")]
fn a_leading_break_keeps_the_original_asset_row(parent: &str) -> TestResult {
    let (sandbox, root) = wiki()?;
    fs::create_dir(root.join("notes"))?;
    fs::write(root.join("notes/map.png"), "")?;
    let index = root.join("notes/_index.md");
    let original = INDEX.replace("wiki", "notes").replace(
        "***",
        &format!("{parent}---\n\n[[notes/map.png|map.png]]: Street map.\n\n***"),
    );
    fs::write(&index, &original)?;

    let notices = publish(&sandbox)?;
    assert!(
        notices.contains("Ambiguous index delimiter in notes/_index.md"),
        "{notices}"
    );
    assert_eq!(fs::read_to_string(index)?, original);
    Ok(())
}

/// Checks that readers agree on a listed child whose only description may be in the row.
#[test_case("[[café.png|café.png]]"; "composed alias")]
#[test_case("[[notes/_index|notes/]]"; "missing child index")]
fn a_leading_break_warns_before_replacing_a_child_description(row: &str) -> TestResult {
    let (sandbox, root) = wiki()?;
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
    let notices = publish(&sandbox)?;
    assert!(notices.contains(&map.stderr), "{notices}");
    assert_eq!(fs::read_to_string(index)?, original);
    Ok(())
}

/// Checks that a damaged empty listing leaves an example row and a later rule in the prose.
#[test]
fn a_leading_break_keeps_an_example_in_the_prose() -> TestResult {
    let (sandbox, root) = wiki()?;
    let index = root.join("_index.md");
    let prose = "Intro.\n\n[[map.png|map.png]]: Example.\n\n***\n\nOverview.";
    fs::write(
        &index,
        INDEX.replace("***\n\nOverview.", &format!("---\n\n{prose}")),
    )?;
    publish(&sandbox)?;
    assert_eq!(
        fs::read_to_string(index)?,
        updated_index(&format!("***\n\n{prose}"))
    );
    Ok(())
}

/// An asset has no frontmatter of its own to settle where its description ends.
const ASSET_ROW: &str = "[[map.png|map.png]]: Keep.\n\n---\n\nImportant.\n\n";

/// Checks that a disputed row keeps its bytes unless a child confirms the delimiter.
#[test_case("", "[[a|a]]: First.\n\n---\n\nSecond.\n\n***"; "placeholder description")]
#[test_case("Preface.\n\n", "[[a|a]]: First.\n\n---\n\nSecond.\n\n***"; "preface before the rows")]
#[test_case("", "[[a|a]]: First.\n\n\\---\n\nSecond.\n\n---"; "escaped break without a literal delimiter")]
#[test_case("---\n\n", "[[map.png|map.png]]: Street map.\n\n***"; "leading break")]
#[test_case(ASSET_ROW, "\\[\\[map.png|map.png\\]\\]: Example.\n\n***"; "escaped duplicate")]
#[test_case(ASSET_ROW, "[[map.png|map.png]]: Example.\n\n***"; "duplicate")]
#[test_case(ASSET_ROW, "[[cafe\u{301}|café]]: Key.\n\n[[café|café]]: Key.\n\n***"; "duplicate Unicode spelling")]
#[test_case(ASSET_ROW, "\\[\\[legend|legend\\]\\]: Key.\n\n***"; "escaped example of a listed page")]
#[test_case(ASSET_ROW, "[[legend|legend]]: Example.\n\n***"; "listed page with a different description")]
#[test_case(ASSET_ROW, "[[legend|legend]]: Key.\n\nImportant.\n\n***"; "example with further prose")]
fn an_ambiguous_delimiter_keeps_the_original_index(prefix: &str, rows: &str) -> TestResult {
    let (sandbox, root) = wiki()?;
    let index = root.join("_index.md");
    fs::write(root.join("map.png"), "")?;
    page(&root, "a", "...")?;
    page(&root, "café", "Key.")?;
    page(&root, "legend", "Key.")?;
    let original = INDEX
        .replace("***", &format!("{prefix}{rows}"))
        .replace('\n', "\r\n");
    fs::write(&index, &original)?;

    let notices = publish(&sandbox)?;
    assert!(
        notices.contains("Ambiguous index delimiter in _index.md"),
        "{notices}"
    );
    assert_eq!(fs::read_to_string(index)?, original);
    Ok(())
}

/// Checks that removing the last row cannot move a retained description into the prose.
#[test_case("a.png", "a.png", "An attachment."; "asset")]
#[test_case("a.md", "a", "A draft."; "bare page")]
#[test_case("a.md", "a", "---\nname: a\ndesc: |-\n  First.\n\n  ---\n\n  Second.\n---\n\n# a\n"; "authored page")]
fn a_retained_description_stays_together_when_the_following_row_goes(
    file: &str,
    target: &str,
    text: &str,
) -> TestResult {
    let (sandbox, root) = wiki()?;
    let index = root.join("_index.md");
    let row = format!("[[{target}|{target}]]: First.\n\n---\n\nSecond.");
    fs::write(root.join(file), text)?;
    page(&root, "b", "B.")?;
    fs::write(
        &index,
        INDEX.replace("***", &format!("{row}\n\n[[b|b]]: B.\n\n***")),
    )?;
    let map = sandbox.run(&["map", "--no-words"])?;
    assert!(map.status.success(), "{map}");
    assert_eq!(map.stderr, "");
    assert_eq!(map.stdout, format!("{target}: First. --- Second.\nb: B.\n"));
    let escaped = format!("[[{target}|{target}]]: First.\n\n\\---\n\nSecond.");
    publish(&sandbox)?;
    assert_eq!(
        fs::read_to_string(&index)?,
        updated_index(&format!("{escaped}\n\n[[b|b]]: B.\n\n***\n\nOverview."))
    );
    fs::remove_file(root.join("b.md"))?;
    publish(&sandbox)?;
    assert_eq!(
        fs::read_to_string(index)?,
        updated_index(&format!("{escaped}\n\n***\n\nOverview."))
    );
    assert_clean(&sandbox)
}

/// Checks that a tracked hand edit becomes pending at sixty seconds and never blocks lint.
#[test]
fn only_an_edit_past_the_grace_with_its_committed_stamp_is_restamped() -> TestResult {
    let (sandbox, root) = wiki()?;
    let initial = "2026-01-01T00:00:00Z";
    let epoch = UNIX_EPOCH + Duration::from_secs(1_767_225_600);
    let edited = "2026-01-01T00:00:01Z";
    let cases = [
        ("early", 59, initial, initial),
        ("late", 60, initial, NOW),
        ("stamped", 120, edited, edited),
    ];
    let project = sandbox.work();
    sandbox.git(&project, &["init", "-q"])?;
    for (name, ..) in cases {
        fs::write(root.join(format!("{name}.md")), "Draft.\n")?;
    }
    let setup = frozen(&sandbox, &["update"], initial)?;
    assert!(setup.status.success(), "{setup}");
    sandbox.git(&project, &["add", "wiki"])?;
    sandbox.git(&project, &["commit", "-qm", "Drafts"])?;

    let page = |name: &str, stamp: &str| {
        format!(
            "---\nname: {name}\ndesc: ...\ntags: []\nsources: []\ncreated: {initial}\nupdated: {stamp}\n\
             ---\n\n# {name}\n\nPublished.\n"
        )
    };
    for (name, seconds, stamp, _) in cases {
        let path = root.join(format!("{name}.md"));
        fs::write(&path, page(name, stamp))?;
        fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(epoch + Duration::from_secs(seconds))?;
    }
    sandbox.git(&project, &["add", "wiki/late.md"])?;
    let lint = sandbox.run(&["lint", "--json"])?;
    assert!(lint.status.success(), "{lint}");
    let check = sandbox.run(&["update", "--check", "--full"])?;
    assert_eq!(check.status.code(), Some(1), "{check}");
    assert_eq!(check.stdout, "Would update: late.md\n");
    assert_eq!(
        check.stderr,
        "Would restamp late.md: edited since its updated: stamp\n\n\
        1 file would change (run without --check to apply).\n"
    );
    assert_eq!(
        publish(&sandbox)?,
        format!("{CLOCK_WARNING}Restamped 1 file edited since its stamp\nUpdated 1 file.\n")
    );
    for (name, _, _, expected) in cases {
        assert_eq!(
            fs::read_to_string(root.join(format!("{name}.md")))?,
            page(name, expected)
        );
    }
    assert_clean(&sandbox)
}

/// Checks that a broken policy stops a sweep before scope resolution but leaves pages readable.
#[test]
fn update_validates_unused_settings_before_resolving_the_folder() -> TestResult {
    let (sandbox, root) = wiki()?;
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"map":{"indent":false}}"#,
    )?;
    fs::write(root.join("draft.md"), "Draft.\n")?;
    for args in [&["update", "--check", "absent"][..], &["update"]] {
        sandbox.assert_refused(
            sandbox.command(args),
            &["error: map.indent must be a string"],
        )?;
    }
    let read = sandbox.run(&["read", "draft"])?;
    assert!(read.status.success(), "{read}");
    assert_eq!(read.stdout, "Draft.\n");
    Ok(())
}

/// Checks that a bad scope never falls back to a root sweep.
#[test_case("draft", " (a scope is a folder and this is a page in the wiki root)" ; "a page as a scope")]
#[test_case("absent/..", "" ; "missing parent")]
#[test_case("alias", "" ; "unreachable link")]
fn an_unreachable_scope_leaves_pending_work_alone(scope: &str, hint: &str) -> TestResult {
    let (sandbox, root) = wiki()?;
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
#[test_case("_config/settings.json", b"{}", "Found _config/settings.json" ; "legacy settings")]
#[test_case("z.md", b"<<<<<<< HEAD\n", "Merge conflict markers in: y.md, z.md" ; "conflicts")]
fn refused_sweeps_report_earlier_warnings_and_write_nothing(
    name: &str,
    bytes: &[u8],
    reason: &str,
) -> TestResult {
    let (sandbox, root) = wiki()?;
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
    let (sandbox, root) = wiki()?;
    fs::create_dir(root.join("torn"))?;
    let skipped = [
        (
            "open.md",
            "---\r\ndesc: unfinished\r\n",
            "Malformed frontmatter (no closing ---)",
        ),
        (
            "flow.md",
            "---\r\n{name: old}\r\n---\r\n",
            "keys are not column-0 key: value lines",
        ),
        (
            "torn/_index.md",
            "Prose survives.\r\n",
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
    let warnings = "warning: 2 files with malformed frontmatter\n\
        warning: Empty or truncated index (no frontmatter) in torn/_index.md; restore it from git or delete it to rebuild\n\
        warning: Skipping bad name.md: invalid name (fails the 'identifier' rule)\n";
    let before = tree(&root)?;
    let check = sandbox.run(&["update", "--check"])?;
    assert_eq!(check.status.code(), Some(1), "{check}");
    assert_eq!(
        check.stdout,
        "Would update: bad name.md\nWould update: draft.md\nWould update: _index.md\n"
    );
    assert_eq!(
        check.stderr,
        format!(
            "Would adopt 2 bare pages\n{warnings}Would add 4 new links\n\
             hint: Run with --full to list each line.\n\n3 files would change (run without --check to apply).\n"
        )
    );
    assert_eq!(tree(&root)?, before);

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
    assert_eq!(quiet.stdout, "");
    assert_eq!(quiet.stderr, warnings);
    Ok(())
}

/// Checks that a scoped preview avoids sibling indexes but a write preflights them for counts.
#[cfg_attr(target_os = "linux", test_case("bytes", r"other/\udcff.md': name is not valid UTF-8 at byte 6" ; "bad name"))]
#[test_case("fifo", "not a regular file" ; "pipe")]
#[test_case("outside", "a symlink" ; "private target")]
#[test_case("dangling", "a broken link" ; "dangling link")]
fn a_bad_sibling_stops_a_scoped_write_before_adoption(kind: &str, reason: &str) -> TestResult {
    let (sandbox, root) = wiki()?;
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
    let mut preview = sandbox.command(&["update", "notes", "--check"]);
    preview.stdout(Stdio::piped()).stderr(Stdio::piped());
    let check = Spawned::new(preview)?.finish()?;
    assert_eq!(check.status.code(), Some(1), "{check:?}");
    assert_eq!(
        check.stdout,
        b"Would update: notes/draft.md\nWould update: notes/_index.md\n"
    );
    assert_eq!(tree(&sandbox.work())?, before);
    sandbox.assert_refused(sandbox.command(&["update", "notes"]), &["other/", reason])
}

/// Checks that filenames and rows use UTF-8 even under a different locale.
#[test]
fn a_non_utf8_locale_keeps_unicode_names() -> TestResult {
    let (sandbox, root) = wiki()?;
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
    let (sandbox, root) = wiki()?;
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"timestamp":{"timezone":"Test/Zone"}}"#,
    )?;
    fs::write(root.join("page.md"), "Text.\n")?;
    let zones = sandbox.work().join("zones");
    fs::create_dir_all(zones.join("Test"))?;
    fs::write(zones.join("Test/Zone"), crate::support::east_zone())?;

    let before = tree(&root)?;
    let refused = sandbox.run(&["update"])?;
    assert_eq!(refused.status.code(), Some(2), "{refused}");
    assert!(
        refused
            .stderr
            .contains("Unknown timestamp.timezone 'Test/Zone'"),
        "{refused}"
    );
    assert_eq!(tree(&root)?, before);

    let mut command = sandbox.command(&["update"]);
    command
        .env("TZDIR", &zones)
        .env("WIKI_FREEZE_TIME", "9999-12-31T22:00:00Z");
    let refused = sandbox.observe(command)?;
    assert_eq!(refused.status.code(), Some(2), "{refused}");
    assert!(refused.stderr.contains("time zone"), "{refused}");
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
    let (sandbox, root) = wiki()?;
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
            "{CLOCK_WARNING}Adopted 1 bare page (frontmatter added)\nerror: '{}': {}\n",
            root.join("big.md").display(),
            io::Error::from_raw_os_error(libc::EFBIG)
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

/// Checks that losing the reader of the narration does not cancel the write.
#[test]
fn a_closed_stderr_does_not_cancel_publication() -> TestResult {
    let (sandbox, root) = wiki()?;
    fs::write(root.join("draft.md"), "Draft.\n")?;
    let (_, writer) = io::pipe()?;
    let mut command = sandbox.command(&["update", "--full"]);
    command.stderr(writer);
    let run = sandbox.observe(command)?;
    assert!(run.status.success(), "{run}");
    assert_eq!(run.stdout, "");
    assert_eq!(run.stderr, "");
    assert!(fs::read_to_string(root.join("draft.md"))?.starts_with("---\nname: draft\n"));
    Ok(())
}

/// Checks that stopping an update leaves no live Git child and reports no pending changes.
#[test_case("INT", libc::SIGINT, false ; "interrupt")]
#[test_case("TERM", libc::SIGTERM, false ; "terminate")]
#[test_case("INT", libc::SIGINT, true ; "interrupt twice")]
fn a_signal_stops_git_status(name: &str, killed: i32, again: bool) -> TestResult {
    let (sandbox, root) = wiki()?;
    fs::write(root.join(".wiki/settings.json"), r#"{"typo":1}"#)?;
    fs::write(root.join("draft.md"), "Draft.\n")?;
    sandbox.git(&root, &["init", "-q"])?;
    let command = sandbox.command(&["update", "--check"]);
    let (mut run, pid) = sandbox.pause_at_git(command, "status")?;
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
    let start = Instant::now();
    while signal::alive(&pid)? {
        anyhow::ensure!(
            start.elapsed() < signal::DEADLINE,
            "git {pid} is still running"
        );
        thread::sleep(signal::POLL);
    }
    Ok(())
}

/// Checks that a signal during publication leaves each page wholly old or wholly new.
#[test_case(&["update"], "INT", libc::SIGINT ; "interrupt")]
#[test_case(&["update", "--full"], "TERM", libc::SIGTERM ; "terminate")]
#[test_case(&["update"], "HUP", libc::SIGHUP ; "hangup")]
#[test_case(&["update", "--full"], "QUIT", libc::SIGQUIT ; "quit")]
#[test_case(&["new", "tools", "--desc", "Tools.", "--content", "Overview."], "INT", libc::SIGINT ; "parent sweep after new")]
fn a_stopped_publication_leaves_whole_pages(args: &[&str], name: &str, killed: i32) -> TestResult {
    let (sandbox, root) = many_pages()?;
    fs::write(root.join(".wiki/settings.json"), r#"{"typo":1}"#)?;
    let mut command = sandbox.command(args);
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
    assert_eq!(
        String::from_utf8(output.stderr)?,
        format!("{CLOCK_WARNING}warning: .wiki/settings.json: unknown key 'typo' (ignored)\n")
    );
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
    if args[0] == "new" {
        assert_eq!(
            fs::read_to_string(root.join("tools/_index.md"))?,
            format!(
                "---\nname: tools\ndesc: Tools.\ntags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n\
                 ---\n\n# tools\n\n***\n\nOverview.\n"
            )
        );
    }
    assert_eq!(
        fs::read_dir(root)?.count(),
        PAGES + 2 + usize::from(args[0] == "new")
    );
    Ok(())
}

/// Checks that a signal partway through full narration suppresses the closing summary.
#[test]
fn an_interrupt_during_notices_omits_the_total() -> TestResult {
    let (sandbox, root) = many_pages()?;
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
    assert_eq!(output.status.signal(), Some(libc::SIGINT));
    assert!(output.stdout.is_empty());
    let notices = String::from_utf8([&byte[..], &output.stderr].concat())?;
    assert!(notices.starts_with("Adopted bare page: p0000.md (frontmatter added)\n"));
    assert!(!notices.contains("\nUpdated "));
    assert!(fs::read_to_string(root.join("_index.md"))?.contains("[[p0000|p0000]]"));
    Ok(())
}

/// Makes the project's wiki without editor or Git integration.
fn wiki() -> TestResult<(Sandbox, PathBuf)> {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("wiki");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(root.join("_index.md"), INDEX)?;
    Ok((sandbox, root))
}

/// Makes a wiki whose pages are all pending adoption.
fn many_pages() -> TestResult<(Sandbox, PathBuf)> {
    let (sandbox, root) = wiki()?;
    for index in 0..PAGES {
        fs::write(root.join(format!("p{index:04}.md")), "Draft.\n")?;
    }
    Ok((sandbox, root))
}

/// Adds a page with an authored description and no pending repairs.
fn page(root: &Path, name: &str, desc: &str) -> TestResult {
    fs::write(
        root.join(format!("{name}.md")),
        format!(
            "---\nname: {name}\ndesc: {desc}\ncreated: {NOW}\nupdated: {NOW}\n---\n\n# {name}\n"
        ),
    )?;
    Ok(())
}

/// Returns the root index with the expected listing and authored text after a repair.
fn updated_index(body: &str) -> String {
    format!(
        "---\nname: wiki\ndesc: Notes.\ncreated: 2020-01-01T00:00:00Z\n\
         updated: {NOW}\n---\n\n# wiki\n\n{body}\n"
    )
}

/// Runs a successful update and returns its narration.
fn publish(sandbox: &Sandbox) -> TestResult<String> {
    let write = frozen(sandbox, &["update"], NOW)?;
    assert!(write.status.success(), "{write}");
    assert_eq!(write.stdout, "");
    Ok(write.stderr)
}

/// Checks that a second pass sees neither more changes nor warnings.
fn assert_clean(sandbox: &Sandbox) -> TestResult {
    let check = sandbox.run(&["update", "--check"])?;
    assert!(check.status.success(), "{check}");
    assert_eq!(check.stdout, "");
    assert_eq!(check.stderr, "Nothing to update.\n");
    Ok(())
}

/// Runs a command offline at an explicit instant.
fn frozen(sandbox: &Sandbox, args: &[&str], instant: &str) -> TestResult<RunOutput> {
    let mut command = sandbox.command(args);
    command.env("WIKI_FREEZE_TIME", instant);
    sandbox.observe(command)
}
