//! The paths, lines and diagnostics a script receives from match.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Stdio;
use std::thread;
use std::time::Instant;
use std::time::SystemTime;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;
use crate::support::spawned::Spawned;

/// Checks that body hits use physical lines and a decoded field hit prints its original spelling.
#[test]
fn paths_and_numbered_hits_distinguish_the_body_from_fields() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page = "---\r\ntitle: Alpha\u{2028}Beta\r\ndesc: \"\\u004eeedle field\"\r\n---\r\n\
                Needle  café  \rSecond NEEDLE";
    fs::write(sandbox.work().join("app.config.md"), page)?;
    for (args, expected) in [
        (&["needle", "-i"][..], "app.config.md\n"),
        (
            &["needle", "-i", "--lines"],
            "app.config.md:5: Needle  café  \napp.config.md:6: Second NEEDLE\n",
        ),
        (
            &["needle", "-i", "--lineno"],
            "app.config.md:5\napp.config.md:6\n",
        ),
        (
            &["^Needle field$", "--field", "title , desc ", "--lines"],
            "app.config.md:3: desc: \"\\u004eeedle field\"\n",
        ),
    ] {
        let output = sandbox.run(&[&["match"][..], args].concat())?;
        assert!(output.status.success(), "{args:?}: {output}");
        assert_eq!(output.stdout, expected, "{args:?}");
        assert_eq!(output.stderr, "", "{args:?}");
    }
    for args in [
        &["Alpha"][..],
        &["Needle", "-f", ""],
        &["Alpha|Second", "-f", "desc"],
    ] {
        let output = sandbox.run(&[&["match"][..], args].concat())?;
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output}");
        assert_eq!(output.stdout, "");
        assert_eq!(output.stderr, "No matches found.\n");
    }
    Ok(())
}

/// Checks that a newline separates matches and a final newline opens no extra line.
#[test]
fn paths_and_line_numbers_agree_on_blank_lines_boundaries_and_lookarounds() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("split.md"), "a\nb\n\ncafé\n")?;
    fs::write(sandbox.work().join("same.md"), "a b\nend\n")?;
    for (pattern, paths, numbered) in [
        ("^$", "split.md\n", "split.md:3\n"),
        (r"a\sb", "same.md\n", "same.md:1\n"),
        (
            r"\b\w+$",
            "same.md\nsplit.md\n",
            "same.md:1\nsame.md:2\nsplit.md:1\nsplit.md:2\nsplit.md:4\n",
        ),
        (r"(?<=af)é$", "split.md\n", "split.md:4\n"),
    ] {
        let output = sandbox.run(&["match", pattern])?;
        assert!(output.status.success(), "{pattern}: {output}");
        assert_eq!(output.stdout, paths, "{pattern}");
        let lines = sandbox.run(&["match", pattern, "--lineno"])?;
        assert!(lines.status.success(), "{pattern}: {lines}");
        assert_eq!(lines.stdout, numbered, "{pattern}");
    }
    Ok(())
}

/// Checks that a scoped match includes the index and --all adds readable attachments.
#[test]
fn a_scoped_search_orders_files_and_warns_only_for_bad_pages() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let notes = sandbox.work().join("notes");
    fs::create_dir_all(notes.join("sub"))?;
    fs::write(sandbox.work().join("outside.md"), "hit")?;
    fs::write(notes.join("_index.md"), "# Notes\n[[sub/page|hit]]\n***\n")?;
    fs::write(notes.join("bad.md"), b"hit\xff")?;
    fs::write(notes.join("data.txt"), "---\r\ndesc: hit\r---\n")?;
    fs::write(notes.join("image.bin"), b"hit\xff")?;
    fs::write(notes.join("sub/page.md"), "hit one\nhit two")?;

    let warning = "warning: Skipping notes/bad.md: unreadable, or not valid UTF-8\n";
    let paths = sandbox.run(&["match", "hit", "notes"])?;
    assert!(paths.status.success(), "{paths}");
    assert_eq!(paths.stdout, "notes/_index.md\nnotes/sub/page.md\n");
    assert_eq!(paths.stderr, warning);
    let lines = sandbox.run(&["match", "hit", "notes", "--all", "--lines"])?;
    assert!(lines.status.success(), "{lines}");
    assert_eq!(
        lines.stdout,
        "notes/_index.md:2: [[sub/page|hit]]\n\
        notes/data.txt:2: desc: hit\n\
        notes/sub/page.md:1: hit one\n\
        notes/sub/page.md:2: hit two\n"
    );
    assert_eq!(lines.stderr, warning);
    let fields = sandbox.run(&["match", "hit", "notes", "-a", "-f", "desc"])?;
    assert_eq!(fields.status.code(), Some(1), "{fields}");
    assert_eq!(fields.stdout, "");
    assert_eq!(fields.stderr, format!("{warning}No matches found.\n"));

    let page = sandbox.run(&["match", "hit", "notes/sub/page"])?;
    assert_eq!(page.status.code(), Some(2), "{page}");
    assert_eq!(page.stdout, "");
    assert!(
        page.stderr
            .contains("Wiki folder not found: 'notes/sub/page'")
            && page.stderr.contains("did you mean notes/sub?"),
        "{page}"
    );
    Ok(())
}

