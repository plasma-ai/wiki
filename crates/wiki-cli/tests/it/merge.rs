//! Tests for the `_merge` command, the git merge driver.
//!
//! Each test lays out the three copies git hands a driver beside a wiki in
//! the working folder, where git runs one, and runs the command as git's
//! registration does: `wiki _merge %O %A %B %L %P`. The merged text and the
//! exit code are v1's for the same files.

use std::env;
use std::fs;
use std::io;
use std::iter;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;

use test_case::test_case;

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

/// Writes a wiki at `w` in the working folder, then `files` over it, and
/// the three copies of a merge in the working folder.
fn lay_out(sandbox: &Sandbox, files: &[(&str, &str)], sides: [&[u8]; 3]) -> TestResult {
    let work = sandbox.work();
    fs::create_dir_all(work.join("w/.wiki"))?;
    fs::write(work.join("w/.wiki/settings.json"), "{}\n")?;
    for (path, text) in files {
        fs::write(work.join(path), text)?;
    }
    for (name, bytes) in [".base", ".ours", ".theirs"].iter().zip(sides) {
        fs::write(work.join(name), bytes)?;
    }
    Ok(())
}

/// Writes a wiki at `w` in the working folder, and the three copies of a
/// merge, then runs the driver on them for `pathname` with the marker size
/// `size`, and returns the run and the merged text.
fn merge(
    sandbox: &Sandbox,
    files: &[(&str, &str)],
    sides: [&str; 3],
    size: &str,
    pathname: &str,
) -> TestResult<(RunOutput, String)> {
    lay_out(sandbox, files, sides.map(str::as_bytes))?;
    let run = sandbox.run(&["_merge", ".base", ".ours", ".theirs", size, pathname])?;
    Ok((run, fs::read_to_string(sandbox.work().join(".ours"))?))
}

/// Writes to the sandbox's home a stand-in `git` that runs the shell
/// `script`, and returns the `PATH` that finds it first.
fn stub_git(sandbox: &Sandbox, script: &str) -> TestResult<String> {
    let bin = sandbox.home().join("bin");
    fs::create_dir_all(&bin)?;
    let program = bin.join("git");
    fs::write(&program, format!("#!/bin/sh\n{script}\n"))?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    Ok(format!("{}:/usr/bin:/bin", bin.display()))
}

/// Checks that a page the wiki manages takes the later `updated` stamp on
/// both sides before git's text merge, so two edits in different lines
/// merge clean, whether or not the repository ignores the whole wiki.
#[test_case("w/p.md", &[]; "a pathname")]
#[test_case("./w/p.md", &[]; "a pathname that opens with a dot folder")]
#[test_case("w/p.md", &[(".gitignore", "w/\n")]; "a wiki the repository ignores")]
fn a_managed_page_merges_over_settled_stamps(pathname: &str, files: &[(&str, &str)]) -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let base = page("2025-01-01T00:00:00Z", &[]);
    let ours = page("2025-02-01T00:00:00Z", &[(0, "ours")]);
    let theirs = page("2025-03-01T00:00:00Z", &[(5, "theirs")]);
    let (run, merged) = merge(&sandbox, files, [&base, &ours, &theirs], "7", pathname)?;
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

/// The side with repeated marks before the opener keeps its authored edit.
#[test]
fn an_index_keeps_an_edit_after_repeated_byte_order_marks() -> TestResult {
    let sandbox = Sandbox::new()?;
    let base = "---\nname: w\ndesc: Base.\n---\n\n# w\n\n***\n\nNotes.\n";
    let ours = base.replace("Notes.", "Our notes.");
    let theirs = format!(
        "\u{feff}\u{feff}{}",
        base.replace("Base.", "Their description.")
    );
    let (run, merged) = merge(&sandbox, &[], [base, &ours, &theirs], "7", "w/_index.md")?;
    assert_eq!(run.status.code(), Some(0), "{run}");
    assert_eq!(merged, ours.replace("Base.", "Their description."));
    Ok(())
}

