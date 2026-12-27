//! The tree, its size, and the counts shown while an index drifts from disk.

use std::fs;
use std::os::unix;
use std::process::Command;
use std::time::Duration;
use std::time::SystemTime;

use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::wiki;

/// The parent has its own order and descriptions. Only the counts see the unlinked page.
fn drifting_wiki() -> TestResult<Sandbox> {
    wiki(&[
        (
            "_index.md",
            "# work\n\n[[z|z]]: Gone.\n[[notes/_index|notes/]]: Field notes.\n[[loose/_index|loose/]]: ...\n***\n",
        ),
        (
            "notes/_index.md",
            "---\nname: notes\ndesc: From the child.\n---\n\n# notes\n[[_index|..]]\n\
             [[notes/p|[docs] p]]: Cached résumé.\n[[notes/raw.txt|[raw] raw.txt]]: ...\n***\n",
        ),
        (
            "notes/p.md",
            "---\ndesc: Changed.\n---\n\n# p\n\nTwo words.\n",
        ),
        ("notes/raw.txt", "text attachment\n"),
        ("notes/unlinked.md", "one\n"),
        ("loose/hidden.md", "no index\n"),
    ])
}

/// Checks whole words, decimal rounding and promotion to a larger unit.
#[test]
fn map_rounds_counts_once_at_the_displayed_scale() -> TestResult {
    let sandbox = wiki(&[(
        "_index.md",
        "# work\n\n[[short|Short]]\n[[draft|Draft]]\n[[book|Book]]\n***\n",
    )])?;
    for (file, words) in [("short", 999), ("draft", 1_250), ("book", 999_950)] {
        fs::write(
            sandbox.work().join(format!("{file}.md")),
            "x ".repeat(words),
        )?;
    }
    let output = sandbox.run(&["map", "--no-desc"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "Short (999)\nDraft (1.3k)\nBook (1.0m)\n");
    Ok(())
}

/// Checks both streams of a map without word counts.
fn check_map(sandbox: &Sandbox, args: &[&str], text: &str, warnings: &str) -> TestResult {
    let mut command = sandbox.command(&["map", "--no-words"]);
    command.args(args);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{args:?}: {output}");
    assert_eq!(output.stdout, text, "{args:?}");
    assert_eq!(output.stderr, warnings, "{args:?}");
    Ok(())
}

/// Checks that filters preserve the parent index's labels, descriptions and order.
#[test_case(&[], "z (broken): Gone.\nnotes/: Field notes.\n  [docs] p: Cached résumé.\n  [raw] raw.txt\nloose/ (unindexed)\n"; "parent order and descriptions")]
#[test_case(&["--depth", "0", "--category", "docs"], "notes/: Field notes.\n"; "child matches below the depth limit")]
#[test_case(&["--markdown", "--category", "raw,docs"], "notes/: Field notes.\n  [docs] p: Cached résumé.\n"; "only matching Markdown pages")]
#[test_case(&["--markdown", "--no-markdown", "--category", "raw,docs", "--no-desc"], "notes/\n  [raw] raw.txt\n"; "last filter wins")]
#[test_case(&["--category", ""], "z (broken): Gone.\nnotes/: Field notes.\nloose/ (unindexed)\n"; "uncategorized rows")]
#[test_case(&["notes", "--category", "docs", "--desc-limit", "10"], "[docs] p: Cached ...\n"; "scoped tree and clipped description")]
#[test_case(&["notes", "--category", "docs", "--desc-limit", "10", "--stat"], "1 line, 20 chars, 4 words\n"; "size after clipping")]
fn filters_follow_the_index(args: &[&str], expected: &str) -> TestResult {
    let sandbox = drifting_wiki()?;
    check_map(&sandbox, args, expected, "")?;
    assert!(!sandbox.work().join(".wiki/cache").try_exists()?);
    Ok(())
}

/// Checks that a line break in the truncation mark counts as part of the displayed tree.
#[test_case("\r", "2 lines, 7 chars, 3 words\n"; "CR before the row separator")]
#[test_case("\u{2028}", "3 lines, 7 chars, 3 words\n"; "Unicode line break")]
#[test_case("\r\n", "3 lines, 8 chars, 3 words\n"; "embedded CRLF")]
fn stats_count_the_rendered_line_breaks(mark: &str, summary: &str) -> TestResult {
    let settings = json!({
        "map": {"ellipsis": mark, "desc_limit": 1 + mark.chars().count()}
    });
    let sandbox = wiki(&[
        (".wiki/settings.json", &settings.to_string()),
        ("_index.md", "[[a|a]]: élan\n[[b|b]]\n***\n"),
        ("a.md", ""),
        ("b.md", ""),
    ])?;
    check_map(&sandbox, &[], &format!("a: é{mark}\nb\n"), "")?;
    check_map(&sandbox, &["--stat"], summary, "")
}

/// Checks that repeated folder rows keep their labels but expand and warn only once.
#[test_case(&[], "first/\n  [docs] p\nalso/\n"; "tree")]
#[test_case(&["--category", "docs"], "first/\n  [docs] p\nalso/\n"; "matching descendant")]
#[test_case(&["--category", "docs", "--stat"], "3 lines, 23 chars, 4 words\n"; "size")]
#[test_case(&["--category", "none"], "No entries match.\n"; "hidden folder")]
#[test_case(&["--category", "none", "--stat"], "0 lines, 0 chars, 0 words\n"; "hidden size")]
fn a_repeated_folder_is_expanded_once(args: &[&str], expected: &str) -> TestResult {
    let sandbox = wiki(&[
        (
            "_index.md",
            "[[notes/_index|first/]]\n[[notes/_index|also/]]\n***\n",
        ),
        ("notes/_index.md", "[[notes/p|[docs] p]]\n"),
        ("notes/p.md", ""),
    ])?;
    check_map(
        &sandbox,
        args,
        expected,
        "warning: notes/_index.md is missing its *** delimiter; run `wiki update`\n",
    )
}

/// Checks that an alias retained by update leads to the folder left after exact matches.
#[test]
fn a_unicode_alias_and_an_exact_link_reach_distinct_subtrees() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::create_dir(root.join("Å"))?;
    if root.join("A\u{30a}").try_exists()? {
        // A normalizing volume can hold only one spelling.
        return Ok(());
    }
    fs::create_dir(root.join("A\u{30a}"))?;
    for path in ["Å/alpha.md", "A\u{30a}/bravo.md"] {
        fs::write(root.join(path), "---\ncategory: docs\n---\n\nText.\n")?;
    }
    fs::write(
        root.join("_index.md"),
        "# work\n\n[[Å/_index|alias/]]\n[[Å/_index|exact/]]\n***\n",
    )?;
    let updated = sandbox.run(&["update"])?;
    assert!(updated.status.success(), "{updated}");
    assert!(fs::read_to_string(root.join("_index.md"))?.contains("[[Å/_index|"));

    let expected = "alias/\n  [docs] bravo\nexact/\n  [docs] alpha\n";
    check_map(&sandbox, &["--no-desc"], expected, "")?;
    check_map(&sandbox, &["--no-desc", "--category", "docs"], expected, "")
}

