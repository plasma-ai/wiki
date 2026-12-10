//! Tests for the two streams: what reaches them, in which order, a reader
//! that closes one early, and a reader that stalls.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::io::BufRead as _;
use std::io::BufReader;
use std::io::Read as _;
use std::io::Write as _;
use std::os::fd::OwnedFd;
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
/// separator and a delete, which v1 writes to a pipe as they are.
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
    let mut command = sandbox.command(&["_probe"]);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stdin"))?;
    let request = r#"{"name": "py_repr", "args": {"text": "x"}}"#.to_owned() + "\n";
    // The run ends while requests are still written to it, which then fails.
    let writer = thread::spawn(move || -> io::Result<()> {
        for _ in 0..100_000 {
            stdin.write_all(request.as_bytes())?;
        }
        Ok(())
    });
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line)?;
    assert_eq!(line, "{\"returned\":\"'x'\"}\n");
    let output = child.wait_with_output()?;
    assert!(writer.join().is_ok_and(|written| written.is_err()));
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stderr)?, "");
    Ok(())
}

/// Checks that a reader that has closed stderr leaves a command to run to
/// its end, as v1 1.11 runs one: the lines for stderr are dropped, from the
/// first, stdout takes its lines, and the run exits 0.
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
    let skills = |agent: &str| sandbox.work().join(agent).join("skills/wiki");
    assert_eq!(
        String::from_utf8(output.stdout)?,
        format!(
            "Installed wiki -> {}.\nInstalled wiki -> {}.\n",
            skills(".claude").display(),
            skills(".agents").display()
        )
    );
    assert!(skills(".agents").join("SKILL.md").is_file());
    Ok(())
}

/// Checks that a command that fails or answers no after a reader has closed
/// stderr exits 0, as after a closed stdout, and that a failure whose line
/// is the first write to meet the closed pipe exits 1: `read` of a name
/// that is not there, with the clock's line said first or not, and a check
/// with changes pending, whose notices are dropped and whose list stdout
/// still takes.
#[test_case(&["read", "nosuch"], true, 0, "" ; "a failure after a dropped line")]
#[test_case(&["read", "nosuch"], false, 1, "" ; "a failure whose line meets the pipe")]
#[test_case(&["update", "--check"], false, 0, "Would update: b.md\nWould update: _index.md\n\n2 files would change (run without --check to apply).\n" ; "an answer of no")]
fn a_closed_stderr_sets_the_exit_code_by_how_the_run_ends(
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
/// stderr ends the run as any failure then does: exit 0 where a line for
/// stderr was dropped first, the clock's, and exit 1 where the `Error:` line
/// is the first write to meet the closed pipe.
#[test_case(true, 0 ; "after a dropped line")]
#[test_case(false, 1 ; "whose line meets the pipe")]
fn a_failed_write_to_stdout_after_a_closed_stderr_ends_as_a_failure(
    frozen: bool,
    code: i32,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let readable = sandbox.work().join("readable");
    fs::File::create(&readable)?;
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let mut command = sandbox.command(&["install", "--project"]);
    command.stdout(fs::File::open(&readable)?).stderr(writer);
    if frozen {
        command.env("WIKI_FREEZE_TIME", "2026-01-02T03:04:05Z");
    }
    assert_eq!(command.output()?.status.code(), Some(code));
    Ok(())
}

/// Checks that what the parser answers itself, or the line of a failure,
/// that meets a closed pipe ends the run with exit 1 and nothing else, as
/// v1's parser ends it.
#[test]
fn a_closed_pipe_outside_a_command_exits_1() -> TestResult {
    let sandbox = Sandbox::new()?;
    for (args, freeze_time) in [
        (&["--version"][..], ""),
        (&["--help"], ""),
        (&["install"], "now"),
    ] {
        let (reader, writer) = io::pipe()?;
        drop(reader);
        let mut command = sandbox.command(args);
        command.env("WIKI_FREEZE_TIME", freeze_time);
        if freeze_time.is_empty() {
            command.stdout(writer);
        } else {
            command.stderr(writer);
        }
        let output = command.output()?;
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "{args:?}"
        );
    }
    Ok(())
}

