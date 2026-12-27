//! Search results, changing pages and competing readers of the same index.

use std::fs;
use std::os::unix;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::time::SystemTime;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::PASSAGE_INDEX;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;
use crate::support::spawned::Spawned;

/// Checks membership independently of rank, including duplicate or stale hits.
fn search(sandbox: &Sandbox, args: &[&str], expected: &[&str]) -> TestResult<Value> {
    let mut command = sandbox.command(&["search", "--json"]);
    command.args(args);
    let output = sandbox.observe(command)?;
    let (status, notice) = if expected.is_empty() {
        (1, "No matches found.\n")
    } else {
        (0, "")
    };
    assert_eq!(output.status.code(), Some(status), "{args:?}: {output}");
    assert_eq!(output.stderr, notice, "{args:?}");
    let report: Value = serde_json::from_str(&output.stdout)?;
    let mut actual = paths(&report);
    actual.sort_unstable();
    assert_eq!(actual, expected, "{args:?}");
    assert_eq!(report["summary"], json!({"results": expected.len()}));
    Ok(report)
}

/// Checks the complete tree, including word counts.
fn check_map(sandbox: &Sandbox, expected: &str) -> TestResult {
    let output = sandbox.run(&["map"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stderr, "");
    assert_eq!(output.stdout, expected);
    Ok(())
}

/// Checks that search and read follow a rename immediately and map follows the authored rows until update.
#[test]
fn a_renamed_page_is_searchable_before_it_is_linked() -> TestResult {
    let sandbox = wiki(&[
        (
            "_index.md",
            "---\nname: work\n---\n\n# work\n\n[[old|old]]: First draft.\n\n***\n",
        ),
        ("old.md", "# old\n\nWalrus.\n"),
    ])?;
    let root = sandbox.work();
    search(&sandbox, &["walrus"], &["old.md"])?;
    check_map(&sandbox, "old (3): First draft.\n")?;

    fs::rename(root.join("old.md"), root.join("new.md"))?;
    let edited = "---\nname: new\ndesc: Revised draft.\n---\n\n# new\n\nAn Arctic seal.";
    fs::write(root.join("new.md"), edited)?;
    check_map(&sandbox, "old (broken): First draft.\n")?;
    search(&sandbox, &["walrus"], &[])?;
    search(&sandbox, &["seal"], &["new.md"])?;
    let read = sandbox.run(&["read", "new"])?;
    assert!(read.status.success(), "{read}");
    assert_eq!(read.stdout, edited);

    let updated = sandbox.run(&["update"])?;
    assert!(updated.status.success(), "{updated}");
    check_map(&sandbox, "new (5): Revised draft.\n")?;
    let warm = search(&sandbox, &["seal"], &["new.md"])?;
    fs::remove_dir_all(root.join(".wiki/cache"))?;
    check_map(&sandbox, "new (5): Revised draft.\n")?;
    assert_eq!(search(&sandbox, &["seal"], &["new.md"])?, warm);
    Ok(())
}

/// Checks that each metadata hit beats prose and an earlier path added later wins the last place.
#[test]
fn ranking_uses_page_fields_and_breaks_ties_before_the_limit() -> TestResult {
    let sandbox = wiki(&[
        ("title.md", "---\ntitle: narwhal\n---\nIce floe\n"),
        ("name.md", "---\nname: narwhal\n---\nIce floe\n"),
        ("desc.md", "---\ndesc: narwhal\n---\nIce floe\n"),
        ("heading.md", "## narwhal\n\nIce floe\n"),
        (
            "tags.md",
            "---\n\u{feff}\u{feff}name: tags\n# tags\ntags: [narwhal]\n---\nIce floe\n",
        ),
        ("z.md", "A   narwhal\tswims.\n"),
    ])?;
    let report = document(&sandbox, &["search", "narwhal"])?;
    let hits = report["results"].as_array().expect("ranked hits");
    let (prose, fields) = hits.split_last().expect("prose hit");
    let mut metadata: Vec<_> = fields
        .iter()
        .map(|hit| hit["path"].as_str().expect("path"))
        .collect();
    metadata.sort_unstable();
    assert_eq!(
        metadata,
        ["desc.md", "heading.md", "name.md", "tags.md", "title.md"]
    );
    let score = |hit: &Value| hit["score"].as_f64().expect("score");
    assert!(
        hits.windows(2)
            .all(|pair| score(&pair[0]) >= score(&pair[1])),
        "{hits:?}"
    );
    assert!(score(prose) > 0.0 && fields.iter().all(|hit| score(hit) > score(prose)));
    assert_eq!(prose["path"], "z.md");
    assert_eq!(prose["snippet"], "A >>narwhal<< swims.");

    fs::copy(sandbox.work().join("z.md"), sandbox.work().join("a.md"))?;
    let limit = hits.len().to_string();
    metadata.insert(0, "a.md");
    let limited = search(&sandbox, &["narwhal", "--limit", &limit], &metadata)?;
    assert_eq!(paths(&limited).last(), Some(&"a.md"));
    Ok(())
}

/// Checks that operators, tag filters and prefixes respect the same subtree boundary.
#[test_case(&["cafe OR pear", "a"], &["a/a.md"]; "ordinary terms include a literal OR")]
#[test_case(&["cafe OR pear", "a", "--raw", "--tag", "red"], &["a/a.md", "a/d.md", "a/sub/b.md"]; "tag applies to both branches")]
#[test_case(&["cafe pea", "a", "--prefix"], &["a/a.md", "a/c.md", "a/sub/b.md"]; "only the final term is a prefix")]
fn query_modes_select_only_matching_pages(args: &[&str], expected: &[&str]) -> TestResult {
    let red = "---\ntags: [red]\n---\ncafé OR pear\n";
    let sandbox = wiki(&[
        ("a/a.md", red),
        ("a/sub/b.md", "---\ntags: [red]\n---\ncafé pearl\n"),
        ("a/c.md", "---\ntags: [blue]\n---\ncafé pear red\n"),
        ("a/d.md", "---\ntags: [red]\n---\ncafeteria pear\n"),
        ("ab/other.md", red),
        ("a/_index.md", red),
        ("a/fruit.txt", red),
    ])?;
    search(&sandbox, args, expected)?;
    Ok(())
}

/// Checks that a phrase spanning several lines keeps its last word and source bytes.
#[test_case(r#"body:"ferry service schedule""#; "phrase alone")]
#[test_case(r#"body:cafe AND body:"ferry service schedule""#; "overlapping excerpts")]
fn a_multiline_phrase_keeps_its_full_source_span(query: &str) -> TestResult {
    let header = "---\r\ntitle: Café\r\n---\r\n";
    let body = "At the café we checked the\r\nferry\r\nservice\r\nschedule.";
    let page = format!("{header}{body}\r\n## Other routes\r\n");
    let sandbox = wiki(&[("log.md", &page)])?;
    let args = [
        "search",
        "--raw",
        query,
        "--snippet-tokens",
        "3",
        "--passages",
        "1",
    ];
    let report = document(&sandbox, &args)?;
    let hit = &report["results"][0]["passages"][0];
    assert_eq!(hit["line_start"], 4);
    assert_eq!(hit["line_end"], 7);
    assert_eq!(hit["byte_start"], header.len());
    assert_eq!(hit["byte_end"], header.len() + body.len());
    let read = document(&sandbox, &["read", "--range", "log.md", "4:7"])?;
    assert_eq!(hit["text"], read["results"][0]["text"]);
    Ok(())
}

/// Checks that a title hit cites both matching fields in their original order.
#[test_case("name: \"caf\\u00e9\"\r\ntags: [trip]\r\ntitle: Ferry", "cafe ferry"; "separate terms")]
#[test_case("title: Ferry\r\ntags: [trip]\r\nname: \"caf\\u00e9\"", r#"title:"cafe ferry""#; "one phrase")]
fn a_title_hit_covers_both_name_and_title(fields: &str, query: &str) -> TestResult {
    let page = format!("---\r\n{fields}\r\ndesc: A crossing.\r\n---\r\n");
    let sandbox = wiki(&[("log.md", &page)])?;
    let report = document(&sandbox, &["search", "--raw", query, "--passages", "1"])?;
    let hit = &report["results"][0]["passages"][0];
    assert_eq!(hit["match_field"], "title");
    assert_eq!(hit["line_start"], 2);
    assert_eq!(hit["line_end"], 4);
    let start = "---\r\n".len();
    assert_eq!(hit["byte_start"], start);
    assert_eq!(hit["byte_end"], start + fields.len());
    Ok(())
}

/// Checks that an expanded query with no hits still emits a complete report.
#[test]
fn a_passage_miss_reports_zero_candidates() -> TestResult {
    let sandbox = wiki(&[("trip.md", "Ferry tickets at the harbor.\n")])?;
    let miss = sandbox.run(&["search", "airport", "--facets", "--entities", "--json"])?;
    assert_eq!(miss.status.code(), Some(1), "{miss}");
    assert_eq!(miss.stderr, "No matches found.\n");
    assert_eq!(
        serde_json::from_str::<Value>(&miss.stdout)?,
        json!({
            "results": [],
            "summary": {"results": 0, "candidates": 0, "mode": "all", "truncated": false}
        })
    );
    Ok(())
}

/// Checks that search returns readable paths and distinguishes folders whose
/// accents are composed differently where the file system distinguishes them.
#[test]
fn search_keeps_the_spelling_of_each_walked_path() -> TestResult {
    let first = "e\u{301}/ice.md";
    let second = "é/ice.md";
    let sandbox = wiki(&[(first, "walrus one\n")])?;
    let mut expected = vec![first];
    if !sandbox.work().join(second).try_exists()? {
        fs::create_dir(sandbox.work().join("é"))?;
        fs::write(sandbox.work().join(second), "walrus two\n")?;
        expected.push(second);
    }
    search(&sandbox, &["walrus"], &expected)?;
    for path in expected {
        let (scope, _) = path.split_once('/').expect("page below a folder");
        let report = search(&sandbox, &["walrus", scope], &[path])?;
        let read = sandbox.run(&["read", paths(&report)[0]])?;
        assert!(read.status.success(), "{read}");
        assert_eq!(read.stdout, fs::read_to_string(sandbox.work().join(path))?);
    }
    Ok(())
}

/// Checks that a refresh picks up simultaneous edits, additions, deletions and moves.
#[test]
fn a_mixed_refresh_preserves_unrelated_files() -> TestResult {
    let sandbox = wiki(&[
        ("draft.md", "before"),
        ("gone.md", "before"),
        ("notes/trip.md", "before"),
    ])?;
    let root = sandbox.work();
    let cache = root.join(".wiki/cache");
    fs::create_dir(&cache)?;
    let unrelated = [
        "search.db",
        "search.db-wal",
        "search.db-shm",
        "search.db-journal",
    ];
    for name in unrelated {
        fs::write(cache.join(name), name)?;
    }
    search(
        &sandbox,
        &["before"],
        &["draft.md", "gone.md", "notes/trip.md"],
    )?;
    assert_eq!(fs::read(cache.join(".gitignore"))?, b"*\n");

    let draft = root.join("draft.md");
    let modified = fs::metadata(&draft)?.modified()?;
    fs::write(&draft, "edited twice")?;
    fs::File::options()
        .write(true)
        .open(draft)?
        .set_modified(modified)?;
    fs::remove_file(root.join("gone.md"))?;
    fs::rename(root.join("notes/trip.md"), root.join("trip.md"))?;
    fs::write(root.join("notes/new.md"), "edited")?;
    search(&sandbox, &["edited", "notes"], &["notes/new.md"])?;
    search(&sandbox, &["before"], &["trip.md"])?;
    let edited = || search(&sandbox, &["edited"], &["draft.md", "notes/new.md"]);
    let warm = edited()?;
    for name in unrelated {
        assert_eq!(fs::read(cache.join(name))?, name.as_bytes());
    }
    fs::rename(cache, sandbox.home().join("cache"))?;
    assert_eq!(edited()?, warm);
    Ok(())
}

/// Checks that same-size edits refresh search and both the page and folder word counts.
#[test_case(false, false, 0; "in-place edit")]
#[test_case(false, true, 0; "in-place edit followed by chmod")]
#[test_case(true, false, 0; "atomic replacement")]
#[test_case(false, false, 1; "one nanosecond later")]
fn same_size_edits_refresh_search_and_counts(
    replace: bool,
    read_only: bool,
    nanos: u64,
) -> TestResult {
    let sandbox = wiki(&[
        ("_index.md", "[[notes/_index|notes/]]\n***\n"),
        ("notes/_index.md", "[[notes/ice|ice]]\n***\n"),
        ("notes/ice.md", "red fox\n"),
    ])?;
    let page = sandbox.work().join("notes/ice.md");
    let before = fs::metadata(&page)?;
    let modified = before.modified()?;
    check_map(&sandbox, "notes/ (2/4)\n  ice (2)\n")?;
    search(&sandbox, &["fox"], &["notes/ice.md"])?;

    let target = if replace {
        page.with_file_name("temp")
    } else {
        page.clone()
    };
    fs::write(&target, "sparrow\n")?;
    fs::File::options()
        .write(true)
        .open(&target)?
        .set_modified(modified + Duration::from_nanos(nanos))?;
    if replace {
        fs::rename(target, &page)?;
    }
    if read_only {
        fs::set_permissions(&page, fs::Permissions::from_mode(0o444))?;
    }
    let after = fs::metadata(&page)?;
    assert_eq!(before.len(), after.len());
    if nanos == 0 {
        assert_eq!(after.modified()?, modified);
    }
    // A coarse clock may leave an in-place edit with no observable change.
    if !replace
        && before.modified()? == after.modified()?
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
    {
        return Ok(());
    }
    search(&sandbox, &["fox"], &[])?;
    let current = || {
        check_map(&sandbox, "notes/ (2/3)\n  ice (1)\n")?;
        search(&sandbox, &["sparrow"], &["notes/ice.md"])
    };
    let warm = current()?;
    fs::remove_dir_all(sandbox.work().join(".wiki/cache"))?;
    assert_eq!(current()?, warm);
    Ok(())
}

/// Checks that only page search can show old text while a page contains invalid UTF-8.
#[test]
fn only_page_search_keeps_stale_hits_until_repair() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page = sandbox.work().join("ice.md");
    let seal_passages = ["search", "seal", "--unit", "passage"];
    let walrus_passages = ["search", "walrus", "--unit", "passage"];
    fs::write(&page, "An  Arctic\tseal.\n")?;
    search(&sandbox, &["seal"], &["ice.md"])?;
    assert_eq!(paths(&document(&sandbox, &seal_passages)?), ["ice.md"]);

    fs::write(&page, b"seal\xff")?;
    let warning = "warning: Skipping ice.md: unreadable, or not valid UTF-8\n";
    let output = sandbox.run(&["search", "seal"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stderr, warning);
    assert_eq!(
        output.stdout,
        "  0.000  ice.md\n         An Arctic >>seal<<.\n"
    );
    // Passage search warns on the failed read and again on the cached failure.
    for args in [&["match", "seal"][..], &seal_passages, &walrus_passages] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output}");
        assert_eq!(output.stdout, "");
        assert_eq!(output.stderr, format!("{warning}No matches found.\n"));
    }

    fs::write(&page, "Walrus.\n")?;
    search(&sandbox, &["seal"], &[])?;
    search(&sandbox, &["walrus"], &["ice.md"])?;
    assert_eq!(paths(&document(&sandbox, &walrus_passages)?), ["ice.md"]);
    Ok(())
}