/// Checks that counts include every Markdown body and stay current even if the cache cannot be saved.
#[test]
fn subtree_counts_include_unlinked_pages_and_survive_a_broken_cache() -> TestResult {
    let sandbox = drifting_wiki()?;
    let root = sandbox.work();
    let cache = root.join(".wiki/cache");
    fs::create_dir(&cache)?;
    let unrelated = cache.join("word_counts.json");
    fs::write(&unrelated, r#"{"notes/p.md": 99}"#)?;
    let counts = cache.join("counts.json");
    let unlinked = root.join("notes/unlinked.md");
    let start = SystemTime::UNIX_EPOCH;
    let page = fs::File::options().write(true).open(&unlinked)?;
    page.set_modified(start)?;
    let check = |total: u32| -> TestResult<String> {
        let output = sandbox.run(&["map", "--no-desc"])?;
        assert!(output.status.success(), "{output}");
        assert_eq!(
            output.stdout,
            format!(
                "z (broken)\nnotes/ (11/{total})\n  [docs] p (4)\n  [raw] raw.txt (0)\nloose/ (unindexed)\n"
            )
        );
        Ok(output.stdout)
    };
    // The index contributes the two heading words, one parent link, seven
    // words in the child rows and the delimiter. The two pages add 4 and 1.
    check(16)?;
    assert_eq!(fs::read(cache.join(".gitignore"))?, b"*\n");
    assert!(counts.is_file());

    let later = start + Duration::from_secs(1);
    fs::write(&unlinked, "a b\n")?;
    page.set_modified(later)?;
    check(17)?;

    // A failed cache write must leave the last complete file in place.
    let previous = fs::read(&counts)?;
    fs::write(&unlinked, "a b c\n")?;
    page.set_modified(later)?;
    let limited = sandbox
        .shell("ulimit -f 0 && exec \"$0\" map --no-desc")
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .output()?;
    assert!(limited.status.success(), "{limited:?}");
    assert_eq!(fs::read(&counts)?, previous);
    let retried = check(18)?;
    assert_eq!(limited.stdout, retried.as_bytes());

    let current = fs::read(&counts)?;
    let stale = json!({"notes/unlinked.md": {
        "mtime": later.duration_since(SystemTime::UNIX_EPOCH)?.as_secs(),
        "size": page.metadata()?.len(),
        "words": 1,
    }});
    for broken in [b"{".as_slice(), b"\xff", &serde_json::to_vec(&stale)?] {
        fs::write(&counts, broken)?;
        check(18)?;
        assert_eq!(fs::read(&counts)?, current);
    }
    fs::remove_file(&counts)?;
    fs::create_dir(&counts)?;
    fs::write(counts.join("keep"), "sentinel")?;
    check(18)?;
    assert_eq!(fs::read(counts.join("keep"))?, b"sentinel");
    assert_eq!(fs::read_dir(&cache)?.count(), 3);
    assert_eq!(fs::read(unrelated)?, br#"{"notes/p.md": 99}"#);
    Ok(())
}

/// Checks that a missing delimiter warns from the child up and never masquerades as an empty tree.
#[test]
fn empty_filtered_and_damaged_indexes_have_distinct_messages() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    check_map(&sandbox, &[], "Wiki is empty.\n", "")?;
    check_map(&sandbox, &["--category", "none"], "No entries match.\n", "")?;
    fs::create_dir(root.join("notes"))?;
    fs::write(
        root.join("_index.md"),
        "# work\n\n[[notes/_index|notes/]]\n",
    )?;
    fs::write(root.join("notes/_index.md"), "# notes\n\n[[notes/p|p]]\n")?;
    fs::write(root.join("notes/p.md"), "text\n")?;
    let child = "warning: notes/_index.md is missing its *** delimiter; run `wiki update`\n";
    let parent = "warning: _index.md is missing its *** delimiter; run `wiki update`\n";
    check_map(&sandbox, &[], "notes/\n  p\n", &format!("{child}{parent}"))?;
    check_map(&sandbox, &["notes", "--no-markdown"], "", child)
}

/// Checks that every repeated option parses and the final values are validated before root discovery.
#[test_case(&["--path", "", "--depth=-1"], "--path must not be empty"; "empty path first")]
#[test_case(&["--desc-limit", "-2", "--depth", "1", "--depth=-1"], "--depth must be >= 0"; "last depth before limit")]
#[test_case(&["--desc-limit", "1", "--desc-limit", "-2"], "--desc-limit must be >= -1"; "last limit")]
#[test_case(&["--depth", "x", "--depth", "1"], "invalid value 'x' for '--depth"; "invalid first value")]
#[test_case(&["--depth", "1", "--depth", "x"], "invalid value 'x' for '--depth"; "invalid last value")]
fn invalid_options_fail_before_discovery(args: &[&str], reason: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["map"]);
    command.args(args);
    sandbox.assert_refused(command, &[reason])
}

