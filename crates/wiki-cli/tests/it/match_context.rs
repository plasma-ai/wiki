//! Context, date filters and output limits for match.

use std::fs;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that output limits keep complete UTF-8 records in the requested order.
#[test]
fn byte_limits_preserve_the_selected_output_format() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("a.md"),
        "## [2025-03-01]\nhit café\n## [2024-01-01]\nhit old\n",
    )?;
    fs::write(
        sandbox.work().join("b.md"),
        "## [2025-04-01]\nhit revised\n",
    )?;

    for (options, first, rest) in [
        (&[][..], "a.md\n", "b.md\n"),
        (&["--lineno"], "a.md:2\n", "a.md:4\nb.md:2\n"),
        (
            &["--lineno", "--show-meta", "--with-heading"],
            "a.md:2\n",
            "a.md:4\nb.md:2\n",
        ),
        (
            &["--lines"],
            "a.md:2: hit café\n",
            "a.md:4: hit old\nb.md:2: hit revised\n",
        ),
        (&["--sort", "recent"], "b.md\n", "a.md\n"),
        (
            &["--sort", "recent", "--lineno", "--with-heading", "-m", "1"],
            "b.md:2\n",
            "a.md:2\n",
        ),
    ] {
        let mut args = [&["match", "hit"][..], options].concat();
        let full = sandbox.run(&args)?;
        assert!(full.status.success(), "{args:?}: {full}");
        assert_eq!(full.stdout, format!("{first}{rest}"), "{args:?}");
        assert_eq!(full.stderr, "", "{args:?}");

        let budget = first.len().to_string();
        args.extend(["--max-bytes", &budget]);
        let limited = sandbox.run(&args)?;
        assert!(limited.status.success(), "{args:?}: {limited}");
        assert_eq!(limited.stdout, first, "{args:?}");
        assert_eq!(
            limited.stderr,
            format!("Output truncated at {budget} bytes.\n"),
            "{args:?}"
        );
    }
    // A match is still a success if its final newline would put it over budget.
    let budget = ("a.md:2: hit café\n".len() - 1).to_string();
    let output = sandbox.run(&["match", "hit", "--lines", "--max-bytes", &budget])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(
        output.stderr,
        format!("Output truncated at {budget} bytes.\n")
    );
    Ok(())
}

/// Checks that each separate group keeps its page title and enclosing heading.
#[test]
fn separated_groups_repeat_the_header_for_their_section() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("a.md"),
        "---\ntitle: Trip\n---\n## 2025-03-01\nhit one\ngap\nhit two\n## 2025-04-01\nhit three\n",
    )?;
    let output = sandbox.run(&[
        "match",
        "hit",
        "--show-meta",
        "--with-heading",
        "--sort",
        "recent",
    ])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(
        output.stdout,
        "a.md  2025-04-01  Trip\n8  ## 2025-04-01\n9: hit three\n\n\
         a.md  2025-03-01  Trip\n4  ## 2025-03-01\n5: hit one\n\n\
         a.md  2025-03-01  Trip\n4  ## 2025-03-01\n7: hit two\n"
    );
    assert_eq!(output.stderr, "");
    Ok(())
}

/// Checks which date applies to a field and to a body section on the same page.
#[test]
fn fields_use_the_page_date_and_sections_use_the_heading_date() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("a.md"),
        "---\r\ntitle: Café\r\ndesc: hit summary\r\n\
         event_date: '2025-03-01'\r\nother: hit elsewhere\r\n---\r\n\
         ## [2025-04-01] Start\r\nFirst\r\n\r\nhit café\r\nAfter\r\nExtra\r\n\
         ## [2025-05-01] End\r\nhit excluded\r\n",
    )?;
    // Field context must not expose unrelated frontmatter keys.
    let field = sandbox.run(&[
        "match",
        "hit",
        "-f",
        "desc,other",
        "-m",
        "1",
        "-C",
        "2",
        "--after",
        "2025-03-01",
        "--before",
        "2025-04-01",
        "--show-meta",
    ])?;
    assert!(field.status.success(), "{field}");
    assert_eq!(
        field.stdout,
        "a.md  2025-03-01  Café\n3: desc: hit summary\n"
    );
    assert_eq!(field.stderr, "");

    let excluded = sandbox.run(&["match", "hit", "-f", "other", "--before", "2025-03-01"])?;
    assert_eq!(excluded.status.code(), Some(1), "{excluded}");
    assert_eq!(excluded.stdout, "");
    assert_eq!(excluded.stderr, "No matches found.\n");

    // Explicit -A and -B override -C. The blank line still has a physical number.
    let body = sandbox.run(&[
        "match",
        "hit",
        "-C",
        "3",
        "-A",
        "1",
        "-B",
        "1",
        "--show-meta",
        "--with-heading",
        "--after",
        "2025-04-01",
        "--before",
        "2025-05-01",
    ])?;
    assert!(body.status.success(), "{body}");
    assert_eq!(
        body.stdout,
        "a.md  2025-04-01  Café\n7  ## [2025-04-01] Start\n9-\n10: hit café\n11- After\n"
    );
    assert_eq!(body.stderr, "");
    Ok(())
}

