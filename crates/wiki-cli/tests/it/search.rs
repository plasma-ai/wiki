//! Search results, changing pages and competing readers of the same index.

use std::fs;
use std::os::unix;
use std::os::unix::fs::FileTypeExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
use std::time::SystemTime;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;
use crate::support::spawned::Spawned;

/// Checks the result count and returns the hits in the order the command printed.
fn results(bytes: &[u8]) -> TestResult<Vec<Value>> {
    let mut document: Value = serde_json::from_slice(bytes)?;
    let hits = document["results"].as_array_mut().expect("results array");
    let hits = std::mem::take(hits);
    assert_eq!(document["summary"], json!({"results": hits.len()}));
    for hit in &hits {
        assert!(
            hit["path"].is_string() && hit["snippet"].is_string(),
            "{hit}"
        );
        assert!(hit["score"].is_number(), "{hit}");
    }
    Ok(hits)
}

/// Checks membership independently of rank, including duplicate or stale hits.
fn search(sandbox: &Sandbox, args: &[&str], expected: &[&str]) -> TestResult<Vec<Value>> {
    let mut command = sandbox.command(&["search", "--json"]);
    command.args(args);
    let output = sandbox.observe(command)?;
    let status = i32::from(expected.is_empty());
    let notice = if expected.is_empty() {
        "No matches found.\n"
    } else {
        ""
    };
    assert_eq!(output.status.code(), Some(status), "{args:?}: {output}");
    assert_eq!(output.stderr, notice, "{args:?}");
    let hits = results(output.stdout.as_bytes())?;
    let mut paths: Vec<_> = hits
        .iter()
        .map(|hit| hit["path"].as_str().expect("path"))
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, expected, "{args:?}");
    Ok(hits)
}

/// Checks that search and read follow a rename immediately and map follows the authored rows until update.
#[test]
fn a_renamed_page_is_searchable_before_it_is_linked() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let map = |expected: &str| -> TestResult {
        let output = sandbox.run(&["map"])?;
        assert!(output.status.success(), "{output}");
        assert_eq!(output.stderr, "");
        assert_eq!(output.stdout, expected);
        Ok(())
    };
    fs::write(
        root.join("_index.md"),
        "---\nname: work\n---\n\n# work\n\n[[old|old]]: First draft.\n\n***\n",
    )?;
    fs::write(root.join("old.md"), "# old\n\nWalrus.\n")?;
    search(&sandbox, &["walrus"], &["old.md"])?;
    map("old (3): First draft.\n")?;

    fs::rename(root.join("old.md"), root.join("new.md"))?;
    let edited = "---\nname: new\ndesc: Revised draft.\n---\n\n# new\n\nAn Arctic seal.";
    fs::write(root.join("new.md"), edited)?;
    map("old (broken): First draft.\n")?;
    search(&sandbox, &["walrus"], &[])?;
    search(&sandbox, &["seal"], &["new.md"])?;
    let read = sandbox.run(&["read", "new"])?;
    assert!(read.status.success(), "{read}");
    assert_eq!(read.stdout, edited);

    let updated = sandbox.run(&["update"])?;
    assert!(updated.status.success(), "{updated}");
    let cache = root.join(".wiki/cache");
    for cold in [false, true] {
        if cold {
            fs::remove_dir_all(&cache)?;
        }
        map("new (5): Revised draft.\n")?;
        search(&sandbox, &["walrus"], &[])?;
        search(&sandbox, &["seal"], &["new.md"])?;
        assert!(cache.join("word_counts.v2.json").is_file());
        assert!(cache.join("search.v2.db").is_file());
    }
    Ok(())
}

/// Checks that each metadata hit beats prose and an earlier path added later wins the last place.
#[test]
fn ranking_uses_page_fields_and_breaks_ties_before_the_limit() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    for (path, text) in [
        ("title.md", "---\ntitle: narwhal\n---\nIce floe\n"),
        ("name.md", "---\nname: narwhal\n---\nIce floe\n"),
        ("desc.md", "---\ndesc: narwhal\n---\nIce floe\n"),
        ("heading.md", "## narwhal\n\nIce floe\n"),
        (
            "tags.md",
            "---\n\u{feff}\u{feff}name: tags\n# tags\ntags: [narwhal]\n---\nIce floe\n",
        ),
        ("z.md", "A   narwhal\tswims.\n"),
    ] {
        fs::write(root.join(path), text)?;
    }
    let mut expected = [
        "desc.md",
        "heading.md",
        "name.md",
        "tags.md",
        "title.md",
        "z.md",
    ];
    let hits = search(&sandbox, &["narwhal"], &expected)?;
    let scores: Vec<_> = hits
        .iter()
        .map(|hit| hit["score"].as_f64().expect("score"))
        .collect();
    assert!(scores.windows(2).all(|pair| pair[0] >= pair[1]), "{hits:?}");
    assert!(scores[4] > scores[5] && scores[5] > 0.0, "{hits:?}");
    assert_eq!(hits[5]["path"], "z.md");
    assert_eq!(hits[5]["snippet"], "A >>narwhal<< swims.");

    fs::copy(root.join("z.md"), root.join("a.md"))?;
    expected[5] = "a.md";
    expected.sort_unstable();
    let hits = search(&sandbox, &["narwhal", "--limit", "6"], &expected)?;
    assert_eq!(hits[5]["path"], "a.md");
    Ok(())
}

