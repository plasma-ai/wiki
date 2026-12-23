//! Argument handling before a command runs.

use std::fs;

use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::tree::tree;

/// Runs a parser request with settings that would stop any public command.
fn before_startup(sandbox: &Sandbox, args: &[&str]) -> TestResult<RunOutput> {
    let mut command = sandbox.command(args);
    command
        .env("WIKI_FREEZE_TIME", "now")
        .env("WIKI_THREADS", "0");
    sandbox.observe(command)
}

/// Checks that help lists the public commands and that every spelling bypasses startup checks.
#[test]
fn help_describes_the_public_interface() -> TestResult {
    let sandbox = Sandbox::new()?;
    let help = |args: &[&str]| -> TestResult<String> {
        let output = before_startup(&sandbox, args)?;
        assert!(output.status.success(), "{args:?}: {output}");
        assert!(output.stderr.is_empty(), "{args:?}: {output}");
        Ok(output.stdout)
    };
    let root = help(&["--help"])?;
    assert!(root.contains("Usage: wiki "), "{root}");
    for name in [
        "install",
        "init",
        "config",
        "read",
        "search",
        "match",
        "update",
        "new",
        "lint",
        "map",
        "completion",
        "help",
    ] {
        assert!(
            root.lines()
                .any(|line| line.split_whitespace().next() == Some(name)),
            "{name}: {root}"
        );
    }
    for private in ["_merge", "_probe"] {
        assert!(!root.contains(private), "{root}");
    }
    assert_eq!(help(&["-h"])?, root);
    assert_eq!(help(&["help"])?, root);

    let page = help(&["read", "--help"])?;
    for option in [
        "--path", "--lines", "--words", "--chars", "--quiet", "--color",
    ] {
        assert!(page.contains(option), "{option}: {page}");
    }
    assert_eq!(help(&["read", "-h"])?, page);
    assert_eq!(help(&["help", "read"])?, page);

    for args in [&[][..], &["--"]] {
        let bare = before_startup(&sandbox, args)?;
        assert_eq!(bare.status.code(), Some(2), "{bare}");
        assert!(bare.stdout.is_empty(), "{bare}");
        assert_eq!(bare.stderr, root);
    }
    Ok(())
}

/// Checks that search help distinguishes evidence options from those that
/// switch to passage ranking.
#[test]
fn search_help_groups_options_by_ranking_mode() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = before_startup(&sandbox, &["search", "--help"])?;
    assert!(output.status.success(), "{output}");
    assert!(output.stderr.is_empty(), "{output}");
    let page = output.stdout;
    for text in [
        "Usage: wiki search [OPTIONS] <QUERY> [NAME]",
        "--limit counts pages in both modes.",
        "A match exits 0, no match exits 1, and a command error exits 2.",
    ] {
        assert!(page.contains(text), "{text}: {page}");
    }
    // Each heading tells the reader when the options under it apply.
    let options: Vec<_> = page
        .lines()
        .skip_while(|line| *line != "Options:")
        .filter(|line| {
            line.starts_with("  -")
                || line.starts_with("      --")
                || (line.ends_with(':') && !line.starts_with(' '))
        })
        .flat_map(str::split_whitespace)
        .collect();
    assert_eq!(
        options.join(" "),
        "Options: --path <PATH> --limit <INTEGER> --tag <TAG> --prefix --raw \
        --relaxed --any --snippet-tokens <INTEGER> --candidates <INTEGER> --min-score <FLOAT> \
        --after <DATE> --before <DATE> --unit <UNIT> --order <ORDER> --json -h, --help \
        Evidence output: --passages <INTEGER> --section --with-heading --show-meta \
        --max-bytes <INTEGER> \
        Passage search (implies --unit passage): --as-of <TIME> --changed-since <TIME> \
        --current-only --stem --neighbors <INTEGER> --hops <INTEGER> --entities --snapshot <ID> \
        --blend --facets --conversation --turn-budget <INTEGER> --context-budget <INTEGER> \
        --resolve-dates --auto-as-of --focused --reference-date <DATE> --temporal-intent \
        --support-aware --outline \
        Global Options: --color <WHEN> -q, --quiet"
    );
    Ok(())
}

