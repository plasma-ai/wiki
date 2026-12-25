//! The paths, lines and diagnostics a script receives from match.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Stdio;
use std::thread;
use std::time::Instant;
use std::time::SystemTime;

use test_case::test_case;
use wiki_pytext::json::INT_MAX_STR_DIGITS;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::wiki;
use crate::support::signal;
use crate::support::spawned::Spawned;

/// Checks both streams of a successful match.
fn check_match(sandbox: &Sandbox, args: &[&str], text: &str, warnings: &str) -> TestResult {
    let mut command = sandbox.command(&["match"]);
    command.args(args);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{args:?}: {output}");
    assert_eq!(output.stdout, text, "{args:?}");
    assert_eq!(output.stderr, warnings, "{args:?}");
    Ok(())
}

/// Checks that body hits use physical lines and a decoded field hit prints its original spelling.
#[test]
fn body_and_field_hits_keep_their_source_lines() -> TestResult {
    let page = "---\r\ntitle: Alpha\u{2028}Beta\r\ndesc: \"\\u004eeedle field\"\r\n---\r\n\
                Needle  café  \rSecond NEEDLE";
    let sandbox = wiki(&[("app.config.md", page)])?;
    check_match(
        &sandbox,
        &["needle", "-i", "--lines"],
        "app.config.md:5: Needle  café  \napp.config.md:6: Second NEEDLE\n",
        "",
    )?;
    check_match(
        &sandbox,
        &["^Needle field$", "--field", "title , desc ", "--lines"],
        "app.config.md:3: desc: \"\\u004eeedle field\"\n",
        "",
    )?;
    for args in [
        &["match", "Alpha"][..],
        &["match", "Needle", "-f", ""],
        &["match", "Alpha|Second", "-f", "desc"],
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output}");
        assert_eq!(output.stdout, "");
        assert_eq!(output.stderr, "No matches found.\n");
    }
    Ok(())
}

/// Checks that a field search keeps key-shaped continuations and falls back to lines on bad YAML.
#[test]
fn field_hits_show_the_original_key_and_source_line() -> TestResult {
    let sandbox = wiki(&[
        ("bare.md", "Kiwi\n"),
        ("block.md", "---\ndesc: >\n  desc: folded\n---\nKiwi\n"),
        (
            "broken.md",
            "---\nname: [broken\n\u{feff}\u{feff}desc: Kiwi\n---\n",
        ),
        ("flow.md", "---\n{desc: Kiwi}\n---\n"),
        ("indented.md", "---\n  desc: Kiwi\n---\n"),
        (
            "marked.md",
            "---\nname: ok\n\u{feff}\u{feff}desc: Kiwi\n---\n",
        ),
        ("plain.md", "---\nname: [broken\ndesc: desc: plain\n---\n"),
        (
            "quoted.md",
            "---\n'Bob''s key': &t 'Tea #1' # skip\ndesc: \"a\nname: b\"\n---\n",
        ),
    ])?;
    let pattern = r#"^(Kiwi|desc: folded|desc: plain|Tea #1|name: b")$"#;
    check_match(
        &sandbox,
        &[pattern, "--field", "Bob's key,desc", "--lines"],
        "block.md:3:   desc: folded\n\
         broken.md:3: \u{feff}\u{feff}desc: Kiwi\n\
         marked.md:3: \u{feff}\u{feff}desc: Kiwi\n\
         plain.md:3: desc: desc: plain\n\
         quoted.md:2: 'Bob''s key': &t 'Tea #1' # skip\n\
         quoted.md:4: name: b\"\n",
        "",
    )
}

/// Checks that a newline separates matches and a final newline opens no extra line.
#[test]
fn path_and_line_searches_agree_on_line_boundaries() -> TestResult {
    let sandbox = wiki(&[("split.md", "a\nb\n\ncafé\n"), ("same.md", "a b\nend\n")])?;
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
        check_match(&sandbox, &[pattern], paths, "")?;
        check_match(&sandbox, &[pattern, "--lineno"], numbered, "")?;
    }
    Ok(())
}