/// Checks that argument and scope errors leave the index untouched.
#[test_case(&["x", "--prefix", "--raw", "--limit", "0"], "--prefix and --raw are mutually exclusive"; "incompatible flags before invalid limit")]
#[test_case(&["x", "--limit", "0"], "--limit must be >= 1"; "zero limit")]
#[test_case(&[" \t"], "Please provide a non-empty query"; "blank terms")]
#[test_case(&[" \t", "--raw"], "Please provide a non-empty query"; "blank expression")]
#[test_case(&["x", "missing"], "Wiki folder not found: 'missing'"; "unknown subtree")]
fn invalid_queries_fail_before_indexing(args: &[&str], reason: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let mut command = sandbox.command(&["search"]);
    command.args(args);
    sandbox.assert_refused(command, &[reason])
}

/// Checks that a raw query fails after refresh and a tag cannot repair its syntax.
#[test_case("walrus OR", &[]; "incomplete expression")]
#[test_case("apple) OR (pear", &["--tag", "red"]; "unbalanced parentheses")]
fn raw_query_errors_follow_refresh_warnings(query: &str, args: &[&str]) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("bad.md"), [0xff])?;
    let mut command = sandbox.command(&["search", query, "--raw", "--json"]);
    command.args(args);
    let raw = sandbox.observe(command)?;
    assert_eq!(raw.status.code(), Some(2), "{raw}");
    assert!(raw.stdout.is_empty());
    let warning = "warning: Skipping bad.md: unreadable, or not valid UTF-8\n";
    assert!(
        raw.stderr
            .starts_with(&format!("{warning}error: Invalid FTS5 query '{query}'")),
        "{raw}"
    );

    // The previous refresh committed, so the unchanged page needs no second warning.
    let invalid = sandbox.run(&["search", "\"bad\ncolumn\x1b\":walrus", "--raw"])?;
    assert_eq!(invalid.status.code(), Some(2), "{invalid}");
    assert!(invalid.stdout.is_empty());
    assert!(invalid.stderr.contains("no such column"), "{invalid}");
    assert_eq!(invalid.stderr.lines().count(), 1, "{invalid}");
    assert!(!invalid.stderr.contains('\x1b'));
    Ok(())
}

