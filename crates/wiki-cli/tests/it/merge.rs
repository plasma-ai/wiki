//! Tests for the `_merge` command, the git merge driver.
//!
//! Each test lays out the three copies git hands a driver beside a wiki in
//! the working folder, where git runs one, and runs the command as git's
//! registration does: `wiki _merge %O %A %B %L %P`. The merged text and the
//! exit code are v1's for the same files.

use std::fs;
use std::io;

use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;

/// The body of the page each test merges, six lines.
const BODY: [&str; 6] = ["one", "two", "three", "four", "five", "six"];

/// Returns a page stamped `updated`, its body [`BODY`] with the lines
/// `edits` replaced.
fn page(updated: &str, edits: &[(usize, &str)]) -> String {
    let mut body = BODY;
    for &(at, line) in edits {
        body[at] = line;
    }
    format!(
        "---\ntitle: P\nupdated: {updated}\n---\n\n# P\n\n{}\n",
        body.join("\n")
    )
}

/// Returns an index named `w` with the rows `rows`, stamped `updated`.
fn index(updated: &str, rows: &[&str]) -> String {
    let rows: String = rows.iter().map(|row| format!("{row}\n\n")).collect();
    format!("---\nname: w\nupdated: {updated}\n---\n\n# w\n\n{rows}***\n\nNotes.\n")
}

/// Writes a wiki at `w` in the working folder, and the three copies of a
/// merge, then runs the driver on them for `pathname` with the marker size
/// `size`, and returns the run and the merged text.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files a merge starts from, and reads the merged bytes as they are"
)]
fn merge(
    sandbox: &Sandbox,
    files: &[(&str, &str)],
    sides: [&str; 3],
    size: &str,
    pathname: &str,
) -> TestResult<(RunOutput, String)> {
    let work = sandbox.work();
    fs::create_dir_all(work.join("w/.wiki"))?;
    fs::write(work.join("w/.wiki/settings.json"), "{}\n")?;
    for (path, text) in files {
        fs::write(work.join(path), text)?;
    }
    for (name, text) in [".base", ".ours", ".theirs"].iter().zip(sides) {
        fs::write(work.join(name), text)?;
    }
    let run = sandbox.run(&["_merge", ".base", ".ours", ".theirs", size, pathname])?;
    Ok((run, fs::read_to_string(work.join(".ours"))?))
}

/// Checks that a page the wiki manages takes the later `updated` stamp on
/// both sides before git's text merge, so two edits in different lines
/// merge clean.
#[test]
fn a_managed_page_merges_over_settled_stamps() -> TestResult {
    let sandbox = Sandbox::new()?;
    let base = page("2025-01-01T00:00:00Z", &[]);
    let ours = page("2025-02-01T00:00:00Z", &[(0, "ours")]);
    let theirs = page("2025-03-01T00:00:00Z", &[(5, "theirs")]);
    let (run, merged) = merge(&sandbox, &[], [&base, &ours, &theirs], "7", "w/p.md")?;
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(
        merged,
        page("2025-03-01T00:00:00Z", &[(0, "ours"), (5, "theirs")])
    );
    Ok(())
}

/// Checks that a conflict passes git's exit code on, with each side labeled
/// and the markers of the size git asks for.
#[test]
fn a_conflict_passes_the_merges_exit_code_on() -> TestResult {
    let sandbox = Sandbox::new()?;
    let base = page("2025-01-01T00:00:00Z", &[]);
    let ours = page("2025-02-01T00:00:00Z", &[(2, "ours")]);
    let theirs = page("2025-03-01T00:00:00Z", &[(2, "theirs")]);
    let (run, merged) = merge(&sandbox, &[], [&base, &ours, &theirs], "9", "w/p.md")?;
    assert_eq!(run.status.code(), Some(1));
    let conflict = "<<<<<<<<< ours\nours\n=========\ntheirs\n>>>>>>>>> theirs\n";
    assert_eq!(
        merged,
        page("2025-03-01T00:00:00Z", &[]).replace("three\n", conflict)
    );
    Ok(())
}

