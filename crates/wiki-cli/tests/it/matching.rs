//! Tests for the `match` command that v1's tests do not hold: each output
//! form over the files a search reads and passes by, the fields of a
//! block, the hint lines and where they stand against an error, the
//! refusals that differ from v1, and a search that a signal stops,
//! between lines or inside one. Every test of v1's also runs against the
//! binary in the v1 comparison.

use std::ffi::OsStr;
use std::fs;
use std::io::BufRead as _;
use std::io::BufReader;
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::PathBuf;
use std::process::Output;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;
use crate::support::spawned::Spawned;

/// How long a search is given to be under way before SIGINT.
const PATIENCE: Duration = Duration::from_millis(300);

/// The instant the signal tests pin the clock to.
const FROZEN: &str = "2026-01-02T03:04:05Z";

/// The line a run that pins the clock opens stderr with.
const PINNED_CLOCK_NOTICE: &str =
    "warning: WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n";

/// The lines of the page SIGINT stops in the middle of.
const MANY_LINES: usize = 4_000;

/// A pattern the backtracking engine takes time exponential in the length
/// of a run of `a` to answer no for: the filter keeps the run, and the
/// engine tries each way to split it before the look-behind fails.
const ENDLESS: &str = r"(\w+\s?)+(?<!\w)$";

/// A line [`ENDLESS`] would take ages over.
const ENDLESS_LINE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n";

/// The pages of the wiki most tests search: a page with a block, a page
/// that is not UTF-8, a file that is no page with a `---` pair, and one
/// that is no page and not UTF-8.
const PAGES: &[(&str, &[u8])] = &[
    (
        "core/keep.md",
        b"---\nname: keep\ndesc: \"Content for keep\"\ntags: [alpha, beta]\n---\n\n\
        # keep\n\nContent for keep, running.\nA [[link]] here.\n",
    ),
    (
        "notes/other.md",
        b"---\nname: other\ndesc: Lemma about things\n---\n\n# other\n\nThe Lemma holds.\n",
    ),
    ("notes/bad.md", b"\xff\xfe Content\n"),
    ("notes/data.txt", b"---\nContent\r\nname: data\r---\n"),
    ("notes/image.bin", b"\xff\xfe Content"),
];