/// Keep an authored correction to created and just one copy of the later stamp.
#[test]
fn an_index_merge_settles_marked_fields() -> TestResult {
    let sandbox = Sandbox::new()?;
    let marks = "\u{feff}\u{feff}";
    let base = format!(
        "---\nname: w\n{marks}created: 2026-01-02T00:00:00Z\n\
         updated: 2026-01-03T00:00:00Z\n---\n\n# w\n\n***\n\nNotes.\n"
    );
    let ours = base.replace("Notes.", "Our notes.");
    let theirs = format!(
        "---\nname: |-\n{marks}  w\ncreated: 2026-01-01T00:00:00Z\n\
         {marks}updated: 2026-01-04T00:00:00Z\n---\n\n# w\n\n***\n\nNotes.\n"
    );
    let (run, merged) = merge(&sandbox, &[], [&base, &ours, &theirs], "7", "w/_index.md")?;
    assert_eq!(run.status.code(), Some(0), "{run}");
    assert_eq!(
        merged,
        "---\nname: w\ncreated: 2026-01-01T00:00:00Z\n\
         updated: 2026-01-04T00:00:00Z\n---\n\n# w\n\n***\n\nOur notes.\n"
    );
    Ok(())
}

/// Checks that a pathname that reads as a help flag is merged, not
/// answered with help, whatever global options come before the command: a
/// help page would exit 0 with nothing merged, which git takes for a clean
/// merge.
#[test_case(&[] ; "alone")]
#[test_case(&["--color", "never"] ; "after a global option and its value")]
#[test_case(&["-q", "--color=always"] ; "after global options")]
fn a_pathname_like_a_help_flag_is_merged(globals: &[&str]) -> TestResult {
    let sandbox = Sandbox::new()?;
    for pathname in ["-h", "--help", "-x"] {
        lay_out(&sandbox, &[], [b"a\n", b"b\n", b"c\n"])?;
        let mut args = globals.to_vec();
        args.extend(["_merge", ".base", ".ours", ".theirs", "7", pathname]);
        let run = sandbox.run(&args)?;
        let merged = fs::read(sandbox.work().join(".ours"))?;
        assert_eq!(run.status.code(), Some(1), "{pathname}");
        assert_eq!(run.stdout, "", "{pathname}");
        assert_eq!(
            merged, b"<<<<<<< ours\nb\n=======\nc\n>>>>>>> theirs\n",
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

/// Stamps on an unmanaged file are left to the text merge.
#[test_case("w/f.txt", &[]; "a file that is not markdown")]
#[test_case("w/.d/p.md", &[]; "a name that opens with a dot")]
#[test_case("w/x.md", &[("w/.wiki/settings.json", r#"{"exclude": {"patterns": ["x.md"]}}"#)]; "an excluded page")]
#[test_case("w/ignored.md", &[(".gitignore", "ignored.md\n")]; "an ignored page")]
fn stamps_are_left_to_the_text_merge(pathname: &str, files: &[(&str, &str)]) -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let base = page("2025-01-01T00:00:00Z", &[]);
    let ours = page("2025-02-01T00:00:00Z", &[(0, "ours")]);
    let theirs = page("2025-03-01T00:00:00Z", &[(5, "theirs")]);
    let (run, merged) = merge(&sandbox, files, [&base, &ours, &theirs], "7", pathname)?;
    assert_eq!(run.status.code(), Some(1), "{run}");
    let conflict = "<<<<<<< ours\nupdated: 2025-02-01T00:00:00Z\n=======\nupdated: 2025-03-01T00:00:00Z\n>>>>>>> theirs\n";
    assert_eq!(
        merged,
        page("2025-02-01T00:00:00Z", &[(0, "ours"), (5, "theirs")])
            .replace("updated: 2025-02-01T00:00:00Z\n", conflict)
    );
    Ok(())
}

/// Checks that a side that cannot be rewritten in place keeps its stamp,
/// and the merge runs on the sides as they are.
#[test]
fn a_side_that_cannot_be_restamped_is_merged_as_it_is() -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, &[], [b"", b"", b""])?;
    let sides = sandbox.work().join("sides");
    fs::create_dir(&sides)?;
    let base = page("2025-01-01T00:00:00Z", &[]);
    let ours = page("2025-02-01T00:00:00Z", &[(0, "ours")]);
    let theirs = page("2025-03-01T00:00:00Z", &[(5, "theirs")]);
    for (name, text) in [("base", &base), ("ours", &ours), ("theirs", &theirs)] {
        fs::write(sides.join(name), text)?;
    }
    fs::set_permissions(&sides, fs::Permissions::from_mode(0o555))?;
    let run = sandbox.run(&[
        "_merge",
        "sides/base",
        "sides/ours",
        "sides/theirs",
        "7",
        "w/p.md",
    ]);
    fs::set_permissions(&sides, fs::Permissions::from_mode(0o755))?;
    assert_eq!(run?.status.code(), Some(1));
    assert!(
        fs::read_to_string(sides.join("ours"))?
            .contains("<<<<<<< ours\nupdated: 2025-02-01T00:00:00Z\n")
    );
    Ok(())
}