/// Checks that operators, tag filters and prefixes respect the same subtree boundary.
#[test_case(&["cafe OR pear", "a"], &["a/a.md"]; "ordinary terms include a literal OR")]
#[test_case(&["cafe OR pear", "a", "--raw", "--tag", "red"], &["a/a.md", "a/d.md", "a/sub/b.md"]; "tag applies to both branches")]
#[test_case(&["cafe pea", "a", "--prefix"], &["a/a.md", "a/c.md", "a/sub/b.md"]; "only the final term is a prefix")]
fn query_modes_select_only_matching_pages(args: &[&str], expected: &[&str]) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::create_dir_all(root.join("a/sub"))?;
    fs::create_dir(root.join("ab"))?;
    for (path, tag, body) in [
        ("a/a.md", "red", "café OR pear"),
        ("a/sub/b.md", "red", "café pearl"),
        ("a/c.md", "blue", "café pear red"),
        ("a/d.md", "red", "cafeteria pear"),
        ("ab/other.md", "red", "café OR pear"),
        ("a/_index.md", "red", "café OR pear"),
        ("a/fruit.txt", "red", "café OR pear"),
    ] {
        fs::write(
            root.join(path),
            format!("---\ntags: [{tag}]\n---\n{body}\n"),
        )?;
    }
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
    let report = document(
        &sandbox,
        &[
            "search",
            "--raw",
            query,
            "--snippet-tokens",
            "3",
            "--passages",
            "1",
        ],
    )?;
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
    let start = usize::try_from(hit["byte_start"].as_u64().expect("byte_start"))?;
    let end = usize::try_from(hit["byte_end"].as_u64().expect("byte_end"))?;
    assert_eq!(&page[start..end], fields);
    Ok(())
}

/// Checks that a tag cannot close an unbalanced raw query or filter only one branch.
#[test]
fn a_tag_cannot_repair_invalid_raw_syntax() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("fruit.md"), "apple\n")?;
    let output = sandbox.run(&[
        "search",
        "apple) OR (pear",
        "--raw",
        "--tag",
        "red",
        "--json",
    ])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    assert!(
        output
            .stderr
            .contains("Invalid FTS5 query 'apple) OR (pear'"),
        "{output}"
    );
    Ok(())
}

/// Checks that search returns readable paths and distinguishes folders whose
/// accents are composed differently where the file system distinguishes them.
#[test]
fn search_keeps_the_spelling_of_each_walked_path() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let first = "e\u{301}";
    let second = "é";
    fs::create_dir(root.join(first))?;
    fs::write(root.join(first).join("ice.md"), "walrus one\n")?;
    let mut folders = vec![(first, "walrus one\n")];
    if !root.join(second).try_exists()? {
        fs::create_dir(root.join(second))?;
        fs::write(root.join(second).join("ice.md"), "walrus two\n")?;
        folders.push((second, "walrus two\n"));
    }
    let paths: Vec<_> = folders
        .iter()
        .map(|(folder, _)| format!("{folder}/ice.md"))
        .collect();
    let expected: Vec<_> = paths.iter().map(String::as_str).collect();
    search(&sandbox, &["walrus"], &expected)?;
    for ((folder, body), path) in folders.into_iter().zip(expected) {
        let hits = search(&sandbox, &["walrus", folder], &[path])?;
        let output = sandbox.run(&["read", hits[0]["path"].as_str().expect("path")])?;
        assert!(output.status.success(), "{output}");
        assert_eq!(output.stdout, body);
    }
    Ok(())
}