/// Checks that a scoped match includes the index and --all adds readable attachments.
#[test]
fn a_scoped_search_orders_files_and_warns_only_for_bad_pages() -> TestResult {
    let sandbox = wiki(&[
        ("outside.md", "hit"),
        ("notes/_index.md", "# Notes\n[[sub/page|hit]]\n***\n"),
        ("notes/data.txt", "---\r\ndesc: hit\r---\n"),
        ("notes/sub/page.md", "hit one\nhit two"),
    ])?;
    fs::write(sandbox.work().join("notes/bad.md"), b"hit\xff")?;
    fs::write(sandbox.work().join("notes/image.bin"), b"hit\xff")?;

    let warning = "warning: Skipping notes/bad.md: unreadable, or not valid UTF-8\n";
    check_match(
        &sandbox,
        &["hit", "notes"],
        "notes/_index.md\nnotes/sub/page.md\n",
        warning,
    )?;
    check_match(
        &sandbox,
        &["hit", "notes", "--all", "--lines"],
        "notes/_index.md:2: [[sub/page|hit]]\n\
         notes/data.txt:2: desc: hit\n\
         notes/sub/page.md:1: hit one\n\
         notes/sub/page.md:2: hit two\n",
        warning,
    )?;
    let fields = sandbox.run(&["match", "hit", "notes", "-a", "-f", "desc"])?;
    assert_eq!(fields.status.code(), Some(1), "{fields}");
    assert_eq!(fields.stdout, "");
    assert_eq!(fields.stderr, format!("{warning}No matches found.\n"));

    let page = sandbox.run(&["match", "hit", "notes/sub/page"])?;
    assert_eq!(page.status.code(), Some(2), "{page}");
    assert_eq!(page.stdout, "");
    assert_eq!(
        page.stderr,
        "error: Wiki folder not found: 'notes/sub/page' \
        (a scope is a folder and this is a page; did you mean notes/sub?)\n"
    );
    Ok(())
}

/// Checks that output limits keep complete UTF-8 records in the requested order.
#[test]
fn byte_limits_preserve_the_selected_output_format() -> TestResult {
    let sandbox = wiki(&[
        (
            "a.md",
            "## [2025-03-01]\nhit café\n## [2024-01-01]\nhit old\n",
        ),
        ("b.md", "## [2025-04-01]\nhit revised\n"),
    ])?;
    for (args, first, rest) in [
        (&["hit"][..], "a.md\n", "b.md\n"),
        (
            &["hit", "--lineno", "--show-meta", "--with-heading"],
            "a.md:2\n",
            "a.md:4\nb.md:2\n",
        ),
        (
            &["hit", "--lines"],
            "a.md:2: hit café\n",
            "a.md:4: hit old\nb.md:2: hit revised\n",
        ),
        (&["hit", "--sort", "recent"], "b.md\n", "a.md\n"),
        (
            &[
                "hit",
                "--sort",
                "recent",
                "--lineno",
                "--with-heading",
                "-m",
                "1",
            ],
            "b.md:2\n",
            "a.md:2\n",
        ),
    ] {
        check_match(&sandbox, args, &format!("{first}{rest}"), "")?;
        let budget = first.len().to_string();
        let args = [args, &["--max-bytes", &budget]].concat();
        check_match(
            &sandbox,
            &args,
            first,
            &format!("Output truncated at {budget} bytes.\n"),
        )?;
    }

    // A match is still a success if its final newline would put it over budget.
    let budget = ("a.md:2: hit café\n".len() - 1).to_string();
    check_match(
        &sandbox,
        &["hit", "--lines", "--max-bytes", &budget],
        "",
        &format!("Output truncated at {budget} bytes.\n"),
    )
}

/// Checks that overlapping windows merge and a byte limit counts the separator between groups.
#[test]
fn recent_matches_keep_whole_groups_in_date_order() -> TestResult {
    let sandbox = wiki(&[
        ("a.md", "## [2022-01-10]\nRecord store visit\n"),
        (
            "b.md",
            "## [2024-06-20]\nBefore\nVinyl album\nVinyl single\nAfter\n",
        ),
    ])?;
    let args = [
        "-i",
        "--normalize-flags",
        "vinyl|(?i)record store",
        "-C",
        "1",
        "--with-heading",
        "--sort",
        "recent",
    ];
    let first = "b.md\n1  ## [2024-06-20]\n2- Before\n3: Vinyl album\n4: Vinyl single\n5- After\n";
    let last = "a.md\n1- ## [2022-01-10]\n2: Record store visit\n";
    check_match(&sandbox, &args, &format!("{first}\n{last}"), "")?;

    let budget = (first.len() + last.len()).to_string();
    let limited = [&args[..], &["--max-bytes", &budget]].concat();
    check_match(
        &sandbox,
        &limited,
        first,
        &format!("Output truncated at {budget} bytes.\n"),
    )
}