/// Checks the three forms of the matches: each file once in the walk's
/// order, each line with its number and its text, and each line's number
/// alone. A page that is not UTF-8 is passed over with a notice before
/// them, and a file that is no page is searched whole under `--all`, its
/// line ends read as v1 reads them, and passed over in silence where it is
/// not UTF-8.
#[test]
fn each_form_prints_the_lines_in_the_walks_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox, PAGES)?.display().to_string();
    let run = |args: &[&str]| {
        let mut argv = vec!["match", "Content|Lemma", "--path", &path];
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(run(&[])?, @"
    core/keep.md
    notes/other.md
    ------- stderr -------
    warning: Skipping notes/bad.md: unreadable, or not valid UTF-8
    ");
    assert_snapshot!(run(&["--lines", "-a"])?, @"
    core/keep.md:9: Content for keep, running.
    notes/data.txt:2: Content
    notes/other.md:8: The Lemma holds.
    ------- stderr -------
    warning: Skipping notes/bad.md: unreadable, or not valid UTF-8
    ");
    assert_snapshot!(run(&["--lineno", "notes"])?, @"
    notes/other.md:8
    ------- stderr -------
    warning: Skipping notes/bad.md: unreadable, or not valid UTF-8
    ");
    Ok(())
}

/// Checks that every output mode counts physical lines through a block
/// containing a Unicode separator. The field search matches the decoded
/// value but prints its spelling in the file.
#[test]
fn a_separator_in_a_field_does_not_change_line_numbers() -> TestResult {
    let sandbox = Sandbox::new()?;
    let page = "---\ntitle: Alpha\u{2028}Beta\ndesc: \"\\u004eeedle field\"\n---\n\
                Body needle line\nSecond needle\n";
    let path = wiki(&sandbox, &[("note.md", page.as_bytes())])?
        .display()
        .to_string();
    let run = |args: &[&str]| {
        let mut argv = vec!["match", "needle", "-i", "--path", &path];
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(run(&[])?, @"note.md");
    assert_snapshot!(run(&["--lineno"])?, @"
    note.md:5
    note.md:6
    ");
    assert_snapshot!(run(&["--lines"])?, @"
    note.md:5: Body needle line
    note.md:6: Second needle
    ");
    assert_snapshot!(run(&["-f", "desc"])?, @"note.md");
    assert_snapshot!(run(&["-f", "desc", "--lineno"])?, @"note.md:3");
    assert_snapshot!(run(&["-f", "desc", "--lines"])?, @r#"note.md:3: desc: "\u004eeedle field""#);
    // A hit confined to the block or spanning a newline is no body hit.
    for pattern in ["Alpha", r"line\sSecond"] {
        let output = sandbox.run(&["match", pattern, "--path", &path])?;
        assert_eq!(output.status.code(), Some(1), "{output}");
        assert_eq!(output.stdout, "");
    }
    Ok(())
}

/// Checks that no match is the answer no: `No matches found.` on stderr
/// and exit 1, with nothing on stdout.
#[test]
fn no_match_prints_its_notice_and_exits_1() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox, &[("page.md", b"text\n")])?
        .display()
        .to_string();
    assert_snapshot!(sandbox.run(&["match", "absent", "--path", &path])?, @"
    ------- stderr -------
    No matches found.
    [exit status: 1]
    ");
    Ok(())
}

/// Checks that `--field` searches the value of each line of the fields it
/// names, keys and quotes left out, and prints the line as the file holds
/// it; that the names are stripped; that the body is not searched; and
/// that an empty name, like a file with no block, finds nothing.
#[test]
fn a_field_is_searched_by_its_value() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox, PAGES)?.display().to_string();
    let run = |pattern: &str, field: &str| {
        sandbox.run(&["match", pattern, "-f", field, "--lines", "--path", &path])
    };
    assert_snapshot!(run("^Content for keep$", " desc , tags")?, @r#"
    core/keep.md:3: desc: "Content for keep"
    ------- stderr -------
    warning: Skipping notes/bad.md: unreadable, or not valid UTF-8
    "#);
    assert_snapshot!(run("^name|running", "tags")?, @"
    ------- stderr -------
    warning: Skipping notes/bad.md: unreadable, or not valid UTF-8
    No matches found.
    [exit status: 1]
    ");
    assert_snapshot!(run(".", "")?, @"
    ------- stderr -------
    warning: Skipping notes/bad.md: unreadable, or not valid UTF-8
    No matches found.
    [exit status: 1]
    ");
    Ok(())
}

/// Checks that the hint lines print on stderr before the matches, and
/// before the error of a pattern Python rejects, each once, in v1's order,
/// and that `--quiet` silences them and nothing else.
#[test]
fn the_hint_lines_print_before_the_matches_and_the_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox, &[("page.md", b"[a and [[\n")])?
        .display()
        .to_string();
    assert_snapshot!(sandbox.run(&["match", "[[][a&&b](", "--path", &path])?, @r"
    ------- stderr -------
    hint: An unescaped '[[' opens a character class; match a wikilink with '\[\['.
    hint: A doubled '--', '&&', '~~' or '||' inside a character class is not a set operation; escape each character to match it as written.
    error: Invalid regex '[[][a&&b](': missing ), unterminated subpattern at position 9
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["match", "[[][a&&b]", "--path", &path])?, @r"
    page.md
    ------- stderr -------
    hint: An unescaped '[[' opens a character class; match a wikilink with '\[\['.
    hint: A doubled '--', '&&', '~~' or '||' inside a character class is not a set operation; escape each character to match it as written.
    ");
    assert_snapshot!(sandbox.run(&["match", "[[][a&&b](", "-q", "--path", &path])?, @r"
    ------- stderr -------
    error: Invalid regex '[[][a&&b](': missing ), unterminated subpattern at position 9
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["--quiet", "match", "[[][a&&b]", "--path", &path])?, @"page.md");
    Ok(())
}

/// The parser can repeat a literal line break or escape in a bad range.
#[test]
fn a_bad_range_stays_on_one_line() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox, &[("page.md", b"text\n")])?;
    for pattern in ["[z-\n]", "[z-\x1b]"] {
        let output = sandbox.run(&["match", pattern, "--path", &path.display().to_string()])?;
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stderr.contains("bad character range"));
        assert_eq!(output.stderr.lines().count(), 1);
        assert!(!output.stderr.contains('\x1b'));
    }
    Ok(())
}

