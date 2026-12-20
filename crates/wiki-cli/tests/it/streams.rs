//! Tests for the two streams: what reaches them, in which order, a reader
//! that closes one early, and a reader that stalls.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::io::BufRead as _;
use std::io::BufReader;
use std::io::Read as _;
use std::os::fd::OwnedFd;
use std::os::unix;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Stdio;
use std::thread;
use std::time::Duration;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;

/// A folder name that holds a color sequence, a title sequence, a bell, a unit
/// separator and a delete.
const SEQUENCES: &str = "\x1b[31mred\x1b[0m \x1b]0;title\x07 bell\x07 unit\x1f del\x7f";

/// The count of lines `match` finds on the page of the tests of a stalled
/// reader, whose text is far more than a pipe or a socket holds.
const LINES: usize = 20_000;

/// How long a signal is given to arrive, and a write to fill a pipe.
const PATIENCE: Duration = Duration::from_millis(300);

/// Checks that a reader that closes stdout after one line ends the run with
/// exit 0 and nothing on stderr, though the run had far more to write than a
/// pipe holds.
#[test]
fn a_closed_stdout_ends_the_run_silently() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = lines_wiki(&sandbox)?;
    let mut command = sandbox.command(&["match", "needle", "--lines", "--path", &path]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line)?;
    assert_eq!(line, "lines.md:8: needle 0\n");
    let output = child.wait_with_output()?;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stderr)?, "");
    Ok(())
}

/// Checks that a reader that has closed stderr leaves a command to run to
/// its end: the lines for stderr are dropped, from the first, the files are
/// written, and the run exits 0.
#[test]
fn a_closed_stderr_leaves_the_command_to_run_to_its_end() -> TestResult {
    let sandbox = Sandbox::new()?;
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let mut command = sandbox.command(&["install", "--project"]);
    command
        .env("WIKI_FREEZE_TIME", "2026-01-02T03:04:05Z")
        .stderr(writer);
    let output = command.output()?;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stdout)?, "");
    for agent in [".claude", ".agents"] {
        let skill = sandbox.work().join(agent).join("skills/wiki/SKILL.md");
        assert!(skill.is_file(), "{}", skill.display());
    }
    Ok(())
}

/// Checks that a command run after a reader has closed stderr ends with its
/// own exit code: `read` of a name that is not there fails with 2, with the
/// clock's line said first or not, and a check with changes pending answers
/// no with 1, its notices dropped and its list on stdout.
#[test_case(&["read", "nosuch"], true, 2, "" ; "a failure after a dropped line")]
#[test_case(&["read", "nosuch"], false, 2, "" ; "a failure whose line meets the pipe")]
#[test_case(&["update", "--check"], false, 1, "Would update: b.md\nWould update: _index.md\n" ; "an answer of no")]
fn a_closed_stderr_leaves_the_exit_code_as_it_is(
    args: &[&str],
    frozen: bool,
    code: i32,
    shown: &str,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = bare_page_wiki(&sandbox)?;
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let path = root.display().to_string();
    let mut command = sandbox.command(args);
    command.args(["--path", &path]).stderr(writer);
    if frozen {
        command.env("WIKI_FREEZE_TIME", "2026-01-02T03:04:05Z");
    }
    let output = command.output()?;
    assert_eq!(output.status.code(), Some(code), "{args:?}");
    assert_eq!(String::from_utf8(output.stdout)?, shown);
    Ok(())
}

/// Checks that a write to stdout that fails after a reader has closed
/// stderr is the run's failure, whose exit code the closed pipe leaves as it
/// is: exit 2, with the clock's line dropped first or with the `error:` line
/// the first write to meet the pipe.
#[test_case(true ; "after a dropped line")]
#[test_case(false ; "whose line meets the pipe")]
fn a_failed_write_to_stdout_after_a_closed_stderr_exits_2(frozen: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let readable = sandbox.work().join("readable");
    fs::File::create(&readable)?;
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let mut command = sandbox.command(&["completion", "bash"]);
    command.stdout(fs::File::open(&readable)?).stderr(writer);
    if frozen {
        command.env("WIKI_FREEZE_TIME", "2026-01-02T03:04:05Z");
    }
    assert_eq!(command.output()?.status.code(), Some(2));
    Ok(())
}

