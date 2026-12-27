//! Stream failures, ordering and the treatment of untrusted terminal text.

use std::fs;
use std::io;
use std::io::Read as _;
use std::os::fd::OwnedFd;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::process::Stdio;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;
use crate::support::spawned::Spawned;

/// A wiki where the next update adopts a page and adds one row.
fn draft() -> TestResult<Sandbox> {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(
        root.join("_index.md"),
        "---\nname: work\ndesc: A wiki.\n---\n\n# work\n\n***\n",
    )?;
    fs::write(root.join("b.md"), "Text.\n")?;
    Ok(sandbox)
}

/// Returns a pipe whose reader has already left.
fn closed_pipe() -> io::Result<io::PipeWriter> {
    let (_, writer) = io::pipe()?;
    Ok(writer)
}

/// Checks that a downstream reader leaving early is a silent success.
#[test]
fn a_broken_stdout_pipe_is_not_an_error() -> TestResult {
    let sandbox = draft()?;
    for args in [
        &["--help"][..],
        &["--version"],
        &["read", "b"],
        &["lint", "--json"],
        &["completion", "bash"],
    ] {
        let mut command = sandbox.command(args);
        command.stdout(closed_pipe()?);
        let output = sandbox.observe(command)?;
        assert!(output.status.success(), "{args:?}: {output}");
        assert!(output.stderr.is_empty(), "{args:?}: {output}");
    }
    Ok(())
}

/// Checks that losing stderr preserves data and the exit code even after the first dropped warning.
#[test]
fn a_broken_stderr_pipe_preserves_the_result() -> TestResult {
    let sandbox = draft()?;
    for (args, code, stdout) in [
        (&["read", "b"][..], 0, "Text.\n"),
        (&["match", "missing"], 1, ""),
        (
            &["update", "--check"],
            1,
            "Would update: b.md\nWould update: _index.md\n",
        ),
        (&["read", "missing"], 2, ""),
        (&["--unknown"], 2, ""),
    ] {
        let mut command = sandbox.command(args);
        command
            .env("WIKI_FREEZE_TIME", "2026-01-02T03:04:05Z")
            .stderr(closed_pipe()?);
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output}");
        assert_eq!(output.stdout, stdout, "{args:?}");
    }
    Ok(())
}

/// Checks that a descriptor closed before startup discards data but retains a negative answer.
#[test]
fn a_missing_stdout_descriptor_preserves_the_preview_status() -> TestResult {
    let sandbox = draft()?;
    let output = sandbox.observe(sandbox.shell("exec \"$0\" update --check >&-"))?;
    assert_eq!(output.status.code(), Some(1), "{output}");
    assert_eq!(output.stdout, "");
    assert!(output.stderr.contains("2 files would change"), "{output}");
    Ok(())
}

/// Checks that a read-only descriptor fails a data write even if stderr has also closed.
#[test]
fn an_unwritable_stdout_is_an_error() -> TestResult {
    let sandbox = draft()?;
    for (args, closed) in [
        (&["read", "b"][..], false),
        (&["read", "b"], true),
        (&["lint", "--json"], false),
    ] {
        let mut command = sandbox.command(args);
        command.stdout(fs::File::open(sandbox.work().join("b.md"))?);
        if closed {
            command.stderr(closed_pipe()?);
        }
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        if !closed {
            assert_eq!(
                output.stderr,
                format!(
                    "error: cannot write to stdout: {}\n",
                    io::Error::from_raw_os_error(libc::EBADF)
                )
            );
        }
    }
    Ok(())
}

/// Checks that even a parser response reports a full device.
#[cfg(target_os = "linux")]
#[test]
fn a_full_device_is_an_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["--version"]);
    command.stdout(fs::File::create("/dev/full")?);
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(
        output.stderr,
        format!(
            "error: cannot write to stdout: {}\n",
            io::Error::from_raw_os_error(libc::ENOSPC)
        )
    );
    Ok(())
}

