//! The bytes a reader receives, and where a read must stop.

use std::fs;
use std::io::Read as _;
use std::os::fd::OwnedFd;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Stdio;

use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::wiki;
use crate::support::signal;
use crate::support::spawned::Spawned;
#[cfg(target_os = "linux")]
use crate::support::tree::tree;

/// Whole pages precede ranges. A blank line and a range past EOF both
/// return empty text but have different line counts.
#[test]
fn batches_preserve_request_order_and_physical_lines() -> TestResult {
    let sandbox = wiki(&[
        ("a.md", "---\r\ntitle: A\r\n---\r\nfirst\r\n\rsecond\r\r"),
        ("b.md", "beta\ngamma"),
    ])?;
    let result = document(
        &sandbox,
        &[
            "read", "--batch", "b.md", "a.md", "--range", "a", "1:2", "--range", "b", "2:3",
            "--range", "a", "5:5", "--range", "a", "9:9",
        ],
    )?;
    assert_eq!(
        result,
        json!({
            "results": [
                {"path": "b.md", "text": "beta\ngamma"},
                {"path": "a.md", "text": "---\ntitle: A\n---\nfirst\n\nsecond\n\n"},
                {"path": "a.md", "line_start": 1, "line_end": 2, "text": "---\ntitle: A"},
                {"path": "b.md", "line_start": 2, "line_end": 2, "text": "gamma"},
                {"path": "a.md", "line_start": 5, "line_end": 5, "text": ""},
                {"path": "a.md", "line_start": 9, "line_end": 8, "text": ""},
            ],
            "summary": {"results": 6}
        })
    );
    let output = sandbox.run(&["read", "b.md", "--range", "a", "4:5", "--range", "a", "6:8"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(
        output.stdout,
        "==> b.md <==\nbeta\ngamma\n\n==> a.md:4-5 <==\nfirst\n\n\n==> a.md:6-7 <==\nsecond\n\n"
    );
    assert_eq!(output.stderr, "");
    Ok(())
}

/// Checks that a dotted stem returns the normalized page verbatim until a bound requests a slice.
#[test]
fn slicing_counts_body_units_and_preserves_the_header_and_inner_spacing() -> TestResult {
    let page = "---\r\ndesc: \"Café\"\r\n---\r\n\r\n# Café\r\n\r\nélan  中\tΔ\x0cfin\rStart  now  ";
    let sandbox = wiki(&[("app.config.md", page)])?;

    let header = "---\ndesc: \"Café\"\n---\n";
    let whole = format!("{header}\n# Café\n\nélan  中\tΔ\x0cfin\nStart  now  ");
    let bounds = format!("{}:{}", i64::MIN, i64::MAX);
    for (args, expected) in [
        (&[][..], whole.clone()),
        (&["-l", "1:", "-l", ":"], whole),
        (
            &["--lines", "1:3"],
            format!("{header}\n\nélan  中\tΔ\x0cfin\n"),
        ),
        (&["-l", "-1:"], format!("{header}\nStart  now\n")),
        (&["-w-6:-2"], format!("{header}\nélan  中\tΔ\x0cfin\n")),
        (&["--words", ":3"], format!("{header}\n# Café\n\nélan\n")),
        (&["--chars=+005:0015"], format!("{header}\né\n\nélan  中\n")),
        (&["-c=20:3"], header.to_owned()),
        (&["-w", "-1:-2"], header.to_owned()),
        (&["-c", "99:"], header.to_owned()),
        (
            &["-l", &bounds],
            format!("{header}\n# Café\n\nélan  中\tΔ\x0cfin\nStart  now\n"),
        ),
    ] {
        let output = sandbox.run(&[&["read", "app.config"][..], args].concat())?;
        assert!(output.status.success(), "{args:?}: {output}");
        assert_eq!(output.stdout, expected, "{args:?}");
        assert_eq!(output.stderr, "", "{args:?}");
    }
    Ok(())
}

/// Checks that an attachment is sliced as text even when it opens with a Markdown header.
#[test]
fn an_attachment_has_no_protected_frontmatter() -> TestResult {
    let text = "---\ndesc: \x1b[32m10 €\x1b[0m\n---\nraw";
    let sandbox = wiki(&[("prices.txt", text)])?;
    let mut command = sandbox.command(&["read", "prices.txt"]);
    command
        .env("LC_ALL", "en_US.ISO8859-1")
        .env("PYTHONIOENCODING", "latin-1");
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, text);
    assert_eq!(output.stderr, "");

    let slice = sandbox.run(&["read", "prices.txt", "-l1:2"])?;
    assert!(slice.status.success(), "{slice}");
    assert_eq!(slice.stdout, "desc: \x1b[32m10 €\x1b[0m\n");
    assert_eq!(slice.stderr, "");
    Ok(())
}

/// Checks that read reports option conflicts before bad bounds and both before a missing wiki.
#[test]
fn slice_errors_precede_root_discovery() -> TestResult {
    let sandbox = Sandbox::new()?;
    let read =
        |args: &[&str]| sandbox.run(&[&["read", "page", "--path", "missing"][..], args].concat());
    let too_large = format!("+1:{}", i128::from(i64::MAX) + 1);
    let too_small = format!("{}:", i128::from(i64::MIN) - 1);
    for value in [
        "",
        "1",
        "1:2:3",
        " 1:",
        "1_0:",
        ":٢",
        &too_large,
        &too_small,
        ":12345678901234567890",
    ] {
        let output = read(&["--words", value])?;
        assert_eq!(output.status.code(), Some(2), "{value:?}: {output}");
        assert_eq!(output.stdout, "");
        assert_eq!(
            output.stderr,
            format!(
                "error: Invalid value: Invalid slice format: '{value}' (expected n:m, n:, or :m).\n"
            )
        );
    }
    for (first, second) in [
        ("--lines", "--chars"),
        ("--words", "--chars"),
        ("--lines", "--words"),
    ] {
        let output = read(&[first, "", second, "1:"])?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert_eq!(output.stdout, "");
        assert_eq!(
            output.stderr,
            format!("error: Invalid value: {first} and {second} are mutually exclusive.\n")
        );
    }
    let output = read(&["--lines", "0:1"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert!(
        output.stderr.contains("No wiki at: [ROOT]/work/missing"),
        "{output}"
    );
    Ok(())
}

/// Checks that batch reads reject body slices, extra names and invalid physical line ranges.
#[test]
fn invalid_read_requests_report_the_offending_argument() -> TestResult {
    let sandbox = Sandbox::new()?;
    for (args, reason) in [
        (&["read", "a.md", "b.md"][..], "b.md"),
        (&["read", "a.md", "--json", "-l", "0:1"], "--lines"),
        (&["read", "--batch", "a.md", "-w", "0:1"], "--words"),
        (&["read", "--range", "a.md", "0:1"], "FIRST:LAST"),
        (&["read", "--range", "a.md", "2:1"], "FIRST:LAST"),
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert_eq!(output.stdout, "", "{args:?}");
        assert!(
            output.stderr.starts_with("error: ") && output.stderr.contains(reason),
            "{output}"
        );
    }
    Ok(())
}

/// Checks that a missing home cannot redirect a tilde path to the filesystem root.
#[test]
fn an_empty_home_cannot_expand_a_tilde() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let mut command = sandbox.command(&["read", "page", "--path", "~"]);
    command.env("HOME", "");
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(
        output
            .stderr
            .contains("Could not determine home directory."),
        "{output}"
    );
    Ok(())
}

/// Checks that a missing entry reports the walk warning and withholds all earlier page data.
#[test]
fn a_missing_page_keeps_the_warning_from_the_walk() -> TestResult {
    let sandbox = wiki(&[("notes/page.md", "text")])?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    for (args, missing) in [
        (&["read", "page"][..], "'page' (did you mean notes/page?)"),
        (
            &["read", "--batch", "notes/page", "missing", "--json"],
            "'missing'",
        ),
    ] {
        let mut command = sandbox.command(args);
        command.env("PATH", "/nonexistent");
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert_eq!(output.stdout, "");
        let (warning, error) = output
            .stderr
            .split_once('\n')
            .expect("a warning before the error");
        assert!(
            warning.starts_with("warning: Gitignore fence unavailable"),
            "{output}"
        );
        assert_eq!(error, format!("error: Wiki entry not found: {missing}\n"));
    }
    Ok(())
}

/// Checks that a range read fails before a later lookup and leaves earlier results off stdout.
#[test]
fn an_undecodable_page_stops_the_batch_at_its_request() -> TestResult {
    let sandbox = wiki(&[("a.md", "alpha\n")])?;
    fs::write(sandbox.work().join("bad.md"), b"bad\xff")?;
    let output = sandbox.run(&[
        "read", "a.md", "--range", "bad.md", "1:2", "--range", "missing", "1:2",
    ])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(
        output.stderr,
        "error: bad.md: not valid UTF-8 at byte 3; re-save the file as UTF-8\n"
    );
    Ok(())
}

/// Checks that a hook blocks an otherwise readable page without changing the wiki.
#[test]
fn a_hook_stops_the_read_before_any_page_text_is_printed() -> TestResult {
    let sandbox = wiki(&[
        ("page.md", "private"),
        (".wiki/wiki.py", "__all__ = ['Wiki']\n"),
    ])?;
    sandbox.assert_refused(
        sandbox.command(&["read", "page"]),
        &["wiki has a hook", ".wiki/wiki.py"],
    )
}

/// Checks that a named alias can reach an excluded page without listing its folder.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_named_alias_can_read_a_page_in_a_search_only_folder() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;

    let sandbox = wiki(&[(".notes/page.md", "one\ntwo")])?;
    let root = sandbox.work();
    let folder = root.join(".notes");
    symlink(".notes/page.md", root.join("alias.md"))?;
    let permissions = fs::metadata(&folder)?.permissions();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o111))?;
    let output = sandbox.run(&["read", "alias", "-l", "1:"]);
    fs::set_permissions(folder, permissions)?;
    let output = output?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "two\n");
    assert_eq!(output.stderr, "");
    Ok(())
}