/// Checks that an unreadable scope ends the command before it asks Git for ignore rules.
#[test_case(&[]; "plain")]
#[test_case(&["--category", "x"]; "filtered")]
fn an_index_decode_error_precedes_listing(args: &[&str]) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    fs::write(sandbox.work().join("_index.md"), b"# caf\xe9\n***\n")?;
    fs::write(sandbox.work().join("page.md"), "text\n")?;
    let mut command = sandbox.command(&["map", "--no-words"]);
    command.args(args).env("PATH", "/nonexistent");
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(
        output.stderr,
        "error: _index.md: not valid UTF-8 at byte 5; re-save the file as UTF-8\n"
    );
    Ok(())
}

/// Checks that a nested invalid index fails both as the scope and during descent.
#[test_case(None, "not a regular file"; "FIFO")]
#[test_case(Some("gone"), "a broken link"; "dangling link")]
#[test_case(Some("p.md"), "a symlink"; "link to a page")]
fn an_invalid_child_index_is_refused(target: Option<&str>, reason: &str) -> TestResult {
    let sandbox = drifting_wiki()?;
    let index = sandbox.work().join("notes/_index.md");
    fs::remove_file(&index)?;
    if let Some(target) = target {
        unix::fs::symlink(target, index)?;
    } else {
        let made = Command::new("mkfifo").arg(index).status()?;
        anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
    }
    let error = format!("error: Cannot read notes/_index.md ({reason}).\n");
    for args in [&[][..], &["notes"], &["--depth", "0", "--category", "docs"]] {
        let mut command = sandbox.command(&["map", "--no-words"]);
        command.args(args);
        sandbox.assert_refused(command, &[&error])?;
    }
    Ok(())
}

/// Checks that a directory in place of the root index leaves the wiki unindexed.
#[test_case(false; "directory")]
#[test_case(true; "link to directory")]
fn a_directory_at_the_root_index_is_unindexed(link: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let index = sandbox.work().join("_index.md");
    fs::remove_file(&index)?;
    if link {
        unix::fs::symlink(".", index)?;
    } else {
        fs::create_dir(index)?;
    }
    check_map(
        &sandbox,
        &[],
        "work/ (unindexed)\n",
        "warning: [ROOT]/work: wiki root is missing its _index.md; restore it from git or run `wiki update` to rebuild it\n",
    )
}

/// Checks that a FIFO in place of an index fails promptly even with counting disabled.
#[test]
fn a_fifo_at_the_root_index_is_refused() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let index = sandbox.work().join("_index.md");
    fs::remove_file(&index)?;
    let made = Command::new("mkfifo").arg(index).status()?;
    anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
    sandbox.assert_refused(
        sandbox.command(&["map", "--no-words"]),
        &["warning: [ROOT]/work: wiki root is missing its _index.md; restore it from git or run `wiki update` to rebuild it\n\
           error: Cannot read _index.md (not a regular file).\n"],
    )
}