/// The rows of the ours side of the index merges below: a row past theirs'.
const OURS_ROWS: &[&str] = &["[[a|a]]: a", "[[z|z]]: z"];

/// The rows of the theirs side of the index merges below, which the index
/// merge appends below ours' rows.
const THEIRS_ROWS: &[&str] = &["[[a|a]]: a", "[[b|b]]: b"];

/// Checks what the driver leaves of an index merge as the script merged
/// it, as v1 leaves it: a side that is not UTF-8 is neither restamped nor
/// brought to form, nor is an index of a wiki with a hook; a timestamp
/// policy the settings refuse leaves the stamps, while the rows take
/// update's order; and a merge already in form is kept.
#[test_case(&[], OURS_ROWS, THEIRS_ROWS, [b"Notes.", b"N\xff", b"Notes."], "2025-02-01T00:00:00Z", &["[[a|a]]: a", "[[z|z]]: z", "[[b|b]]: b"], b"N\xff"; "ours not utf-8")]
#[test_case(&[], OURS_ROWS, THEIRS_ROWS, [b"Notes.", b"Notes.", b"N\xff"], "2025-02-01T00:00:00Z", &["[[a|a]]: a", "[[z|z]]: z", "[[b|b]]: b"], b"N\xff"; "theirs not utf-8")]
#[test_case(&[("w/.wiki/wiki.py", "raise SystemExit(3)\n")], OURS_ROWS, THEIRS_ROWS, [b"Notes."; 3], "2025-02-01T00:00:00Z", &["[[a|a]]: a", "[[z|z]]: z", "[[b|b]]: b"], b"Notes."; "a wiki with a hook")]
#[test_case(&[("w/.wiki/settings.json", r#"{"timestamp": {"timezone": "No/Such_Zone"}}"#)], OURS_ROWS, THEIRS_ROWS, [b"Notes."; 3], "2025-02-01T00:00:00Z", &["[[a|a]]: a", "[[b|b]]: b", "[[z|z]]: z"], b"Notes."; "a refused timestamp policy")]
#[test_case(&[], THEIRS_ROWS, OURS_ROWS, [b"Notes.", b"Notes.", b"Theirs."], "2025-03-01T00:00:00Z", &["[[a|a]]: a", "[[b|b]]: b", "[[z|z]]: z"], b"Theirs."; "a merge in form")]
fn an_index_merge_keeps_what_the_driver_cannot_settle(
    files: &[(&str, &str)],
    ours_rows: &[&str],
    theirs_rows: &[&str],
    notes: [&[u8]; 3],
    updated: &str,
    rows: &[&str],
    merged_notes: &[u8],
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let side = |updated: &str, rows: &[&str], notes: &[u8]| {
        let mut bytes = index(updated, rows).replace("Notes.\n", "").into_bytes();
        bytes.extend_from_slice(notes);
        bytes.push(b'\n');
        bytes
    };
    let base = side("2025-01-01T00:00:00Z", &["[[a|a]]: a"], notes[0]);
    let ours = side("2025-02-01T00:00:00Z", ours_rows, notes[1]);
    let theirs = side("2025-03-01T00:00:00Z", theirs_rows, notes[2]);
    lay_out(&sandbox, files, [&base, &ours, &theirs])?;
    let run = sandbox.run(&["_merge", ".base", ".ours", ".theirs", "7", "w/_index.md"])?;
    assert_eq!(run.status.code(), Some(0), "{run}");
    assert_eq!(
        fs::read(sandbox.work().join(".ours"))?,
        side(updated, rows, merged_notes)
    );
    Ok(())
}