/// Checks that a number too long for `int` is the error in place of any
/// hint line, as v1 meets it before its hints.
#[test]
fn a_number_too_long_for_int_is_the_error_in_place_of_the_hints() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox, &[("page.md", b"text\n")])?
        .display()
        .to_string();
    let pattern = format!("[[]a{{{}}}", "9".repeat(5_000));
    assert_snapshot!(sandbox.run(&["match", &pattern, "--path", &path])?, @"
    ------- stderr -------
    error: Exceeds the limit (4300 digits) for integer string conversion: value has 5000 digits; use sys.set_int_max_str_digits() to increase the limit
    [exit status: 2]
    ");
    Ok(())
}

/// A backreference works without `-i`. With it, the command exits 2 and
/// names the unsupported combination in one diagnostic without a hint.
#[test]
fn a_pattern_outside_the_supported_set_is_refused_in_one_line() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox, &[("page.md", b"[aa\n")])?
        .display()
        .to_string();
    assert_snapshot!(sandbox.run(&["match", r"[[](a)\1", "-i", "--path", &path])?, @r"
    ------- stderr -------
    error: '[[](a)\\1' is a regex this engine does not run: unsupported construct: backreference under flag i
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["match", r"[[](a)\1", "--path", &path])?, @r"
    page.md
    ------- stderr -------
    hint: An unescaped '[[' opens a character class; match a wikilink with '\[\['.
    ");
    Ok(())
}

/// Checks that the settings are checked before the pattern is compiled,
/// after the hint lines, as v1 checks them in its engine.
#[test]
fn the_settings_are_checked_after_the_hints_and_before_the_pattern() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[("page.md", b"text\n")])?;
    fs::write(root.join(".wiki/settings.json"), "{\"map\": []}\n")?;
    let path = root.display().to_string();
    assert_snapshot!(sandbox.run(&["match", "[[(", "--path", &path])?, @r"
    ------- stderr -------
    hint: An unescaped '[[' opens a character class; match a wikilink with '\[\['.
    error: The map block must be a JSON object in .wiki/settings.json.
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that `--lines` with `--lineno` is refused before the wiki is
/// found, in v1's words.
#[test]
fn lines_and_lineno_together_are_refused_before_the_wiki_is_found() -> TestResult {
    let sandbox = Sandbox::new()?;
    let missing = sandbox.work().join("missing").display().to_string();
    assert_snapshot!(sandbox.run(&["match", "x", "--lines", "--lineno", "--path", &missing])?, @"
    ------- stderr -------
    error: Invalid value: --lines and --lineno are mutually exclusive.
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that a pattern or a name that is not UTF-8 is refused as a usage
/// error before the command runs, with exit 2 and nothing on stdout, where
/// v1 searches with such a pattern and looks such a name up: the
/// pattern and the name of `match`, and the name of `read`, `map`,
/// `update --check` and `lint`.
#[test]
fn a_pattern_or_a_name_that_is_not_utf8_is_a_usage_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox, &[("page.md", b"two\n")])?;
    let cases: [&[&[u8]]; 6] = [
        &[b"match", b"tw\xffo"],
        &[b"match", b"two", b"\xff"],
        &[b"read", b"pa\xffge"],
        &[b"map", b"pa\xffge"],
        &[b"update", b"pa\xffge", b"--check"],
        &[b"lint", b"pa\xffge"],
    ];
    for args in cases {
        let mut command = sandbox.command(&[]);
        command
            .args(args.iter().map(|arg| OsStr::from_bytes(arg)))
            .arg("--path")
            .arg(&path);
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert_eq!(output.stdout, "");
        assert!(
            output
                .stderr
                .starts_with("error: invalid UTF-8 was detected in one or more arguments\n"),
            "{output}"
        );
    }
    Ok(())
}

/// Checks that SIGINT in the middle of a search ends the run by the signal,
/// with nothing more printed, long before the search of the whole page
/// would end.
#[test]
fn sigint_in_the_middle_of_a_search_ends_the_run_by_the_signal() -> TestResult {
    let sandbox = Sandbox::new()?;
    // The filter keeps every line, and on each the backtracking engine
    // tries each way to split the run of `a` before the lookahead fails.
    let page = format!("{} q!\n", "a".repeat(40)).repeat(MANY_LINES);
    let output = search_until(&sandbox, &page, r"\w*\w* q(?=c)", "INT")?;
    assert_eq!(output.status.signal(), Some(signal::SIGINT));
    assert_eq!(String::from_utf8(output.stderr)?, "");
    assert_eq!(String::from_utf8(output.stdout)?, "");
    Ok(())
}

/// Checks that SIGINT in the middle of the search of one line, which the
/// backtracking engine would take ages over, ends the run by the signal:
/// the run stops between the rounds of the line's search.
#[test]
fn sigint_in_the_middle_of_a_long_line_ends_the_run_by_the_signal() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = search_until(&sandbox, ENDLESS_LINE, ENDLESS, "INT")?;
    assert_eq!(output.status.signal(), Some(signal::SIGINT));
    assert_eq!(String::from_utf8(output.stderr)?, "");
    assert_eq!(String::from_utf8(output.stdout)?, "");
    Ok(())
}