/// Checks that a folder and its explicit index both enforce containment after following a link.
#[test]
fn a_linked_index_is_read_only_inside_the_root() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(root.join("inside.md"), "inside")?;
    let outside = root.with_file_name("outside.md");
    fs::write(&outside, "outside")?;
    fs::create_dir(root.join("notes"))?;
    let index = root.join("notes/_index.md");
    symlink("../inside.md", &index)?;
    let output = sandbox.run(&["read", "notes"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "inside");

    fs::remove_file(&index)?;
    symlink("../../outside.md", &index)?;
    for name in ["notes", "notes/_index.md"] {
        let output = sandbox.run(&["read", name])?;
        assert_eq!(output.status.code(), Some(2), "{name}: {output}");
        assert_eq!(output.stdout, "");
        assert!(
            output.stderr.contains("Path is outside wiki root"),
            "{output}"
        );
    }
    assert_eq!(fs::read(outside)?, b"outside");
    Ok(())
}

/// Checks that an explicit alias reads a non-UTF-8 name but a walk rejects that name when visible.
#[cfg(target_os = "linux")]
#[test]
fn an_alias_preserves_the_target_name_in_decode_errors() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::create_dir(root.join(".attic"))?;
    let name = OsStr::from_bytes(b"caf\xe9.md");
    let hidden = root.join(".attic").join(name);
    fs::write(&hidden, "text\n")?;
    symlink(&hidden, root.join("alias.md"))?;
    let read = || sandbox.run(&["read", "alias"]);
    assert_eq!(read()?.stdout, "text\n");

    fs::write(&hidden, b"text\xe9\n")?;
    let output = read()?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert!(
        output
            .stderr
            .contains(r"'.attic/caf\udce9.md': not valid UTF-8 at byte 4"),
        "{output}"
    );

    fs::rename(hidden, root.join(name))?;
    let before = tree(&root)?;
    let output = sandbox.run(&["read", "missing"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(
        output
            .stderr
            .contains(r"'caf\udce9.md': name is not valid UTF-8 at byte 3"),
        "{output}"
    );
    assert_eq!(tree(&root)?, before);
    Ok(())
}

/// Checks that the command reports a page larger than its address space as a read error.
#[cfg(target_os = "linux")]
#[test]
fn a_failed_page_allocation_is_an_ordinary_file_error() -> TestResult {
    // Keep the reservation above the child's address space even on overcommitting kernels.
    const LIMIT_KIB: u64 = 512 * 1024;
    let sandbox = wiki(&[("_index.md", "---\nname: wiki\n---\n\n# wiki\n\n***\n")])?;
    fs::File::create(sandbox.work().join("large.md"))?.set_len(2 * LIMIT_KIB * 1024)?;
    let script = format!(r#"ulimit -v {LIMIT_KIB} && exec "$0" "$@""#);
    for args in [
        &["read", "large"][..],
        &["match", "x"],
        &["map"],
        &["search", "x"],
    ] {
        let mut command = sandbox.shell(&script);
        command.args(args).env("WIKI_THREADS", "1");
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert_eq!(output.stdout, "");
        assert!(
            output.stderr.contains("large.md") && output.stderr.contains("out of memory"),
            "{args:?}: {output}"
        );
    }
    Ok(())
}

/// Checks that a blocked read respects the signal disposition inherited from the shell.
#[test_case(false; "terminate after a prefix")]
#[test_case(true; "finish when the shell ignores signals")]
fn signals_during_a_blocked_read(ignored: bool) -> TestResult {
    let prefix = "begin\n";
    // The page must exceed the socket buffer so the child still has output pending.
    let page = format!("{prefix}{}\n", "é".repeat(2_000_000));
    let sandbox = wiki(&[("long.md", &page)])?;
    let (mut reader, writer) = UnixStream::pair()?;
    reader.set_read_timeout(Some(signal::DEADLINE))?;
    let mut command = if ignored {
        sandbox.shell(r#"trap '' INT HUP TERM QUIT; exec "$0" read long"#)
    } else {
        sandbox.command(&["read", "long"])
    };
    command.stdout(OwnedFd::from(writer)).stderr(Stdio::piped());
    let mut run = Spawned::new(command)?;
    let mut shown = vec![0; prefix.len()];
    reader.read_exact(&mut shown)?;
    if ignored {
        for name in ["INT", "HUP", "TERM", "QUIT"] {
            signal::send(run.child(), name)?;
        }
        reader.read_to_end(&mut shown)?;
        let output = run.finish()?;
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        assert_eq!(shown, page.as_bytes());
    } else {
        signal::send(run.child(), "TERM")?;
        let output = run.finish()?;
        assert_eq!(output.status.signal(), Some(libc::SIGTERM));
        assert!(output.stderr.is_empty());
        reader.read_to_end(&mut shown)?;
        assert!(page.as_bytes().starts_with(&shown));
        assert!(shown.len() < page.len());
    }
    Ok(())
}