/// Checks that quiet suppresses ordered hints and keeps the syntax error.
#[test]
fn regex_hints_precede_the_error_and_do_not_change_the_answer() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("page.md"), "[a\n")?;
    let valid = sandbox.run(&["match", "[[][a&&b]"])?;
    assert!(valid.status.success(), "{valid}");
    assert_eq!(valid.stdout, "page.md\n");
    let hints: Vec<_> = valid.stderr.lines().collect();
    assert_eq!(hints.len(), 2, "{valid}");
    assert!(
        hints[0].starts_with("hint: ") && hints[0].contains(r"\[\["),
        "{valid}"
    );
    assert!(
        hints[1].starts_with("hint: ") && hints[1].contains("set operation"),
        "{valid}"
    );

    let bad = "[[][a&&b](";
    let error =
        "error: Invalid regex '[[][a&&b](': missing ), unterminated subpattern at position 9\n";
    for (args, message) in [
        (&["match", bad][..], format!("{}{error}", valid.stderr)),
        (&["match", bad, "-q"], error.to_owned()),
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert_eq!(output.stdout, "");
        assert_eq!(output.stderr, message);
    }

    fs::write(sandbox.work().join(".wiki/settings.json"), r#"{"map": []}"#)?;
    let settings = sandbox.run(&["match", bad])?;
    assert_eq!(settings.status.code(), Some(2), "{settings}");
    assert_eq!(
        settings.stderr,
        format!(
            "{}error: The map block must be a JSON object in .wiki/settings.json.\n",
            valid.stderr
        )
    );
    Ok(())
}

/// Checks that a refused pattern has one safe diagnostic, even when it could also earn a hint.
#[test]
fn unsupported_regexes_oversized_counts_and_unsafe_ranges_are_one_line_errors() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("pair.md"), "[aa\n")?;
    let pair = r"[[](a)\1";
    let count = format!("[[]a{{{}}}", "9".repeat(5_000));
    let found = sandbox.run(&["match", pair, "--quiet"])?;
    assert!(found.status.success(), "{found}");
    assert_eq!(found.stdout, "pair.md\n");
    assert_eq!(found.stderr, "");
    for (pattern, reason) in [
        (pair, "unsupported construct: backreference under flag i"),
        (count.as_str(), "value has 5000 digits"),
        ("[z-\n]", "bad character range"),
        ("[z-\x1b]", "bad character range"),
    ] {
        let output = sandbox.run(&["match", pattern, "-i"])?;
        assert_eq!(output.status.code(), Some(2), "{pattern:?}: {output}");
        assert_eq!(output.stdout, "");
        assert_eq!(output.stderr.lines().count(), 1, "{output}");
        assert!(
            output.stderr.starts_with("error: ") && output.stderr.contains(reason),
            "{output}"
        );
        assert!(!output.stderr.contains('\x1b'));
    }
    Ok(())
}

/// Checks that conflicting output modes fail before the pattern or wiki is examined.
#[test]
fn conflicting_line_formats_are_a_usage_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = sandbox.run(&["match", "(", "--lines", "--lineno", "--path", "missing"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert!(
        output
            .stderr
            .contains("--lines and --lineno are mutually exclusive"),
        "{output}"
    );
    Ok(())
}

/// Checks that a non-UTF-8 pattern or name is a usage error before any command runs.
#[test]
fn invalid_argument_bytes_are_refused_before_discovery() -> TestResult {
    let sandbox = Sandbox::new()?;
    for args in [
        &["match"][..],
        &["match", "text"],
        &["read"],
        &["map"],
        &["update", "--check"],
        &["lint"],
    ] {
        let mut command = sandbox.command(args);
        command.arg(OsStr::from_bytes(b"bad\xff"));
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert_eq!(output.stdout, "");
        assert!(
            output.stderr.starts_with("error: invalid UTF-8"),
            "{args:?}: {output}"
        );
    }
    Ok(())
}

/// Checks that a paths-only search still fails when a later line exhausts the regex engine.
#[test]
fn a_path_hit_does_not_hide_a_later_search_failure() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page = format!("b\n{}b\n", "a".repeat(1_000_001));
    fs::write(sandbox.work().join("deep.md"), page)?;
    let mut command = sandbox.command(&["match", "(?:(?=a)a)*b"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = Spawned::new(command)?.finish()?;
    let error = String::from_utf8(output.stderr)?;
    assert_eq!(output.status.code(), Some(2), "{error}");
    assert!(output.stdout.is_empty());
    assert!(
        error.starts_with("error: cannot match the regex '(?:(?=a)a)*b' against a line of deep.md"),
        "{error}"
    );
    Ok(())
}

/// Checks that a signal stops a single line's search and keeps the warnings of earlier pages.
#[test]
fn an_interrupt_stops_backtracking_inside_a_line() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    // With one worker, the first bad page has been read and the last is still pending.
    fs::write(sandbox.work().join("before.md"), b"\xff")?;
    fs::write(sandbox.work().join("unread.md"), b"\xff")?;
    let page = sandbox.work().join("slow.md");
    fs::write(&page, "a".repeat(40))?;
    // The access time tells us the search reached this page. Some volumes do not update it.
    let file = fs::File::options().write(true).open(&page)?;
    let unread = fs::FileTimes::new().set_accessed(SystemTime::UNIX_EPOCH);
    file.set_times(unread)?;
    fs::read(&page)?;
    if file.metadata()?.accessed()? == SystemTime::UNIX_EPOCH {
        return Ok(());
    }
    file.set_times(unread)?;

    // Every split of the word fails the final lookbehind.
    let mut command = sandbox.command(&["match", r"(\w+\s?)+(?<!\w)$"]);
    command.env("WIKI_THREADS", "1");
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut run = Spawned::new(command)?;
    let deadline = Instant::now() + signal::DEADLINE;
    while file.metadata()?.accessed()? == SystemTime::UNIX_EPOCH {
        anyhow::ensure!(Instant::now() < deadline, "match never read the page");
        thread::sleep(signal::POLL);
    }
    signal::send(run.child(), "INT")?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(signal::SIGINT));
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stderr)?,
        "warning: Skipping before.md: unreadable, or not valid UTF-8\n"
    );
    Ok(())
}
