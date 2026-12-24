//! The bytes a reader receives, and where a read must stop.

use std::fs;
use std::io::Read as _;
use std::os::fd::OwnedFd;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Stdio;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;
use crate::support::spawned::Spawned;
use crate::support::tree::tree;

/// Checks that each physical line in a range gets a terminator, including a final blank line.
#[test]
fn ranges_keep_trailing_blank_lines() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("a.md"), "first\r\n\rsecond\r\r")?;
    let output = sandbox.run(&["read", "--range", "a", "1:2", "--range", "a", "3:5"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(
        output.stdout,
        "==> a.md:1-2 <==\nfirst\n\n\n==> a.md:3-4 <==\nsecond\n\n"
    );
    assert_eq!(output.stderr, "");
    Ok(())
}

/// Checks that a dotted stem returns the normalized page verbatim until a bound requests a slice.
#[test]
fn slicing_counts_body_units_and_preserves_the_header_and_inner_spacing() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page = "---\r\ndesc: \"Café\"\r\n---\r\n\r\n# Café\r\n\r\nélan  中\tΔ\x0cfin\rStart  now  ";
    fs::write(sandbox.work().join("app.config.md"), page)?;

    let whole = "---\ndesc: \"Café\"\n---\n\n# Café\n\nélan  中\tΔ\x0cfin\nStart  now  ";
    let header = "---\ndesc: \"Café\"\n---\n";
    for (args, expected) in [
        (&[][..], whole.to_owned()),
        (&["-l", "1:", "-l", ":"], whole.to_owned()),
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
            &["-l", "-9223372036854775808:9223372036854775807"],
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
    let sandbox = Sandbox::wiki()?;
    let text = "---\ndesc: \x1b[32m10 €\x1b[0m\n---\nraw";
    fs::write(sandbox.work().join("prices.txt"), text)?;
    let mut command = sandbox.command(&["read", "prices.txt"]);
    command
        .env("LC_ALL", "en_US.ISO8859-1")
        .env("PYTHONIOENCODING", "latin-1");
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, text);

    let slice = sandbox.run(&["read", "prices.txt", "-l1:2"])?;
    assert!(slice.status.success(), "{slice}");
    assert_eq!(slice.stdout, "desc: \x1b[32m10 €\x1b[0m\n");
    Ok(())
}

/// Checks that read reports option conflicts before bad bounds and both before a missing wiki.
#[test]
fn slice_errors_precede_root_discovery() -> TestResult {
    let sandbox = Sandbox::new()?;
    let read =
        |args: &[&str]| sandbox.run(&[&["read", "page", "--path", "missing"][..], args].concat());
    for value in [
        "",
        "1",
        "1:2:3",
        " 1:",
        "1_0:",
        ":٢",
        "+1:9223372036854775808",
        "-9223372036854775809:",
        ":12345678901234567890",
    ] {
        let output = read(&["--words", value])?;
        assert_eq!(output.status.code(), Some(2), "{value:?}: {output}");
        assert_eq!(output.stdout, "");
        assert!(
            output
                .stderr
                .contains(&format!("Invalid slice format: '{value}'")),
            "{output}"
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
        assert!(
            output
                .stderr
                .contains(&format!("{first} and {second} are mutually exclusive")),
            "{output}"
        );
    }
    let output = read(&["--lines", "0:1"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(
        output.stderr.contains("No wiki at: [ROOT]/work/missing"),
        "{output}"
    );
    Ok(())
}

/// Checks that an explicitly empty HOME expands a leading tilde to the filesystem root.
#[test]
fn an_empty_home_expands_a_tilde_to_the_root_folder() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["read", "page", "--path", "~"]);
    command.env("HOME", "");
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(
        output.stderr.starts_with("error: No wiki at: / "),
        "{output}"
    );
    Ok(())
}

/// Checks that a miss still reports the failed Git ignore check before its suggestion.
#[test]
fn a_missing_page_keeps_the_warning_from_the_walk() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::create_dir(root.join("notes"))?;
    fs::write(root.join("notes/page.md"), "text")?;
    let mut command = sandbox.command(&["read", "page"]);
    command.env("PATH", "/nonexistent");
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    let mut lines = output.stderr.lines();
    assert!(
        lines
            .next()
            .is_some_and(|line| line.starts_with("warning: Gitignore fence unavailable")),
        "{output}"
    );
    assert_eq!(
        lines.next(),
        Some("error: Wiki entry not found: 'page' (did you mean notes/page?)")
    );
    Ok(())
}

/// Checks that a hook blocks an otherwise readable page without changing the wiki.
#[test]
fn a_hook_stops_the_read_before_any_page_text_is_printed() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(root.join("page.md"), "private")?;
    let read = || sandbox.run(&["read", "page"]);
    assert_eq!(read()?.stdout, "private");
    fs::write(root.join(".wiki/wiki.py"), "__all__ = ['Wiki']\n")?;
    let before = tree(&root)?;
    let output = read()?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert!(
        output.stderr.contains("wiki has a hook") && output.stderr.contains(".wiki/wiki.py"),
        "{output}"
    );
    assert_eq!(tree(&root)?, before);
    Ok(())
}

/// Checks that a named alias can reach an excluded page without listing its folder.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_named_alias_can_read_a_page_in_a_search_only_folder() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;

    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let folder = root.join(".notes");
    fs::create_dir(&folder)?;
    fs::write(folder.join("page.md"), "one\ntwo")?;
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
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(
        root.join("_index.md"),
        "---\nname: wiki\n---\n\n# wiki\n\n***\n",
    )?;
    fs::File::create(root.join("large.md"))?.set_len(1 << 30)?;
    for args in [
        &["read", "large"][..],
        &["match", "x"],
        &["map"],
        &["search", "x"],
    ] {
        // Keep the reservation above the child's 512 MiB limit on overcommitting kernels too.
        let mut command = sandbox.shell(r#"ulimit -v 524288 && exec "$0" "$@""#);
        command.args(args).env("WIKI_THREADS", "1");
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert_eq!(output.stdout, "");
        assert!(
            output
                .stderr
                .ends_with("out of memory: '[ROOT]/work/large.md'\n"),
            "{args:?}: {output}"
        );
    }
    Ok(())
}

/// Checks that a signal ends a read blocked on output, with only a prefix of the page delivered.
#[test]
fn an_interrupted_write_to_a_stalled_reader_exits_by_signal() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page = format!("begin\n{}\n", "é".repeat(2_000_000));
    fs::write(sandbox.work().join("long.md"), &page)?;
    let (mut reader, writer) = UnixStream::pair()?;
    reader.set_read_timeout(Some(signal::DEADLINE))?;
    let mut command = sandbox.command(&["read", "long"]);
    command.stdout(OwnedFd::from(writer)).stderr(Stdio::piped());
    let mut run = Spawned::new(command)?;
    let mut shown = vec![0; 6];
    reader.read_exact(&mut shown)?;
    signal::send(run.child(), "TERM")?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(signal::SIGTERM));
    assert!(output.stderr.is_empty());
    reader.read_to_end(&mut shown)?;
    assert!(page.as_bytes().starts_with(&shown));
    assert!(shown.len() < page.len());
    Ok(())
}