/// Checks that two cold searches return every page across batches, even under a small file limit.
#[test]
fn concurrent_searches_publish_one_complete_index() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let pages: Vec<_> = (0..300).map(|i| format!("p{i:03}.md")).collect();
    for path in &pages {
        fs::write(sandbox.work().join(path), "walrus\n")?;
    }
    let limit = pages.len().to_string();
    let mut limited = sandbox.shell(&format!(
        "ulimit -S -n 20 && WIKI_THREADS=256 exec \"$0\" search walrus --limit {limit} --json"
    ));
    let mut ordinary = sandbox.command(&["search", "walrus", "--limit", &limit, "--json"]);
    for command in [&mut limited, &mut ordinary] {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    let limited = Spawned::new(limited)?;
    let ordinary = Spawned::new(ordinary)?;
    let warning = "warning: WIKI_THREADS names 256 threads, but the limit of 20 open files leaves room for 1; running 1\n";
    for (child, stderr) in [(limited, warning), (ordinary, "")] {
        let output = child.finish()?;
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stderr)?, stderr);
        let report: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(paths(&report), pages);
        assert_eq!(report["summary"], json!({"results": pages.len()}));
    }
    let first: Vec<_> = pages.iter().take(10).map(String::as_str).collect();
    search(&sandbox, &["walrus"], &first)?;
    Ok(())
}