/// Checks that a full nonblocking socket receives one exact prefix, with no replay on failure.
#[test]
fn a_partial_write_reports_would_block() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page: String = (0..100_000)
        .map(|n| format!("numbered line {n}\n"))
        .collect();
    fs::write(sandbox.work().join("page.md"), &page)?;
    let (mut reader, writer) = UnixStream::pair()?;
    reader.set_read_timeout(Some(signal::DEADLINE))?;
    writer.set_nonblocking(true)?;
    let mut command = sandbox.command(&["read", "page"]);
    command.stdout(OwnedFd::from(writer)).stderr(Stdio::piped());
    // Leave the socket full until wiki exits.
    let output = Spawned::new(command)?.finish()?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stderr)?,
        format!(
            "error: cannot write to stdout: {}\n",
            io::Error::from_raw_os_error(libc::EAGAIN)
        )
    );
    let mut prefix = Vec::new();
    reader.read_to_end(&mut prefix)?;
    assert!(!prefix.is_empty() && prefix.len() < page.len());
    assert!(page.as_bytes().starts_with(&prefix));
    Ok(())
}

/// Checks that a preview keeps its notices, data and closing status in
/// order on both a terminal and a redirected stream.
#[test]
fn combined_streams_keep_write_order() -> TestResult {
    let sandbox = draft()?;
    let args = ["update", "--check", "--color", "never"];
    let path = sandbox.home().join("combined");
    let file = fs::File::create(&path)?;
    let mut command = sandbox.command(&args);
    command.stdout(file.try_clone()?).stderr(file);
    assert_eq!(command.status()?.code(), Some(1));
    let report = fs::read_to_string(path)?;
    assert_eq!(
        report,
        "Would adopt 1 bare page\n\
         Would add 1 new link\n\
         Would update: b.md\n\
         Would update: _index.md\n\
         \n\
         2 files would change (run without --check to apply).\n"
    );
    let terminal = sandbox.observe(sandbox.terminal(&args))?;
    assert_eq!(terminal.status.code(), Some(1), "{terminal}");
    // The terminal can echo EOF before the report and translate LF to CRLF.
    assert!(
        terminal.stdout.replace("\r\n", "\n").ends_with(&report),
        "{terminal}"
    );
    Ok(())
}

/// Checks that skipped writes preserve both edits and report no adoption or added links.
#[test_case(
    &["update"],
    "warning: Skipped 2 concurrently-edited files (re-run `wiki update`)\n\
     hint: Run with --full to list each line.\nUpdated 0 files.\n";
    "an update can list the skipped files"
)]
#[test_case(
    &["update", "--full"],
    "warning: Skipping b.md: changed during update; re-run `wiki update`\n\
     warning: Skipping _index.md: changed during update; re-run `wiki update`\n\
     Updated 0 files.\n";
    "the full report names each edit"
)]
#[test_case(
    &["new", "tools", "--desc", "Tools.", "--content", "Start here."],
    "warning: Skipped 2 concurrently-edited files (re-run `wiki update`)\n\
     Created tools/_index.md.\n";
    "a preview cannot list concurrent edits"
)]
fn a_sweep_reports_only_completed_writes(args: &[&str], stderr: &str) -> TestResult {
    let sandbox = draft()?;
    let root = sandbox.work();
    let index = root.join("_index.md");
    let draft = fs::read_to_string(&index)?;
    let setup = sandbox.run(&["update"])?;
    assert!(setup.status.success(), "{setup}");
    sandbox.git(&root, &["init", "-q"])?;
    sandbox.git(&root, &["add", "_index.md"])?;
    sandbox.git(&root, &["commit", "-qm", "Published index"])?;
    fs::write(&index, &draft)?;
    fs::write(root.join("b.md"), "Text.\n")?;

    // Git reads the committed index after planning and before the write.
    let mut command = sandbox.command(args);
    sandbox.substitute_git(
        &mut command,
        r#"for arg; do
    if [ "$arg" = cat-file ]; then
        echo Edit. >> "$ROOT/_index.md"
        echo Edit. >> "$ROOT/b.md"
    fi
done
exec "$REAL_GIT" "$@""#,
    )?;
    command.env("ROOT", &root);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(output.stderr, stderr);
    assert_eq!(fs::read_to_string(index)?, format!("{draft}Edit.\n"));
    assert_eq!(fs::read_to_string(root.join("b.md"))?, "Text.\nEdit.\n");
    Ok(())
}