/// Checks that each separate group keeps its page title and enclosing heading.
#[test]
fn separated_groups_repeat_the_header_for_their_section() -> TestResult {
    let sandbox = wiki(&[(
        "a.md",
        "---\ntitle: Trip\n---\n## 2025-03-01\nhit one\ngap\nhit two\n## 2025-04-01\nhit three\n",
    )])?;
    check_match(
        &sandbox,
        &["hit", "--show-meta", "--with-heading", "--sort", "recent"],
        "a.md  2025-04-01  Trip\n8  ## 2025-04-01\n9: hit three\n\n\
         a.md  2025-03-01  Trip\n4  ## 2025-03-01\n5: hit one\n\n\
         a.md  2025-03-01  Trip\n4  ## 2025-03-01\n7: hit two\n",
        "",
    )
}

/// Checks which date applies to a field and to a body section on the same page.
#[test]
fn fields_use_the_page_date_and_sections_use_the_heading_date() -> TestResult {
    let sandbox = wiki(&[(
        "a.md",
        "---\r\ntitle: Café\r\ndesc: hit summary\r\n\
         event_date: '2025-03-01'\r\nother: hit elsewhere\r\n---\r\n\
         ## [2025-04-01] Start\r\nFirst\r\n\r\nhit café\r\nAfter\r\nExtra\r\n\
         ## [2025-05-01] End\r\nhit excluded\r\n",
    )])?;
    // Field context must not expose unrelated frontmatter keys.
    let march = ["--after", "2025-03-01", "--before", "2025-04-01"];
    let fields = ["hit", "-f", "desc,other", "-m", "1", "-C", "2"];
    let field = [&fields[..], &["--show-meta"], &march].concat();
    check_match(
        &sandbox,
        &field,
        "a.md  2025-03-01  Café\n3: desc: hit summary\n",
        "",
    )?;
    let excluded = sandbox.run(&["match", "hit", "-f", "other", "--before", "2025-03-01"])?;
    assert_eq!(excluded.status.code(), Some(1), "{excluded}");
    assert_eq!(excluded.stdout, "");
    assert_eq!(excluded.stderr, "No matches found.\n");

    // Explicit -A and -B override -C. The blank line still has a physical number.
    let april = ["--after", "2025-04-01", "--before", "2025-05-01"];
    let context = ["hit", "-C", "3", "-A", "1", "-B", "1"];
    let body = [&context[..], &["--show-meta", "--with-heading"], &april].concat();
    check_match(
        &sandbox,
        &body,
        "a.md  2025-04-01  Café\n7  ## [2025-04-01] Start\n9-\n10: hit café\n11- After\n",
        "",
    )
}

/// Checks that a field's context uses source lines and stops at the next key.
#[test]
fn context_stays_inside_each_selected_field() -> TestResult {
    let sandbox = wiki(&[(
        "a.md",
        "---\ntitle: Trip\ndesc: |\n  before\n  hit\n  between\n  hit\n  after\n\
         other: unrelated\nprivate: hidden\n---\nhit\n",
    )])?;
    check_match(
        &sandbox,
        &["^hit$", "-f", "desc,other", "-C", "2"],
        "a.md-3- desc: |\na.md-4-   before\na.md:5:   hit\na.md-6-   between\n\
         a.md:7:   hit\na.md-8-   after\n",
        "",
    )?;
    check_match(
        &sandbox,
        &["^hit$", "-f", "desc,other", "-A", "2", "-m", "1"],
        "a.md:5:   hit\na.md-6-   between\na.md-7-   hit\n",
        "",
    )
}