/// Checks that a field's context uses source lines and stops at the next key.
#[test]
fn context_stays_inside_each_selected_field() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("a.md"),
        "---\ntitle: Trip\ndesc: |\n  before\n  hit\n  between\n  hit\n  after\n\
         other: unrelated\nprivate: hidden\n---\nhit\n",
    )?;
    for (options, expected) in [
        (
            &["-C", "2"][..],
            "a.md-3- desc: |\na.md-4-   before\na.md:5:   hit\na.md-6-   between\n\
             a.md:7:   hit\na.md-8-   after\n",
        ),
        (
            &["-A", "2", "-m", "1"],
            "a.md:5:   hit\na.md-6-   between\na.md-7-   hit\n",
        ),
    ] {
        let args = [&["match", "^hit$", "-f", "desc,other"][..], options].concat();
        let output = sandbox.run(&args)?;
        assert!(output.status.success(), "{args:?}: {output}");
        assert_eq!(output.stdout, expected, "{args:?}");
        assert_eq!(output.stderr, "", "{args:?}");
    }
    Ok(())
}

/// Checks that the date in a match header is the UTC day used to filter and sort.
#[test]
fn metadata_shows_the_creation_date_when_there_is_no_event() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("a.md"),
        "---\ntitle: Trip\ncreated: 2026-03-08T00:00:00+01:00\ndesc: hit\n---\nhit\n",
    )?;
    for (options, expected) in [(&[][..], "6: hit"), (&["-f", "desc"], "4: desc: hit")] {
        let args = [
            &["match", "hit", "--show-meta", "--before", "2026-03-08"][..],
            options,
        ]
        .concat();
        let output = sandbox.run(&args)?;
        assert!(output.status.success(), "{args:?}: {output}");
        assert_eq!(
            output.stdout,
            format!("a.md  2026-03-07  Trip\n{expected}\n")
        );
        assert_eq!(output.stderr, "", "{args:?}");
    }
    Ok(())
}

/// Checks that a per-file limit selects the newest eligible hits before adding context.
#[test]
fn recent_limits_apply_after_sorting() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("a.md"),
        "hit undated\n## 2025-01-01\nhit first\n## 2025-04-01\nhit newest\n\
         hit tied\nhit extra\n## 2025-05-01\nhit excluded\n",
    )?;
    let args = ["match", "hit", "--sort", "recent", "--before", "2025-05-01"];
    let first = sandbox.run(&[&args[..], &["--lineno", "-m", "1"]].concat())?;
    assert!(first.status.success(), "{first}");
    assert_eq!(first.stdout, "a.md:5\n");
    let lines = sandbox.run(&[&args[..], &["-m", "2", "-A", "2"]].concat())?;
    assert!(lines.status.success(), "{lines}");
    assert_eq!(
        lines.stdout,
        "a.md:5: hit newest\na.md:6: hit tied\na.md-7- hit extra\n"
    );
    Ok(())
}

/// Checks that flag normalization preserves literal text, comments, classes and scoped flags.
#[test]
fn normalization_removes_only_redundant_global_flags() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("a.md"),
        "(?i)\n]\ni\n?\nX\nCase\ncase\nWORD\naa\na{2}\n",
    )?;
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
        let output = sandbox.run(&["match", pattern, "-i", "--normalize-flags", "--lines"])?;
        assert!(output.status.success(), "{pattern}: {output}");
        assert_eq!(output.stdout, expected, "{pattern}");
        assert_eq!(output.stderr, "", "{pattern}");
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

/// A malformed fence must not hide a session. Heading-like code and
/// invalid closing markers cannot move a match into another session.
#[test_case("    ~~~"; "indented marker")]
#[test_case("~~~\u{a0}"; "trailing nonbreaking space")]
fn dates_follow_markdown_headings_outside_fences(marker: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("trip.md"),
        format!(
            "``inline``\n```bad`info\n## [2025-03-01] Crossing\n\
             #not-a-heading\n###   \n~~~text\n{marker}\n## [2025-04-01] Example\n\
             ferry example\n~~~ \t\nferry note\n## [2025-04-01] Return\nferry home\n"
        ),
    )?;
    let output = sandbox.run(&["match", "ferry", "--lines", "--before", "2025-04-01"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(
        output.stdout,
        "trip.md:9: ferry example\n--\ntrip.md:11: ferry note\n"
    );
    assert_eq!(output.stderr, "");
    Ok(())
}