/// Checks that explicit color wins over the environment and colors only the error label.
#[test_case("always", false, true ; "forced")]
#[test_case("never", true, false ; "suppressed")]
#[test_case("auto", true, true ; "environment")]
#[test_case("auto", false, false ; "pipe")]
fn only_the_label_takes_color(choice: &str, force: bool, colored: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let mut command = sandbox.command(&["read", "missing", "--color", choice]);
    if force {
        command.env("CLICOLOR_FORCE", "1");
    }
    let output = sandbox.observe(command)?;
    let label = if colored {
        "\x1b[1m\x1b[31merror:\x1b[0m"
    } else {
        "error:"
    };
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(
        output.stderr,
        format!("{label} Wiki entry not found: 'missing'\n")
    );
    Ok(())
}

/// Checks that a destination cannot set the terminal title even with color enabled.
#[test]
fn installation_quotes_terminal_sequences() -> TestResult {
    let sandbox = Sandbox::new()?;
    let folder = sandbox
        .work()
        .join("\x1b[31mred\x1b[0m \x1b]0;title\x07\x1f\x7f");
    fs::create_dir(&folder)?;
    let mut command = sandbox.command(&["--color", "always", "install", "--project"]);
    command.current_dir(&folder).env("PWD", &folder);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "");
    let name = r"\x1b[31mred\x1b[0m \x1b]0;title\x07\x1f\x7f";
    assert_eq!(
        output.stderr,
        format!(
            "Installed wiki -> '[ROOT]/work/{name}/.claude/skills/wiki'.\n\
             Installed wiki -> '[ROOT]/work/{name}/.agents/skills/wiki'.\n"
        )
    );
    Ok(())
}

/// Checks that a resolver notice escapes newlines and bidirectional controls only on stderr.
#[test]
fn a_quoted_warning_keeps_the_original_path_in_json() -> TestResult {
    let sandbox = draft()?;
    let name = "odd\nerror: fake\u{202e}";
    fs::create_dir(sandbox.work().join(name))?;
    let output = sandbox.run(&["lint", "--json", "--path", name])?;
    assert_eq!(output.status.code(), Some(1), "{output}");
    assert_eq!(
        output.stderr,
        "warning: '[ROOT]/work/odd\\nerror: fake\\u202e': inside the wiki at [ROOT]/work; using that root\n"
    );
    let report: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(
        report["notes"][0],
        json!({
            "severity": "note", "kind": "resolver_notice",
            "text": format!("[ROOT]/work/{name}: inside the wiki at [ROOT]/work; using that root")
        })
    );
    Ok(())
}

/// Checks that human diagnostics quote the name while data retains its original spelling.
#[test]
fn lint_and_preview_quote_only_on_stderr() -> TestResult {
    let sandbox = draft()?;
    let name = "reader's\x1b[31m.md";
    fs::write(sandbox.work().join(name), "Text.\r\n")?;
    for args in [
        &["lint"][..],
        &["lint", "--full"],
        &["update", "--check", "--full"],
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(1), "{output}");
        assert!(
            output.stderr.contains(r#""reader's\x1b[31m.md""#),
            "{output}"
        );
        assert!(!output.stderr.contains('\x1b'), "{output}");
        assert!(output.stdout.contains(name), "{output}");
    }
    Ok(())
}

/// Checks that an alias refusal independently quotes both hostile paths.
#[test]
fn an_index_refusal_quotes_both_names() -> TestResult {
    let sandbox = draft()?;
    let root = sandbox.work();
    let folder = root.join("sub\nerror: fake");
    fs::create_dir(&folder)?;
    fs::write(root.join("page\tname.md"), "Page.\n")?;
    symlink("../page\tname.md", folder.join("_index.md"))?;
    let output = sandbox.run(&["update", "--check"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(
        output.stderr,
        "error: Cannot read 'sub\\nerror: fake/_index.md' (the same file as 'page\\tname.md').\n"
    );
    Ok(())
}