/// Checks that the exit code of the merge program reaches git as it is, as
/// v1 passes it on: a merge a signal ended exits 256 less the signal, and
/// a merge that prints to stdout keeps its code when the reader closed
/// stdout. The program is a stand-in `git`.
#[test]
fn the_merge_programs_exit_code_reaches_git() -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, &[], [b"a\n", b"b\n", b"c\n"])?;
    let args = ["_merge", ".base", ".ours", ".theirs", "7", "f.md"];
    let mut command = sandbox.command(&args);
    command.env("PATH", stub_git(&sandbox, "kill -TERM $$")?);
    assert_eq!(sandbox.observe(command)?.status.code(), Some(241));
    let path = stub_git(&sandbox, "echo merged\nexit 1")?;
    let mut command = sandbox.command(&args);
    command.env("PATH", &path);
    let open = sandbox.observe(command)?;
    assert_eq!(
        (open.status.code(), open.stdout.as_str()),
        (Some(1), "merged\n")
    );
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let mut command = sandbox.command(&args);
    command.env("PATH", &path).stdout(writer);
    assert_eq!(command.output()?.status.code(), Some(1));
    Ok(())
}

/// Git must stop the merge if no program could produce a result.
#[test_case("f.md", "git"; "no git")]
#[test_case("w/_index.md", "bash"; "no bash")]
fn a_merge_program_that_cannot_start_fails_the_merge(pathname: &str, program: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, &[], [b"a\n", b"b\n", b"c\n"])?;
    let mut command = sandbox.command(&["_merge", ".base", ".ours", ".theirs", "7", pathname]);
    command.env("PATH", sandbox.home());
    let run = sandbox.observe(command)?;
    assert_eq!(run.status.code(), Some(255), "{run}");
    let message = format!("error: [Errno 2] No such file or directory: '{program}'\n");
    assert_eq!(run.stderr, message);
    assert_eq!(fs::read(sandbox.work().join(".ours"))?, b"b\n");
    Ok(())
}

/// Ctrl-C while git runs stops the merge with nothing written.
#[test]
fn an_interrupt_stops_the_merge() -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, &[], [b"a\n", b"b\n", b"c\n"])?;
    let mut command = sandbox.command(&["_merge", ".base", ".ours", ".theirs", "7", "w/p.md"]);
    command.env("PATH", stub_git(&sandbox, "kill -INT $PPID\nsleep 5")?);
    assert_eq!(
        sandbox.observe(command)?.to_string(),
        "[signal: 2 (SIGINT)]\n"
    );
    assert_eq!(fs::read_to_string(sandbox.work().join(".ours"))?, "b\n");
    Ok(())
}

/// Checks that a `--` before the arguments is dropped, as click drops the
/// first one, so the merge runs on the five arguments after it.
#[test]
fn a_double_dash_before_the_arguments_is_dropped() -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, &[], [b"a\n", b"b\n", b"c\n"])?;
    let run = sandbox.run(&["_merge", "--", ".base", ".ours", ".theirs", "7", "f.md"])?;
    assert_eq!(run.status.code(), Some(1), "{run}");
    Ok(())
}