/// Checks that SIGTERM in the middle of the search of one line, which the
/// backtracking engine would take ages over, ends the run by the signal,
/// with nothing more printed. The run ends so with or without a handler; the
/// test shows only that the signal arrived while the run watched for it.
#[test]
fn sigterm_in_the_middle_of_a_long_line_ends_the_run_by_the_signal() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = search_until(&sandbox, ENDLESS_LINE, ENDLESS, "TERM")?;
    assert_eq!(output.status.signal(), Some(signal::SIGTERM));
    assert_eq!(String::from_utf8(output.stderr)?, "");
    assert_eq!(String::from_utf8(output.stdout)?, "");
    Ok(())
}

/// Runs `match` with `pattern` over a wiki whose one page holds `page`,
/// sends it the signal `name` once the search is under way, and returns
/// what the run printed after its first line of stderr and how it ended,
/// which is long before the search would end.
///
/// The run pins the clock, so it opens stderr with the line that says so,
/// which it prints once it watches for signals: a binary built anew takes
/// longer to start than any fixed wait on macOS. The search is then given
/// [`PATIENCE`] to be under way. The run, which would search for ever, is
/// killed however the test ends.
fn search_until(sandbox: &Sandbox, page: &str, pattern: &str, name: &str) -> TestResult<Output> {
    let path = wiki(sandbox, &[("long.md", page.as_bytes())])?
        .display()
        .to_string();
    let mut command = sandbox.command(&["match", pattern, "--path", &path]);
    command
        .env("WIKI_FREEZE_TIME", FROZEN)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut run = Spawned::new(command)?;
    let mut stderr = BufReader::new(
        run.child()
            .stderr
            .take()
            .ok_or_else(|| anyhow::anyhow!("no stderr"))?,
    );
    let mut first = String::new();
    stderr.read_line(&mut first)?;
    assert_eq!(first, PINNED_CLOCK_NOTICE);
    let watched = Instant::now();
    thread::sleep(PATIENCE);
    signal::send(run.child(), name)?;
    let output = run.finish()?;
    let mut rest = Vec::new();
    stderr.read_to_end(&mut rest)?;
    assert!(watched.elapsed() < PATIENCE * 10, "{:?}", watched.elapsed());
    Ok(Output {
        stderr: rest,
        ..output
    })
}

/// Makes a declared wiki at `w` in the sandbox's working folder, with an
/// index and the files `files`, each a path below the root and its bytes,
/// and returns its root.
fn wiki(sandbox: &Sandbox, files: &[(&str, &[u8])]) -> TestResult<PathBuf> {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: w\ndesc: A wiki.\n---\n\n# w\n\n***\n",
    )?;
    for (name, bytes) in files {
        let path = root.join(name);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(path, bytes)?;
    }
    Ok(root)
}