/// Checks that either a size or a time change invalidates a hit, even in a mixed refresh.
#[test]
fn one_refresh_picks_up_edits_additions_deletions_and_moves() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let cache = root.join(".wiki/cache");
    fs::create_dir(&cache)?;
    let legacy = ["search.db", "search.db-wal", "search.db-shm"];
    for path in legacy {
        fs::write(cache.join(path), path)?;
    }
    fs::create_dir(root.join("notes"))?;
    let write = |path: &str, text: &str, time: u64| -> TestResult {
        let page = root.join(path);
        fs::write(&page, text)?;
        fs::File::options()
            .write(true)
            .open(page)?
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(time))?;
        Ok(())
    };
    let original = 1_700_000_000;
    let paths = ["a.md", "b.md", "gone.md", "notes/c.md"];
    for path in paths {
        write(path, "before", original)?;
    }
    search(&sandbox, &["before"], &paths)?;
    assert_eq!(fs::read(cache.join(".gitignore"))?, b"*\n");

    write("a.md", "edited", original + 1)?;
    write("b.md", "edited twice", original)?;
    fs::remove_file(root.join("gone.md"))?;
    fs::rename(root.join("notes/c.md"), root.join("c.md"))?;
    write("notes/d.md", "edited", original)?;
    search(&sandbox, &["edited", "notes"], &["notes/d.md"])?;
    search(&sandbox, &["before"], &["c.md"])?;
    search(&sandbox, &["edited"], &["a.md", "b.md", "notes/d.md"])?;
    for path in legacy {
        assert_eq!(fs::read(cache.join(path))?, path.as_bytes());
    }
    Ok(())
}

/// Checks that restoring a page's length and mtime still refreshes its hits.
#[test_case(false, false; "in-place edit")]
#[test_case(false, true; "in-place edit followed by chmod")]
#[test_case(true, false; "atomic replacement")]
fn restoring_the_modification_time_refreshes_search(replace: bool, read_only: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page = sandbox.work().join("ice.md");
    fs::write(&page, "red fox\n")?;
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    fs::File::options()
        .write(true)
        .open(&page)?
        .set_modified(modified)?;
    let before = fs::metadata(&page)?;
    search(&sandbox, &["fox"], &["ice.md"])?;

    let target = if replace {
        page.with_file_name("temp")
    } else {
        page.clone()
    };
    fs::write(&target, "sparrow\n")?;
    fs::File::options()
        .write(true)
        .open(&target)?
        .set_modified(modified)?;
    if replace {
        fs::rename(target, &page)?;
    }
    if read_only {
        fs::set_permissions(&page, fs::Permissions::from_mode(0o444))?;
    }
    let after = fs::metadata(&page)?;
    assert_eq!(before.modified()?, after.modified()?);
    // A coarse clock may leave an in-place edit with no observable change.
    if !replace && before.ctime() == after.ctime() && before.ctime_nsec() == after.ctime_nsec() {
        return Ok(());
    }
    search(&sandbox, &["fox"], &[])?;
    search(&sandbox, &["sparrow"], &["ice.md"])?;
    Ok(())
}

/// Checks that a decode failure preserves an old hit but a direct scan skips the bad page.
#[test]
fn an_unreadable_page_keeps_its_last_searchable_text_until_repaired() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page = sandbox.work().join("ice.md");
    fs::write(&page, "An  Arctic\tseal.\n")?;
    search(&sandbox, &["seal"], &["ice.md"])?;
    fs::write(&page, b"seal\xff")?;
    let warning = "warning: Skipping ice.md: unreadable, or not valid UTF-8\n";
    let output = sandbox.run(&["search", "seal"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stderr, warning);
    assert_eq!(
        output.stdout,
        "  0.000  ice.md\n         An Arctic >>seal<<.\n"
    );
    let direct = sandbox.run(&["match", "seal"])?;
    assert_eq!(direct.status.code(), Some(1), "{direct}");
    assert_eq!(direct.stdout, "");
    assert_eq!(direct.stderr, format!("{warning}No matches found.\n"));

    fs::write(&page, "Walrus.\n")?;
    search(&sandbox, &["seal"], &[])?;
    search(&sandbox, &["walrus"], &["ice.md"])?;
    Ok(())
}