/// Checks that neither the database nor a journal can redirect SQLite writes outside the wiki.
#[test_case("", false; "symlinked database")]
#[test_case("", true; "hard linked database")]
#[test_case("-journal", false; "rollback journal")]
#[test_case("-wal", true; "write ahead log")]
#[test_case("-shm", false; "shared memory")]
fn a_linked_database_member_and_its_target_are_untouched(suffix: &str, hard: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let cache = sandbox.work().join(".wiki/cache");
    fs::create_dir(&cache)?;
    let link = cache.join(format!("pages.db{suffix}"));
    let outside = sandbox.home().join("draft");
    fs::write(&outside, "a draft at the cache path")?;
    if hard {
        fs::hard_link(&outside, &link)?;
    } else {
        unix::fs::symlink(&outside, &link)?;
    }
    let original = fs::symlink_metadata(&link)?;
    sandbox.assert_refused(
        sandbox.command(&["search", "seal"]),
        &["Refusing to modify a linked search database or journal"],
    )?;
    assert_eq!(fs::symlink_metadata(&link)?.ino(), original.ino());
    Ok(())
}

/// Checks that SQLite never opens or removes a FIFO at the rollback journal path.
#[test_case("pages.db", &["search", "walrus"], false; "empty page index")]
#[test_case("pages.db", &["search", "walrus"], true; "populated page index")]
#[test_case(PASSAGE_INDEX, &["search", "walrus", "--unit", "passage"], false; "passage index")]
fn a_fifo_at_the_rollback_journal_is_refused(name: &str, args: &[&str], warm: bool) -> TestResult {
    let sandbox = wiki(&[("a.md", "walrus\n")])?;
    let cache = sandbox.work().join(".wiki/cache");
    if warm {
        assert_eq!(paths(&document(&sandbox, args)?), ["a.md"]);
    } else {
        fs::create_dir(&cache)?;
        fs::write(cache.join(name), b"")?;
    }
    let journal = format!("{name}-journal");
    let made = Command::new("mkfifo").arg(cache.join(&journal)).status()?;
    anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
    sandbox.assert_refused(sandbox.command(args), &[&journal, "not a regular file"])
}