/// Checks that the date in a match header is the UTC day used to filter and sort.
#[test]
fn metadata_shows_the_creation_date_when_there_is_no_event() -> TestResult {
    let sandbox = wiki(&[(
        "a.md",
        "---\ntitle: Trip\ncreated: 2026-03-08T00:00:00+01:00\ndesc: hit\n---\nhit\n",
    )])?;
    for (options, expected) in [(&[][..], "6: hit"), (&["-f", "desc"], "4: desc: hit")] {
        let args = [
            &["hit", "--show-meta", "--before", "2026-03-08"][..],
            options,
        ]
        .concat();
        check_match(
            &sandbox,
            &args,
            &format!("a.md  2026-03-07  Trip\n{expected}\n"),
            "",
        )?;
    }
    Ok(())
}

/// Checks that the date window limits both hits and their context before the per-file count.
#[test]
fn limits_select_the_first_eligible_hits_in_the_requested_order() -> TestResult {
    let sandbox = wiki(&[(
        "a.md",
        "hit undated\n## 2025-01-01\n### Notes\nhit first\n## 2025-04-01\nhit newest\n\
         hit tied\nhit extra\n## 2025-05-01\nhit excluded\n",
    )])?;
    let before = ["hit", "--before", "2025-05-01"];
    for (options, expected) in [
        (
            &["--after", "2025-02-01", "-m", "1", "-C", "3"][..],
            "a.md-5- ## 2025-04-01\na.md:6: hit newest\na.md-7- hit tied\na.md-8- hit extra\n",
        ),
        (&["--sort", "recent", "--lineno", "-m", "1"], "a.md:6\n"),
        (
            &["--sort", "recent", "-m", "2", "-A", "2"],
            "a.md:6: hit newest\na.md:7: hit tied\na.md-8- hit extra\n",
        ),
    ] {
        check_match(&sandbox, &[&before[..], options].concat(), expected, "")?;
    }
    Ok(())
}

/// Checks that only a valid fence closes a code example inside a dated section.
#[test_case("    ~~~"; "indented marker")]
#[test_case("~~~\u{a0}"; "trailing nonbreaking space")]
fn dates_follow_markdown_headings_outside_fences(marker: &str) -> TestResult {
    let page = format!(
        "``inline``\n```bad`info\n## [2025-03-01] Crossing\n\
         #not-a-heading\n###   \n~~~text\n{marker}\n## [2025-04-01] Example\n\
         ferry example\n~~~ \t\nferry note\n## [2025-04-01] Return\nferry home\n"
    );
    let sandbox = wiki(&[("trip.md", &page)])?;
    check_match(
        &sandbox,
        &["ferry", "--lines", "--before", "2025-04-01"],
        "trip.md:9: ferry example\n--\ntrip.md:11: ferry note\n",
        "",
    )
}

/// Checks that flag normalization preserves literal text, comments, classes and scoped flags.
#[test]
fn normalization_removes_only_redundant_global_flags() -> TestResult {
    let sandbox = wiki(&[("a.md", "(?i)\n]\ni\n?\nX\nCase\ncase\nWORD\naa\na{2}\n")])?;
    for (pattern, expected) in [
        (
            r"^\(\?i\)$|^[^](?i)]$|^(?i)word$",
            "a.md:1: (?i)\na.md:5: X\na.md:8: WORD\n",
        ),
        (
            r"^(?#(?i)(?-i:Case)$|^(?i)word$",
            "a.md:6: Case\na.md:8: WORD\n",
        ),
        ("(?x)# [\n^[](?i)]$", "a.md:2: ]\na.md:3: i\na.md:4: ?\n"),
        (
            "(?x:# [\n^[](?i)]$)|^(?i)word$",
            "a.md:2: ]\na.md:3: i\na.md:4: ?\na.md:8: WORD\n",
        ),
        ("(?x)# [\n^(?i)word$", "a.md:8: WORD\n"),
        ("^a{2(?i)}$", "a.md:10: a{2}\n"),
        ("^a(?i){2}$", "a.md:9: aa\n"),
    ] {
        check_match(
            &sandbox,
            &[pattern, "-i", "--normalize-flags", "--lines"],
            expected,
            "",
        )?;
    }
    for option in ["-i", "--normalize-flags"] {
        let output = sandbox.run(&["match", "foo|(?i)bar", option])?;
        assert_eq!(output.status.code(), Some(2), "{option}: {output}");
        assert_eq!(output.stdout, "");
        assert_eq!(
            output.stderr,
            "error: Invalid regex 'foo|(?i)bar': global flags not at the start of \
             the expression at position 4\n"
        );
    }
    // Inside a case-sensitive scope, the flag is not redundant.
    let scoped = sandbox.run(&["match", "(?-i:Ca(?i)se)", "-i", "--normalize-flags"])?;
    assert_eq!(scoped.status.code(), Some(2), "{scoped}");
    assert_eq!(scoped.stdout, "");
    assert!(scoped.stderr.contains("global flags not at the start"));
    Ok(())
}