/// Checks that a reader that closed stderr leaves the merge's exit code as
/// it is: the driver refuses a binary file with a line on stderr and
/// a failure, which must never become a clean merge.
#[test]
fn a_closed_stderr_keeps_the_merges_exit_code() -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, &[], [b"a\0\n", b"b\0\n", b"c\0\n"])?;
    let args = ["_merge", ".base", ".ours", ".theirs", "7", "f.bin"];
    let open = sandbox.run(&args)?;
    assert!(open.stderr.contains("Cannot merge binary files"), "{open}");
    assert_ne!(open.status.code(), Some(0));
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let mut command = sandbox.command(&args);
    command.stderr(writer);
    assert_eq!(command.output()?.status.code(), open.status.code());
    Ok(())
}

/// Settling the stamps would erase a NUL on the earlier stamp's line.
/// A NUL in the body, even past git's binary probe, leaves both stamps
/// untouched too.
#[test_case("w/p.md", 0, false; "a page whose base holds one")]
#[test_case("w/p.md", 1, false; "a page whose ours holds one")]
#[test_case("w/p.md", 1, true; "a page whose earlier stamp holds one")]
#[test_case("w/p.md", 2, false; "a page whose theirs holds one")]
#[test_case("f.md", 2, false; "a file outside the wiki whose theirs holds one")]
#[test_case("w/_index.md", 0, false; "an index whose base holds one")]
#[test_case("w/_index.md", 1, false; "an index whose ours holds one")]
#[test_case("w/_index.md", 1, true; "an index whose earlier stamp holds one")]
#[test_case("w/_index.md", 2, false; "an index whose theirs holds one")]
fn a_side_with_a_nul_byte_is_a_conflict_that_keeps_ours(
    pathname: &str,
    binary: usize,
    stamp: bool,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let rows: [&[&str]; 3] = [&["[[a|a]]: a"], OURS_ROWS, THEIRS_ROWS];
    let edits: [&[(usize, &str)]; 3] = [&[], &[(0, "ours")], &[(5, "theirs")]];
    let side = |at: usize, updated: &str| {
        let mut text = if pathname.ends_with("_index.md") {
            index(updated, rows[at])
        } else {
            page(updated, edits[at])
        };
        if at == binary {
            if stamp {
                text = text.replace("Z\n", "Z\0\n");
            } else {
                if binary == 0 {
                    text.push_str(&"x".repeat(8192));
                }
                text.push_str("\0\n");
            }
        }
        text
    };
    let base = side(0, "2025-01-01T00:00:00Z");
    let mut stamps = ["2025-02-01T00:00:00Z", "2025-03-01T00:00:00Z"];
    if binary == 0 {
        stamps.swap(0, 1);
    }
    let ours = side(1, stamps[0]);
    let theirs = side(2, stamps[1]);
    lay_out(
        &sandbox,
        &[],
        [&base, &ours, &theirs].map(|text| text.as_bytes()),
    )?;
    let run = sandbox.run(&["_merge", ".base", ".ours", ".theirs", "7", pathname])?;
    assert_eq!(run.status.code(), Some(1), "{run}");
    let named = [".base", ".ours", ".theirs"][binary];
    assert!(
        run.stderr
            .contains(&format!("error: Cannot merge binary files: {named}\n")),
        "{run}"
    );
    for (name, text) in [(".base", base), (".ours", ours), (".theirs", theirs)] {
        assert_eq!(fs::read(sandbox.work().join(name))?, text.into_bytes());
    }
    Ok(())
}