/// Checks that a stdout closed when the run starts takes no line and fails
/// no command, which ends with its own exit code and its own lines on
/// stderr: `read` of a name that is not there fails with 2, and a check with
/// changes pending answers no with 1, its list dropped.
#[test_case("read nosuch", 2, "error: Wiki entry not found: 'nosuch'\n" ; "a failure")]
#[test_case("update --check", 1, "Would adopt 1 bare page\nWould add 1 new link\n\n2 files would change (run without --check to apply).\n" ; "an answer of no")]
fn a_stdout_closed_at_the_start_leaves_the_exit_code_as_it_is(
    args: &str,
    code: i32,
    shown: &str,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    bare_page_wiki(&sandbox)?;
    let script = format!("exec \"$0\" {args} --path w >&-");
    let output = sandbox.observe(sandbox.shell(&script))?;
    assert_eq!(output.status.code(), Some(code));
    assert_eq!(output.stdout, "");
    assert_eq!(output.stderr, shown);
    Ok(())
}

/// Checks that what the parser answers itself on a closed stdout ends the
/// run with exit 0, as a reader that stops early is no failure, and that a
/// failure whose line meets a closed stderr, a usage error among them, still
/// exits 2, with nothing printed.
#[test]
fn a_closed_pipe_outside_a_command_keeps_the_exit_code() -> TestResult {
    let sandbox = Sandbox::new()?;
    for (args, freeze_time, code) in [
        (&["--version"][..], "", 0),
        (&["--help"], "", 0),
        (&["install"], "now", 2),
        (&["--no-such-option"], "now", 2),
    ] {
        let (reader, writer) = io::pipe()?;
        drop(reader);
        let mut command = sandbox.command(args);
        command.env("WIKI_FREEZE_TIME", freeze_time);
        if code == 0 {
            command.stdout(writer);
        } else {
            command.stderr(writer);
        }
        let output = command.output()?;
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "{args:?}"
        );
    }
    Ok(())
}

/// Checks that a write to stdout that fails for another reason than a closed
/// pipe is the run's failure, the version's included: an `error:` line with
/// the text of the `OSError` v1 prints for it, and exit 2. v1's own status
/// is 120 there, since its exit flush of stdout fails again, and 1 for the
/// version.
#[cfg(target_os = "linux")]
#[test]
fn a_failed_write_to_stdout_is_an_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    for args in [&["completion", "bash"][..], &["--version"]] {
        let mut command = sandbox.command(args);
        command.stdout(fs::File::create("/dev/full")?);
        let output = command.output()?;
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert_eq!(
            String::from_utf8(output.stderr)?,
            "error: [Errno 28] No space left on device\n",
            "{args:?}"
        );
    }
    Ok(())
}

/// Checks that a write to a stdout open for reading alone is the run's
/// failure, as v1 reports it, where std's own handle would report it done:
/// the run prints an `error:` line and exits 2, where v1's own status is
/// 120.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_stdout_open_for_reading_fails_the_run() -> TestResult {
    let sandbox = Sandbox::new()?;
    let readable = sandbox.work().join("readable");
    fs::write(&readable, "")?;
    let mut command = sandbox.command(&["completion", "bash"]);
    command.stdout(fs::File::open(&readable)?);
    let output = command.output()?;
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stderr)?,
        "error: [Errno 9] Bad file descriptor\n"
    );
    Ok(())
}

/// Checks that the labels of a failure take a color where `--color` asks
/// for one, or, under `auto`, where the environment does, and no other byte
/// of the line does.
#[test]
fn a_label_takes_a_color_where_it_is_asked_for() -> TestResult {
    let sandbox = Sandbox::new()?;
    let colored = "\x1b[1m\x1b[31merror:\x1b[0m No wiki at: [ROOT]/work/nowhere (missing .wiki/settings.json and _index.md).\n";
    let plain =
        "error: No wiki at: [ROOT]/work/nowhere (missing .wiki/settings.json and _index.md).\n";
    for (color, variables, expected) in [
        ("always", &[][..], colored),
        ("auto", &[("CLICOLOR_FORCE", "1")], colored),
        ("auto", &[], plain),
        ("never", &[("CLICOLOR_FORCE", "1")], plain),
    ] {
        let mut command = sandbox.command(&["read", "x", "--path", "nowhere", "--color", color]);
        command.envs(variables.iter().copied());
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{color} {variables:?}");
        assert_eq!(output.stderr, expected, "{color} {variables:?}");
    }
    Ok(())
}

/// Checks that a failure only the binary has, which v1 never reports, prints
/// each of its causes on a `caused by:` line of its own: the probe's read of
/// a stdin that is a folder.
#[cfg(feature = "probe")]
#[test]
fn a_failure_of_the_binarys_own_prints_each_cause_on_its_own_line() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["_probe"]);
    command.stdin(fs::File::open(sandbox.work())?);
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        output.stderr,
        "error: cannot read from stdin\ncaused by: Is a directory (os error 21)\n"
    );
    Ok(())
}