/// Checks that diagnostics point into the pattern as entered, counting characters.
#[test]
fn normalization_preserves_the_pattern_in_errors() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    for (pattern, expected) in [
        (
            "é(?i)[",
            "error: Invalid regex 'é(?i)[': unterminated character set at position 5\n",
        ),
        (
            "a(?i)(?>b)",
            "error: 'a(?i)(?>b)' is a regex this engine does not run: \
             unsupported construct: atomic group\n",
        ),
    ] {
        let output = sandbox.run(&["match", pattern, "-i", "--normalize-flags"])?;
        assert_eq!(output.status.code(), Some(2), "{pattern}: {output}");
        assert_eq!(output.stdout, "", "{pattern}");
        assert_eq!(output.stderr, expected, "{pattern}");
    }
    Ok(())
}

/// Checks that quiet suppresses ordered hints and keeps the syntax error.
#[test]
fn regex_hints_precede_the_error_and_do_not_change_the_answer() -> TestResult {
    let sandbox = wiki(&[("page.md", "[a\n")])?;
    let hints = "hint: An unescaped '[[' opens a character class; match a wikilink with '\\[\\['.\n\
                 hint: A doubled '--', '&&', '~~' or '||' inside a character class is not a \
                 set operation; escape each character to match it as written.\n";
    check_match(&sandbox, &["[[][a&&b]"], "page.md\n", hints)?;

    let bad = "[[][a&&b](";
    let error =
        "error: Invalid regex '[[][a&&b](': missing ), unterminated subpattern at position 9\n";
    for (args, message) in [
        (&["match", bad][..], format!("{hints}{error}")),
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
    assert_eq!(settings.stdout, "");
    assert_eq!(
        settings.stderr,
        format!("{hints}error: The map block must be a JSON object in .wiki/settings.json.\n")
    );
    Ok(())
}

/// Checks that a refused pattern has one safe diagnostic, even when it could also earn a hint.
#[test]
fn refused_patterns_produce_one_safe_diagnostic() -> TestResult {
    let sandbox = wiki(&[("pair.md", "[aa\n")])?;
    let pair = r"[[](a)\1";
    let digits = INT_MAX_STR_DIGITS + 1;
    let count = format!("[[]a{{{}}}", "9".repeat(digits));
    let too_long = format!("value has {digits} digits");
    check_match(&sandbox, &[pair, "--quiet"], "pair.md\n", "")?;
    for (pattern, reason) in [
        (pair, "unsupported construct: backreference under flag i"),
        (count.as_str(), too_long.as_str()),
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
fn invalid_match_options_precede_compilation_and_discovery() -> TestResult {
    let sandbox = Sandbox::new()?;
    for (options, reason) in [
        (
            &["--lines", "--lineno"][..],
            "--lines and --lineno are mutually exclusive",
        ),
        (
            &["--lineno", "-C", "2"],
            "--lineno and --context are mutually exclusive",
        ),
        (&["-m", "0"], "--max-count"),
    ] {
        let args = [&["match", "(", "--path", "missing"][..], options].concat();
        let output = sandbox.run(&args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert_eq!(output.stdout, "");
        assert!(
            output.stderr.starts_with("error: ") && output.stderr.contains(reason),
            "{output}"
        );
    }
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
    // Each repeated lookahead adds a choice to the regex engine's bounded stack.
    const STACK_LIMIT: usize = 1_000_000;
    let page = format!("b\n{}b\n", "a".repeat(STACK_LIMIT + 1));
    let sandbox = wiki(&[("deep.md", &page)])?;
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
    // Forty letters give the failing search more than half a trillion possible splits.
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
    assert_eq!(output.status.signal(), Some(libc::SIGINT));
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stderr)?,
        "warning: Skipping before.md: unreadable, or not valid UTF-8\n"
    );
    Ok(())
}
