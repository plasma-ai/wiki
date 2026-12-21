//! The tree, its size, and the counts shown while an index drifts from disk.

use std::fs;
use std::os::unix;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
use std::time::SystemTime;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::spawned::Spawned;

/// The parent has its own order and descriptions. Only the counts see the unlinked page.
fn drifting_wiki() -> TestResult<Sandbox> {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::create_dir(root.join("notes"))?;
    fs::create_dir(root.join("loose"))?;
    fs::write(
        root.join("_index.md"),
        "# work\n\n[[z|z]]: Gone.\n[[notes/_index|notes/]]: Field notes.\n[[loose/_index|loose/]]: ...\n***\n",
    )?;
    fs::write(
        root.join("notes/_index.md"),
        "---\nname: notes\ndesc: From the child.\n---\n\n# notes\n[[_index|..]]\n\
        [[notes/p|[docs] p]]: Cached résumé.\n[[notes/raw.txt|[raw] raw.txt]]: ...\n***\n",
    )?;
    fs::write(
        root.join("notes/p.md"),
        "---\ndesc: Changed.\n---\n\n# p\n\nTwo words.\n",
    )?;
    fs::write(root.join("notes/raw.txt"), "text attachment\n")?;
    fs::write(root.join("notes/unlinked.md"), "one\n")?;
    fs::write(root.join("loose/hidden.md"), "no index\n")?;
    Ok(sandbox)
}

/// Checks that the tree follows parent rows and the summary counts just the visible text.
#[test_case(&[], "z (broken): Gone.\nnotes/: Field notes.\n  [docs] p: Cached résumé.\n  [raw] raw.txt\nloose/ (unindexed)"; "parent order and descriptions")]
#[test_case(&["--depth", "0", "--category", "docs"], "notes/: Field notes."; "child matches below the depth limit")]
#[test_case(&["--markdown", "--category", "raw,docs"], "notes/: Field notes.\n  [docs] p: Cached résumé."; "only matching Markdown pages")]
#[test_case(&["--markdown", "--no-markdown", "--category", "raw,docs", "--no-desc"], "notes/\n  [raw] raw.txt"; "last filter wins")]
#[test_case(&["--category", ""], "z (broken): Gone.\nnotes/: Field notes.\nloose/ (unindexed)"; "uncategorized rows")]
#[test_case(&["notes", "--category", "docs", "--desc-limit", "10"], "[docs] p: Cached ..."; "scoped tree and clipped description")]
fn filters_and_stats_use_the_same_index_rows(args: &[&str], expected: &str) -> TestResult {
    let sandbox = drifting_wiki()?;
    let mut command = sandbox.command(&["map", "--no-words"]);
    command.args(args);
    let tree = sandbox.observe(command)?;
    assert!(tree.status.success(), "{tree}");
    assert_eq!(tree.stdout, format!("{expected}\n"));
    assert_eq!(tree.stderr, "");

    let mut command = sandbox.command(&["map", "--no-words", "--stat"]);
    command.args(args);
    let stats = sandbox.observe(command)?;
    assert!(stats.status.success(), "{stats}");
    let lines = expected.lines().count();
    let unit = if lines == 1 { "line" } else { "lines" };
    let chars = expected.chars().count();
    let words = expected.split_whitespace().count();
    assert_eq!(
        stats.stdout,
        format!("{lines} {unit}, {chars} chars, {words} words\n")
    );
    assert_eq!(stats.stderr, "");
    assert!(!sandbox.work().join(".wiki/cache").try_exists()?);
    Ok(())
}

/// Checks that repeated folder rows keep their labels but expand and warn only once.
#[test_case(&[], "first/\n  [docs] p\nalso/", "3 lines, 23 chars, 4 words"; "tree")]
#[test_case(&["--category", "docs"], "first/\n  [docs] p\nalso/", "3 lines, 23 chars, 4 words"; "matching descendant")]
#[test_case(&["--category", "none"], "No entries match.", "0 lines, 0 chars, 0 words"; "hidden folder")]
fn a_repeated_folder_is_expanded_once(args: &[&str], tree: &str, summary: &str) -> TestResult {
    let sandbox = drifting_wiki()?;
    let root = sandbox.work();
    fs::write(
        root.join("_index.md"),
        "[[notes/_index|first/]]\n[[notes/_index|also/]]\n***\n",
    )?;
    fs::write(root.join("notes/_index.md"), "[[notes/p|[docs] p]]\n")?;
    for (option, expected) in [(&[][..], tree), (&["--stat"][..], summary)] {
        let mut command = sandbox.command(&["map", "--no-words"]);
        command.args(args).args(option);
        let output = sandbox.observe(command)?;
        assert!(output.status.success(), "{output}");
        assert_eq!(output.stdout, format!("{expected}\n"));
        assert_eq!(
            output.stderr,
            "warning: notes/_index.md is missing its *** delimiter; run `wiki update`\n"
        );
    }
    Ok(())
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

    for filter in [&[][..], &["--category", "docs"][..]] {
        let mut command = sandbox.command(&["map", "--no-words", "--no-desc"]);
        command.args(filter);
        let tree = sandbox.observe(command)?;
        assert!(tree.status.success(), "{tree}");
        assert_eq!(
            tree.stdout,
            "alias/\n  [docs] bravo\nexact/\n  [docs] alpha\n"
        );
        assert_eq!(tree.stderr, "");

        let mut command = sandbox.command(&["map", "--no-words", "--no-desc", "--stat"]);
        command.args(filter);
        let stats = sandbox.observe(command)?;
        assert!(stats.status.success(), "{stats}");
        assert_eq!(stats.stdout, "4 lines, 43 chars, 6 words\n");
        assert_eq!(stats.stderr, "");
    }
    Ok(())
}