/// Checks that the narration of `install` quotes its folder on stderr,
/// whatever the environment and `--color` say of color and of the terminal.
#[test]
fn install_quotes_control_characters_in_its_destination() -> TestResult {
    let sandbox = Sandbox::new()?;
    let folder = sandbox.work().join(SEQUENCES);
    fs::create_dir(&folder)?;
    let name = r"\x1b[31mred\x1b[0m \x1b]0;title\x07 bell\x07 unit\x1f del\x7f";
    let expected = format!(
        "Installed wiki -> '{0}/{name}/.claude/skills/wiki'.\n\
         Installed wiki -> '{0}/{name}/.agents/skills/wiki'.\n",
        sandbox.work().display(),
    );
    let environments = [
        &[][..],
        &[("NO_COLOR", "1"), ("CLICOLOR_FORCE", "1"), ("TERM", "dumb")],
        &[("TERM", "xterm-256color")],
    ];
    for variables in environments {
        for color in ["auto", "always", "never"] {
            let mut command = sandbox.command(&["install", "--project", "--color", color]);
            command.current_dir(&folder).envs(variables.iter().copied());
            let output = command.output()?;
            assert_eq!(output.status.code(), Some(0), "{variables:?} {color}");
            assert_eq!(
                String::from_utf8(output.stderr)?,
                expected,
                "{variables:?} {color}"
            );
        }
    }
    Ok(())
}

/// Checks that a path in a resolver notice cannot start a second line or
/// reverse the warning. Its JSON text still names the original path.
#[test]
fn only_stderr_quotes_the_path_in_a_resolver_notice() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = bare_page_wiki(&sandbox)?;
    let name = "odd\nerror: fake\u{202e}";
    let inside = root.join(name);
    fs::create_dir(&inside)?;
    let path = inside.display().to_string();
    let output = sandbox.run(&["lint", "--json", "--path", &path])?;
    assert_eq!(
        output.stderr,
        "warning: '[ROOT]/work/w/odd\\nerror: fake\\u202e': inside the wiki at [ROOT]/work/w; using that root\n"
    );
    let report: serde_json::Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(
        report["notes"][0]["text"],
        format!("[ROOT]/work/w/{name}: inside the wiki at [ROOT]/work/w; using that root")
    );
    Ok(())
}

/// Checks that lint quotes a page name in a note but leaves the name
/// alone in its report, and update quotes the same name in a check.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a bare page before the first command runs"
)]
fn a_note_quotes_the_name_but_the_report_keeps_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = bare_page_wiki(&sandbox)?;
    let name = "reader's\x1b[31m.md";
    let shown = r#""reader's\x1b[31m.md""#;
    fs::write(root.join(name), "Text.\r\n")?;
    for args in [
        &["lint", "--path", "w"][..],
        &["lint", "--path", "w", "--full"],
        &["update", "--path", "w", "--check", "--full"],
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(1), "{output}");
        assert!(output.stderr.contains(shown), "{output}");
        assert!(!output.stderr.contains(name), "{output}");
        assert!(output.stdout.contains(name), "{output}");
    }
    Ok(())
}

/// Checks that a clone cannot forge a line of an index refusal. Each
/// path is quoted independently, including the page an index aliases.
#[test]
fn an_index_refusal_quotes_both_names() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = bare_page_wiki(&sandbox)?;
    let folder = root.join("sub\nerror: fake");
    fs::create_dir(&folder)?;
    fs::rename(root.join("b.md"), root.join("page\tname.md"))?;
    unix::fs::symlink("../page\tname.md", folder.join("_index.md"))?;
    let output = sandbox.run(&["update", "--check", "--path", "w"])?;
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        output.stderr,
        "error: Cannot read 'sub\\nerror: fake/_index.md' (the same file as 'page\\tname.md').\n"
    );
    Ok(())
}