/// Checks that an index takes the index merge, whose clean result gets the
/// row order `update` writes: the row only theirs holds, appended below
/// ours' rows by the merge, moves to its place.
#[test]
fn an_index_merge_takes_updates_row_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    let base = index("2025-01-01T00:00:00Z", &["[[a|a]]: a", "[[c|c]]: c"]);
    let ours = index(
        "2025-03-01T00:00:00Z",
        &["[[a|a]]: a", "[[c|c]]: c", "[[z|z]]: z"],
    );
    let theirs = index(
        "2025-02-01T00:00:00Z",
        &["[[a|a]]: a", "[[c|c]]: c", "[[b|b]]: b"],
    );
    let (run, merged) = merge(&sandbox, &[], [&base, &ours, &theirs], "7", "w/_index.md")?;
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(
        merged,
        index(
            "2025-03-01T00:00:00Z",
            &["[[a|a]]: a", "[[b|b]]: b", "[[c|c]]: c", "[[z|z]]: z"],
        )
    );
    Ok(())
}

/// Checks that a pathname that reads as a help flag is merged, not
/// answered with help: a help page would exit 0 with nothing merged, which
/// git takes for a clean merge.
#[test]
fn a_pathname_like_a_help_flag_is_merged() -> TestResult {
    let sandbox = Sandbox::new()?;
    for pathname in ["-h", "--help", "-x"] {
        let (run, merged) = merge(&sandbox, &[], ["a\n", "b\n", "c\n"], "7", pathname)?;
        assert_eq!(run.status.code(), Some(1), "{pathname}");
        assert_eq!(run.stdout, "", "{pathname}");
        assert_eq!(
            merged, "<<<<<<< ours\nb\n=======\nc\n>>>>>>> theirs\n",
            "{pathname}"
        );
    }
    Ok(())
}

/// Checks that a wiki with a hook is merged with none of the wiki's steps,
/// as v1 merges one whose hook it refuses: the stamps are left as they
/// are, so they conflict.
#[test]
fn a_wiki_with_a_hook_takes_the_text_merge() -> TestResult {
    let sandbox = Sandbox::new()?;
    let base = page("2025-01-01T00:00:00Z", &[]);
    let ours = page("2025-02-01T00:00:00Z", &[(0, "ours")]);
    let theirs = page("2025-03-01T00:00:00Z", &[(5, "theirs")]);
    let hook = [("w/.wiki/wiki.py", "raise SystemExit(3)\n")];
    let (run, merged) = merge(&sandbox, &hook, [&base, &ours, &theirs], "7", "w/p.md")?;
    assert_eq!(run.status.code(), Some(1));
    assert!(merged.contains("<<<<<<< ours\nupdated: 2025-02-01T00:00:00Z\n"));
    Ok(())
}

/// Checks that a reader that closed stderr leaves the merge's exit code as
/// it is: git's text merge refuses a binary file with a line on stderr and
/// a failure, which must never become a clean merge.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the three copies of a binary file"
)]
#[test]
fn a_closed_stderr_keeps_the_merges_exit_code() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    for (name, bytes) in [
        (".base", b"a\0\n"),
        (".ours", b"b\0\n"),
        (".theirs", b"c\0\n"),
    ] {
        fs::write(work.join(name), bytes)?;
    }
    let args = ["_merge", ".base", ".ours", ".theirs", "7", "f.bin"];
    let open = sandbox.run(&args)?;
    assert!(open.stderr.contains("Cannot merge binary files"), "{open}");
    assert_ne!(open.status.code(), Some(0));
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let mut command = sandbox.command(&args);
    command.stderr(writer);
    let closed = command.output()?;
    assert_eq!(closed.status.code(), open.status.code());
    Ok(())
}

/// Checks that the merge driver reads no `WIKI_THREADS`: a value a public
/// command refuses still lets the merge run and pass its exit code on.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files a merge starts from, and reads the merged bytes as they are"
)]
#[test]
fn the_merge_reads_no_thread_count() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    for value in ["0", "abc"] {
        for (name, text) in [(".base", "a\n"), (".ours", "b\n"), (".theirs", "c\n")] {
            fs::write(work.join(name), text)?;
        }
        let mut command = sandbox.command(&["_merge", ".base", ".ours", ".theirs", "7", "f.md"]);
        command.env("WIKI_THREADS", value);
        let run = sandbox.observe(command)?;
        assert_eq!(run.status.code(), Some(1), "{value:?}: {run}");
        assert_eq!(run.stderr, "", "{value:?}");
        assert_eq!(
            fs::read_to_string(work.join(".ours"))?,
            "<<<<<<< ours\nb\n=======\nc\n>>>>>>> theirs\n",
            "{value:?}"
        );
    }
    Ok(())
}
