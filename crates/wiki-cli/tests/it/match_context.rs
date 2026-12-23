//! Context, date filters and output limits for match.

use std::fs;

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
            &["--lines"],
            "a.md:2: hit café\n",
            "a.md:4: hit old\nb.md:2: hit revised\n",
        ),
        (&["--sort", "recent"], "b.md\n", "a.md\n"),
        (
            &["--sort", "recent", "--lineno", "-m", "1"],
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

/// Checks that flag normalization preserves literal text, comments, classes and scoped flags.
#[test]
fn normalization_removes_only_redundant_global_flags() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("a.md"),
        "(?i)\n]\ni\n?\nX\nCase\ncase\nWORD\n",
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
    Ok(())
}

/// A malformed fence must not hide a session. Heading-like code and
/// indented closing markers cannot move a match into another session.
#[test]
fn dates_follow_markdown_headings_outside_fences() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("trip.md"),
        "``inline``\n```bad`info\n## [2025-03-01] Crossing\n\
         #not-a-heading\n###   \n~~~text\n    ~~~\n## [2025-04-01] Example\n\
         ferry example\n~~~\nferry note\n## [2025-04-01] Return\nferry home\n",
    )?;
    let output = sandbox.run(&["match", "ferry", "--lines", "--before", "2025-04-01"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(
        output.stdout,
        "trip.md:9: ferry example\n--\ntrip.md:11: ferry note\n"
    );
    Ok(())
}