/// Checks that a version query prints just the version before looking up a command.
#[test]
fn version_is_eager_and_script_readable() -> TestResult {
    let sandbox = Sandbox::new()?;
    for args in [&["-V"][..], &["--version", "unknown"]] {
        let output = before_startup(&sandbox, args)?;
        assert!(output.status.success(), "{output}");
        assert!(output.stderr.is_empty(), "{output}");
        assert_eq!(output.stdout, concat!(env!("CARGO_PKG_VERSION"), "\n"));
    }
    Ok(())
}

/// Checks that parser errors identify the argument before reading command settings.
#[test]
fn a_bad_argument_precedes_startup_errors() -> TestResult {
    let sandbox = Sandbox::new()?;
    for (args, reason) in [
        (&["unknown"][..], "unrecognized subcommand"),
        #[cfg(not(feature = "probe"))]
        (&["_probe", "--list"], "unrecognized subcommand"),
        (&["install", "--version"], "--version"),
        (&["--install-completion"], "--install-completion"),
        (&["--show-completion"], "--show-completion"),
        (&["completion", "tcsh"], "tcsh"),
        (
            &["map", "--depth", "x", "--depth", "1"],
            "invalid value 'x'",
        ),
        (
            &["update", "--path", "--check"],
            "value is required for '--path",
        ),
        (
            &["search", "x", "--tag", "--json"],
            "value is required for '--tag",
        ),
        (
            &["search", "x", "--limit", "--json"],
            "value is required for '--limit",
        ),
        (
            &["match", "x", "-f", "-i"],
            "value is required for '--field",
        ),
        (
            &["map", "--depth", "--stat"],
            "value is required for '--depth",
        ),
        (
            &["init", "--settings", "--path", "w"],
            "value is required for '--settings",
        ),
    ] {
        let output = before_startup(&sandbox, args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert!(output.stdout.is_empty(), "{args:?}: {output}");
        assert!(
            output.stderr.starts_with("error: ") && output.stderr.contains(reason),
            "{args:?}: {output}"
        );
    }
    Ok(())
}

/// Checks that invalid options cannot redirect a write to the current wiki.
#[test]
fn invalid_options_leave_a_usable_wiki_untouched() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let work = sandbox.work();
    fs::write(work.join("draft.md"), "# Draft\n")?;
    let before = tree(&work)?;
    for (args, reason) in [
        (&["update", "--path", ""][..], "--path must not be empty"),
        (
            &["update", "--path=", "--count", "--full"],
            "--path must not be empty",
        ),
        (
            &["update", "--count", "--full"],
            "--full and --count are mutually exclusive",
        ),
        (&["map", "--depth", "-1"], "--depth must be >= 0"),
        (&["search", "x", "--limit", "-1"], "--limit must be >= 1"),
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert!(output.stdout.is_empty(), "{args:?}: {output}");
        assert_eq!(
            output.stderr,
            format!("error: Invalid value: {reason}.\n"),
            "{args:?}"
        );
        assert_eq!(tree(&work)?, before, "{args:?}");
    }
    Ok(())
}

/// Checks that the last value wins and an attached dash belongs to the value.
#[test]
fn repeated_options_select_the_last_path_and_slice() -> TestResult {
    let sandbox = Sandbox::new()?;
    let wiki = sandbox.work().join("-notes");
    fs::create_dir_all(wiki.join(".wiki"))?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    fs::write(wiki.join("_index.md"), "")?;
    fs::write(wiki.join("p.md"), "first\nlast")?;
    let output = sandbox.run(&[
        "read",
        "p",
        "--path",
        "missing",
        "--path=-notes",
        "-l",
        "0:1",
        "-l=1:",
    ])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "last\n");
    assert!(output.stderr.is_empty(), "{output}");
    Ok(())
}