/// An input the driver cannot read stops git's merge.
#[test]
fn a_missing_input_fails_the_merge() -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, &[], [b"base\n", b"ours\n", b"theirs\n"])?;
    let run = sandbox.run(&["_merge", ".base", ".ours", ".missing", "7", "w/p.md"])?;
    assert_eq!(run.status.code(), Some(255), "{run}");
    assert!(run.stderr.contains(".missing"), "{run}");
    assert_eq!(fs::read(sandbox.work().join(".ours"))?, b"ours\n");
    Ok(())
}

/// A write failure stops git's merge instead of reporting a conflict.
#[test_case("w/p.md"; "a page")]
#[test_case("w/_index.md"; "an index")]
fn a_read_only_destination_fails_the_merge(pathname: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let ours = b"# w\n\n***\n\nours\n";
    lay_out(
        &sandbox,
        &[],
        [b"# w\n\n***\n\nbase\n", ours, b"# w\n\n***\n\ntheirs\n"],
    )?;
    let destination = sandbox.work().join(".ours");
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o444))?;
    let bin = sandbox.home().join("bin");
    fs::create_dir(&bin)?;
    unix::fs::symlink("/bin/bash", bin.join("bash"))?;
    let mut command = sandbox.command(&["_merge", ".base", ".ours", ".theirs", "7", pathname]);
    // put the system's bash ahead of the PATH the sandbox passes on
    let inherited: Vec<_> = command
        .get_envs()
        .filter(|&(name, _)| name == "PATH")
        .filter_map(|(_, value)| value)
        .flat_map(env::split_paths)
        .collect();
    command.env("PATH", env::join_paths(iter::once(bin).chain(inherited))?);
    let run = sandbox.observe(command)?;
    assert_eq!(run.status.code(), Some(255), "{run}");
    assert!(run.stderr.contains(".ours"), "{run}");
    assert_eq!(fs::read(destination)?, ours);
    Ok(())
}

/// A failed git must not leave an empty region in place of authored text.
#[test_case("w/_index.md", 126; "git cannot run")]
#[test_case("w/_index.md", 127; "git is missing")]
#[test_case("w/_index.md", 128; "git fails on an index")]
#[test_case("w/p.md", 128; "git fails on a page")]
fn the_driver_fails_when_git_produces_no_merge(pathname: &str, status: u8) -> TestResult {
    let sandbox = Sandbox::new()?;
    let base = "---\nname: w\ndesc: Base.\n---\n\n# w\n\n***\n\nNotes.\n";
    let ours = base.replace("Notes.", "Our notes.");
    let theirs = base.replace("Notes.", "Their notes.");
    lay_out(
        &sandbox,
        &[],
        [base.as_bytes(), ours.as_bytes(), theirs.as_bytes()],
    )?;
    let mut command = sandbox.command(&["_merge", ".base", ".ours", ".theirs", "7", pathname]);
    command.env("PATH", stub_git(&sandbox, &format!("exit {status}"))?);
    let run = sandbox.observe(command)?;
    assert_eq!(run.status.code(), Some(255), "{run}");
    assert_eq!(fs::read(sandbox.work().join(".ours"))?, ours.as_bytes());
    Ok(())
}

/// Checks that the merge driver reads no `WIKI_THREADS`: a value a public
/// command refuses still lets the merge run and pass its exit code on.
#[test]
fn the_merge_reads_no_thread_count() -> TestResult {
    let sandbox = Sandbox::new()?;
    for value in ["0", "abc"] {
        lay_out(&sandbox, &[], [b"a\n", b"b\n", b"c\n"])?;
        let mut command = sandbox.command(&["_merge", ".base", ".ours", ".theirs", "7", "f.md"]);
        command.env("WIKI_THREADS", value);
        let run = sandbox.observe(command)?;
        assert_eq!(run.status.code(), Some(1), "{value:?}: {run}");
        assert_eq!(run.stderr, "", "{value:?}");
        assert_eq!(
            fs::read_to_string(sandbox.work().join(".ours"))?,
            "<<<<<<< ours\nb\n=======\nc\n>>>>>>> theirs\n",
            "{value:?}"
        );
    }
    Ok(())
}