/// Checks that search accepts a modification time beyond signed 64-bit nanoseconds.
#[cfg(target_os = "linux")]
#[test]
fn search_accepts_a_time_beyond_signed_nanoseconds() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let path = sandbox.work().join("future.md");
    fs::write(&path, "walrus\n")?;
    let page = fs::File::options().write(true).open(path)?;
    let late = SystemTime::UNIX_EPOCH + Duration::from_nanos(i64::MAX.unsigned_abs() + 1);
    page.set_modified(late)?;
    // Some filesystems clamp a modification time to 2038.
    if page.metadata()?.modified()? == late {
        search(&sandbox, &["walrus"], &["future.md"])?;
    }
    Ok(())
}

/// The pool can be wider than the display limit, even for common words.
#[test]
fn candidate_and_result_limits_apply_at_different_stages() -> TestResult {
    let sandbox = wiki(&[
        ("log.md", "---\nname: Harbor\n---\nThe ferry.\n"),
        ("note.md", "The next sailing leaves at noon.\n"),
    ])?;
    search(&sandbox, &["the", "--min-score", "1"], &["log.md"])?;
    let args = [
        "search",
        "the",
        "--show-meta",
        "--candidates",
        "2",
        "--limit",
        "1",
    ];
    let report = document(&sandbox, &args)?;
    assert_eq!(report["summary"]["candidates"], 2);
    assert_eq!(paths(&report), ["log.md"]);
    assert_eq!(report["results"][0]["meta"]["title"], "Harbor");
    Ok(())
}