/// Checks that a write to stdout that fails for another reason than a closed
/// pipe is the run's failure: an `Error:` line with the text of the `OSError`
/// v1 prints for it, and exit 2. v1's own status is 120 there, since its exit
/// flush of stdout fails again.
#[cfg(target_os = "linux")]
#[test]
fn a_failed_write_to_stdout_is_an_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["install", "--project"]);
    command.stdout(fs::File::create("/dev/full")?);
    let output = command.output()?;
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stderr)?,
        "Error: [Errno 28] No space left on device\n"
    );
    Ok(())
}

/// Checks that a write to a stdout open for reading alone is the run's
/// failure, as v1 reports it, where std's own handle would report it done,
/// and that the failed line stops the command before its next step, as v1's
/// flushed lines do: `install` places the skill for one agent, fails to name
/// it, and places none for the other. The run prints an `Error:` line and
/// exits 2, where v1's own status is 120.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_stdout_open_for_reading_fails_the_first_line_and_stops_the_command() -> TestResult {
    let sandbox = Sandbox::new()?;
    let readable = sandbox.work().join("readable");
    fs::write(&readable, "")?;
    let mut command = sandbox.command(&["install", "--project"]);
    command.stdout(fs::File::open(&readable)?);
    let output = command.output()?;
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stderr)?,
        "Error: [Errno 9] Bad file descriptor\n"
    );
    assert!(
        sandbox
            .work()
            .join(".claude/skills/wiki/SKILL.md")
            .is_file()
    );
    assert!(!sandbox.work().join(".agents").exists());
    Ok(())
}

/// Checks that the bytes a command prints reach a pipe as they are, escape
/// sequences and control characters included, whatever the environment says
/// of color and of the terminal.
#[test]
fn every_byte_reaches_a_pipe_as_it_is() -> TestResult {
    let sandbox = Sandbox::new()?;
    let folder = sandbox.work().join(SEQUENCES);
    fs::create_dir(&folder)?;
    let expected = format!(
        "Installed wiki -> {0}/.claude/skills/wiki.\nInstalled wiki -> {0}/.agents/skills/wiki.\n",
        folder.display(),
    );
    let environments = [
        &[][..],
        &[("NO_COLOR", "1"), ("CLICOLOR_FORCE", "1"), ("TERM", "dumb")],
        &[("TERM", "xterm-256color")],
    ];
    for variables in environments {
        let mut command = sandbox.command(&["install", "--project"]);
        command.current_dir(&folder).envs(variables.iter().copied());
        let output = command.output()?;
        assert_eq!(output.status.code(), Some(0), "{variables:?}");
        assert_eq!(String::from_utf8(output.stdout)?, expected, "{variables:?}");
    }
    Ok(())
}

/// Checks that the two streams keep the order of the writes: the line that
/// opens stderr comes before the narration on stdout.
#[test]
fn the_streams_keep_the_order_of_the_writes() -> TestResult {
    let sandbox = Sandbox::new()?;
    let (mut reader, writer) = io::pipe()?;
    let mut command = sandbox.command(&["install", "--project"]);
    command
        .env("WIKI_FREEZE_TIME", "2026-01-02T03:04:05Z")
        .stdout(writer.try_clone()?)
        .stderr(writer);
    let mut child = command.spawn()?;
    // The pipe ends only once no process holds its writing end.
    drop(command);
    let mut both = Vec::new();
    reader.read_to_end(&mut both)?;
    assert!(child.wait()?.success());
    let work = sandbox.work();
    assert_eq!(
        String::from_utf8(both)?,
        format!(
            "WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n\
             Installed wiki -> {0}/.claude/skills/wiki.\n\
             Installed wiki -> {0}/.agents/skills/wiki.\n",
            work.display(),
        ),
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
    // The run leaves its write of stdout 250 ms after the signal, then waits
    // up to 250 ms on its write of `Interrupted.`: the pipe is drained there.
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
            "Error: [Errno {}] write could not complete without blocking\n",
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