/// Checks that the two streams keep the order of the writes: a check's
/// notices on stderr, then its list on stdout, then its count on stderr.
#[test]
fn the_streams_keep_the_order_of_the_writes() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = bare_page_wiki(&sandbox)?;
    let (mut reader, writer) = io::pipe()?;
    let path = root.display().to_string();
    let mut command = sandbox.command(&["update", "--check", "--path", &path]);
    command
        .env("WIKI_FREEZE_TIME", "2026-01-02T03:04:05Z")
        .stdout(writer.try_clone()?)
        .stderr(writer);
    let mut child = command.spawn()?;
    // The pipe ends only once no process holds its writing end.
    drop(command);
    let mut both = Vec::new();
    reader.read_to_end(&mut both)?;
    assert_eq!(child.wait()?.code(), Some(1));
    assert_eq!(
        String::from_utf8(both)?,
        "warning: WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n\
         Would adopt 1 bare page\n\
         Would add 1 new link\n\
         Would update: b.md\n\
         Would update: _index.md\n\
         \n\
         2 files would change (run without --check to apply).\n",
    );
    Ok(())
}

/// Checks that a run stopped while its write of stdout waits on a full pipe
/// that both streams share writes no line twice, though the pipe is drained
/// once the run has left that write and before it ends: the bytes of a write
/// the run has left are not sent again.
#[test]
fn a_write_left_at_a_signal_is_not_sent_again() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = lines_wiki(&sandbox)?;
    let (mut reader, writer) = io::pipe()?;
    let mut command = sandbox.command(&["match", "needle", "--lines", "--path", &path]);
    command.stdout(writer.try_clone()?).stderr(writer);
    let mut child = command.spawn()?;
    // The pipe ends only once no process holds its writing end.
    drop(command);
    // Once its first bytes are read, the run fills the pipe and waits.
    let mut shown = vec![0; 1];
    reader.read_exact(&mut shown)?;
    thread::sleep(PATIENCE);
    signal::send(&child, "INT")?;
    // The run leaves its write of stdout 250 ms after the signal, flushes
    // what is left of stdout and ends by the signal: the pipe is drained
    // after it has left the write.
    thread::sleep(PATIENCE + PATIENCE / 4);
    reader.read_to_end(&mut shown)?;
    child.wait()?;
    assert_no_line_twice(&shown)
}

/// Checks that a write to a stdout that would block, a non-blocking stream
/// whose reader reads nothing until the run has ended, is the run's failure,
/// worded as Python's buffered writer words it, and that the writes cut short
/// by it send no line twice. The run's text is more than the stream holds, so
/// its writes meet a full stream however slowly it writes, where a reader
/// that reads as the run writes can keep pace with a slow run. The run exits
/// 2, where v1 exits 120 once Python has reported its failed flush of stdout
/// at exit.
#[test]
fn a_stdout_that_would_block_fails_the_run_and_sends_no_line_twice() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = lines_wiki(&sandbox)?;
    let (mut reader, writer) = UnixStream::pair()?;
    writer.set_nonblocking(true)?;
    let mut command = sandbox.command(&["match", "needle", "--lines", "--path", &path]);
    command.stdout(OwnedFd::from(writer)).stderr(Stdio::piped());
    let child = command.spawn()?;
    // The stream ends only once no process holds the run's end.
    drop(command);
    let output = child.wait_with_output()?;
    let mut shown = Vec::new();
    reader.read_to_end(&mut shown)?;
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stderr)?,
        format!(
            "error: [Errno {}] write could not complete without blocking\n",
            libc::EAGAIN
        )
    );
    assert_no_line_twice(&shown)
}

/// Makes a declared wiki in the sandbox's working folder whose one page
/// holds [`LINES`] lines with the word `needle`, and returns its root.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn lines_wiki(sandbox: &Sandbox) -> TestResult<String> {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: w\ndesc: A wiki.\n---\n\n# w\n\n***\n",
    )?;
    let lines: String = (0..LINES).map(|line| format!("needle {line}\n")).collect();
    fs::write(
        root.join("lines.md"),
        format!("---\nname: lines\ndesc: Lines.\n---\n\n# lines\n\n{lines}"),
    )?;
    Ok(root.display().to_string())
}

/// Makes a declared wiki at `w` in the sandbox's working folder, whose
/// index lists none of its one bare page, and returns its root.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn bare_page_wiki(sandbox: &Sandbox) -> TestResult<PathBuf> {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: w\ndesc: A wiki.\n---\n\n# w\n\n***\n",
    )?;
    fs::write(root.join("b.md"), "Text.\n")?;
    Ok(root)
}

/// Checks that no whole line of `shown` appears in it twice.
fn assert_no_line_twice(shown: &[u8]) -> TestResult {
    let text = String::from_utf8_lossy(shown);
    let mut seen = HashSet::new();
    for line in text
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
    {
        anyhow::ensure!(seen.insert(line), "a line appears twice: {line:?}");
    }
    anyhow::ensure!(seen.len() > 1, "the run wrote no line");
    Ok(())
}