/// Checks that counts include every Markdown body and stay current even if the cache cannot be saved.
#[test]
fn subtree_counts_include_unlinked_pages_and_survive_a_broken_cache() -> TestResult {
    let sandbox = drifting_wiki()?;
    let root = sandbox.work();
    let cache = root.join(".wiki/cache");
    fs::create_dir(&cache)?;
    let legacy = cache.join("word_counts.json");
    fs::write(&legacy, r#"{"notes/p.md": 99}"#)?;
    let counts = cache.join("word_counts.v2.json");
    let unlinked = root.join("notes/unlinked.md");
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let page = fs::File::options().write(true).open(&unlinked)?;
    page.set_modified(start)?;
    let check = |total: u32| -> TestResult {
        let output = sandbox.run(&["map", "--no-desc"])?;
        assert!(output.status.success(), "{output}");
        assert_eq!(
            output.stdout,
            format!(
                "z (broken)\nnotes/ (11/{total})\n  [docs] p (4)\n  [raw] raw.txt (0)\nloose/ (unindexed)\n"
            )
        );
        Ok(())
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
    fs::write(&unlinked, "a b c\n")?;
    page.set_modified(later)?;
    check(18)?;

    fs::write(&counts, "{")?;
    check(18)?;
    assert!(fs::metadata(&counts)?.len() > 1);
    fs::remove_file(&counts)?;
    fs::create_dir(&counts)?;
    fs::write(counts.join("keep"), "sentinel")?;
    check(18)?;
    assert_eq!(fs::read(counts.join("keep"))?, b"sentinel");
    assert_eq!(fs::read_dir(&cache)?.count(), 3);
    assert_eq!(fs::read(legacy)?, br#"{"notes/p.md": 99}"#);
    Ok(())
}

/// Checks that a missing delimiter warns from the child up and never masquerades as an empty tree.
#[test]
fn empty_filtered_and_damaged_indexes_have_distinct_messages() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let check = |args: &[&str], text: &str, warnings: &str| -> TestResult {
        let mut command = sandbox.command(&["map", "--no-words"]);
        command.args(args);
        let output = sandbox.observe(command)?;
        assert!(output.status.success(), "{output}");
        assert_eq!(output.stdout, text, "{args:?}");
        assert_eq!(output.stderr, warnings, "{args:?}");
        Ok(())
    };
    check(&[], "Wiki is empty.\n", "")?;
    check(&["--category", "none"], "No entries match.\n", "")?;
    fs::create_dir(root.join("notes"))?;
    fs::write(
        root.join("_index.md"),
        "# work\n\n[[notes/_index|notes/]]\n",
    )?;
    fs::write(root.join("notes/_index.md"), "# notes\n\n[[notes/p|p]]\n")?;
    fs::write(root.join("notes/p.md"), "text\n")?;
    let child = "warning: notes/_index.md is missing its *** delimiter; run `wiki update`\n";
    let parent = "warning: _index.md is missing its *** delimiter; run `wiki update`\n";
    check(&[], "notes/\n  p\n", &format!("{child}{parent}"))?;
    check(&["notes", "--no-markdown"], "", child)?;
    Ok(())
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
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert!(
        output.stderr.starts_with("error: ") && output.stderr.contains(reason),
        "{output}"
    );
    Ok(())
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
#[test_case(false, "not a regular file"; "FIFO")]
#[test_case(true, "a broken link"; "dangling link")]
fn an_invalid_child_index_is_refused(link: bool, reason: &str) -> TestResult {
    let sandbox = drifting_wiki()?;
    let index = sandbox.work().join("notes/_index.md");
    fs::remove_file(&index)?;
    if link {
        unix::fs::symlink("gone", index)?;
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
    let output = sandbox.run(&["map", "--no-words"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "work/ (unindexed)\n");
    assert_eq!(
        output.stderr,
        "warning: [ROOT]/work: wiki root is missing its _index.md; restore it from git or run `wiki update` to rebuild it\n"
    );
    Ok(())
}

/// Checks that a FIFO in place of an index fails promptly even with counting disabled.
#[test]
fn a_fifo_at_the_root_index_is_refused() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let index = sandbox.work().join("_index.md");
    fs::remove_file(&index)?;
    let made = Command::new("mkfifo").arg(index).status()?;
    anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
    let mut command = sandbox.command(&["map", "--no-words"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = Spawned::new(command)?.finish()?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr)?;
    assert!(
        stderr.starts_with("warning: ") && stderr.contains("missing its _index.md"),
        "{stderr}"
    );
    assert!(
        stderr.ends_with("error: Cannot read _index.md (not a regular file).\n"),
        "{stderr}"
    );
    Ok(())
}