/// Checks that invalid inputs fail before indexing, except for syntax checked by SQLite.
#[test]
fn invalid_queries_report_the_first_error_and_keep_refresh_warnings() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(root.join("bad.md"), [0xff])?;
    for (args, reason) in [
        (
            &["search", "x", "--prefix", "--raw", "--limit", "0"][..],
            "--prefix and --raw are mutually exclusive",
        ),
        (&["search", "x", "--limit", "0"], "--limit must be >= 1"),
        (&["search", " \t"], "Please provide a non-empty query"),
        (
            &["search", " \t", "--raw"],
            "Please provide a non-empty query",
        ),
        (
            &["search", "x", "missing"],
            "Wiki folder not found: 'missing'",
        ),
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert!(
            output.stdout.is_empty() && output.stderr.contains(reason),
            "{output}"
        );
        assert!(!root.join(".wiki/cache").try_exists()?);
    }
    let raw = sandbox.run(&["search", "walrus OR", "--raw", "--json"])?;
    assert_eq!(raw.status.code(), Some(2), "{raw}");
    assert!(raw.stdout.is_empty());
    assert!(raw.stderr.starts_with("warning: Skipping bad.md: unreadable, or not valid UTF-8\nerror: Invalid FTS5 query 'walrus OR'"), "{raw}");
    let invalid = sandbox.run(&["search", "\"bad\ncolumn\x1b\":walrus", "--raw"])?;
    assert_eq!(invalid.status.code(), Some(2), "{invalid}");
    assert!(invalid.stderr.contains("no such column"), "{invalid}");
    assert_eq!(invalid.stderr.lines().count(), 1, "{invalid}");
    assert!(!invalid.stderr.contains('\x1b'));
    Ok(())
}

/// Checks that two cold searches return every page across batches, even under a small file limit.
#[test]
fn concurrent_searches_publish_one_complete_index() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let paths: Vec<_> = (0..300).map(|i| format!("p{i:03}.md")).collect();
    for path in &paths {
        fs::write(sandbox.work().join(path), "walrus\n")?;
    }
    let mut limited = sandbox
        .shell("ulimit -S -n 20 && WIKI_THREADS=256 exec \"$0\" search walrus --limit 500 --json");
    let mut ordinary = sandbox.command(&["search", "walrus", "--limit", "500", "--json"]);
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
        let hits = results(&output.stdout)?;
        let actual: Vec<_> = hits
            .iter()
            .map(|hit| hit["path"].as_str().expect("path"))
            .collect();
        assert_eq!(actual, paths);
    }
    let first: Vec<_> = paths.iter().take(10).map(String::as_str).collect();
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
    let link = cache.join(format!("search.v2.db{suffix}"));
    let outside = sandbox.home().join("draft");
    fs::write(&outside, "a draft at the cache path")?;
    if hard {
        fs::hard_link(&outside, &link)?;
    } else {
        unix::fs::symlink(&outside, &link)?;
    }
    let original = fs::symlink_metadata(&link)?;
    let output = sandbox.run(&["search", "seal"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert!(
        output
            .stderr
            .contains("Refusing to modify a linked search database or journal"),
        "{output}"
    );
    assert_eq!(fs::symlink_metadata(&link)?.ino(), original.ino());
    assert_eq!(fs::read(&link)?, b"a draft at the cache path");
    assert_eq!(fs::read(&outside)?, b"a draft at the cache path");
    assert_eq!(fs::read_dir(cache)?.count(), 1);
    Ok(())
}

/// Checks that SQLite never opens or removes a FIFO at the rollback journal path.
#[test_case(false; "empty index")]
#[test_case(true; "populated index")]
fn a_fifo_at_the_rollback_journal_is_refused(warm: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let cache = sandbox.work().join(".wiki/cache");
    fs::write(sandbox.work().join("a.md"), "walrus\n")?;
    if warm {
        search(&sandbox, &["walrus"], &["a.md"])?;
    } else {
        fs::create_dir(&cache)?;
        fs::write(cache.join("search.v2.db"), b"")?;
    }
    let journal = cache.join("search.v2.db-journal");
    let made = Command::new("mkfifo").arg(&journal).status()?;
    anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
    let mut command = sandbox.command(&["search", "walrus"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = Spawned::new(command)?.finish()?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8(output.stderr)?.contains("search.v2.db-journal: not a regular file"));
    assert!(fs::symlink_metadata(journal)?.file_type().is_fifo());
    Ok(())
}

/// Checks that search accepts a modification time beyond signed 64-bit nanoseconds.
#[cfg(target_os = "linux")]
#[test]
fn a_page_modified_after_2262_is_searchable() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let path = sandbox.work().join("future.md");
    fs::write(&path, "walrus\n")?;
    let page = fs::File::options().write(true).open(path)?;
    let late = SystemTime::UNIX_EPOCH + Duration::from_secs(10_413_792_000);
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
    let report = document(
        &sandbox,
        &[
            "search",
            "the",
            "--show-meta",
            "--candidates",
            "2",
            "--limit",
            "1",
        ],
    )?;
    assert_eq!(report["summary"]["candidates"], 2);
    assert_eq!(paths(&report), ["log.md"]);
    assert_eq!(report["results"][0]["meta"]["title"], "Harbor");
    Ok(())
}
