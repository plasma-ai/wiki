//! Tests for the `search` command: its text and JSON forms of the pages
//! found, with the scores, the snippets and the order v1 prints; the tag
//! and the scope; no page found, in each form; the refusals; and a thread
//! pool cut to the limit of open files. Each expected output but the last
//! is v1's on the same wiki.

use std::fs;
use std::os::unix::fs::FileTypeExt as _;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use insta::assert_snapshot;
use test_case::test_case;

use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::spawned::Spawned;

/// The pages of the wiki the tests search: two that hold the word, one
/// with tags, and one that is not UTF-8.
const PAGES: &[(&str, &[u8])] = &[
    (
        "keep.md",
        b"---\nname: keep\ndesc: \"Walrus keeper\"\ntags: [alpha, beta]\n---\n\n\
        # keep\n\nThe walrus sleeps.\n",
    ),
    (
        "notes/other.md",
        b"---\nname: other\ndesc: Other notes\n---\n\n# other\n\n\
        A walrus, a walrus, and   a\tseal.\n",
    ),
    ("notes/bad.md", b"\xff walrus\n"),
];

/// Checks the text form: each page's score and path, and below them its
/// snippet with each run of white space one space, best first; a page that
/// is not UTF-8 is passed over with a notice the first time it is read.
#[test]
fn the_text_form_prints_score_path_and_snippet() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox)?.display().to_string();
    assert_snapshot!(sandbox.run(&["search", "walrus", "--path", &path])?, @"
      0.000  keep.md
             # keep The >>walrus<< sleeps.
      0.000  notes/other.md
             # other A >>walrus<<, a >>walrus<<, and a seal.
    ------- stderr -------
    warning: Skipping notes/bad.md: unreadable, or not valid UTF-8
    ");
    assert_snapshot!(sandbox.run(&["search", "walrus", "--tag", "beta", "--path", &path])?, @"
      0.000  keep.md
             # keep The >>walrus<< sleeps.
    ");
    assert_snapshot!(sandbox.run(&["search", "seal", "--limit", "1", "--path", &path])?, @"
      0.000  notes/other.md
             # other A walrus, a walrus, and a >>seal<<.
    ");
    Ok(())
}

/// SQLite can remove a FIFO beside an empty index or wait on it beside a full one.
#[test_case(false ; "empty")]
#[test_case(true ; "populated")]
fn a_fifo_at_the_rollback_journal_is_refused(warm: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let cache = wiki(&sandbox)?.join(".wiki/cache");
    let args = ["search", "walrus", "--path", "w"];
    if warm {
        assert!(sandbox.run(&args)?.status.success());
    } else {
        fs::create_dir(&cache)?;
        fs::write(cache.join("search.v2.db"), b"")?;
    }
    let journal = cache.join("search.v2.db-journal");
    let made = Command::new("mkfifo").arg(&journal).status()?;
    anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
    let mut command = sandbox.command(&args);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = Spawned::new(command)?.finish()?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8(output.stderr)?.contains("not a regular file"));
    assert!(fs::symlink_metadata(&journal)?.file_type().is_fifo());
    Ok(())
}

/// Checks the JSON form, one object that holds the results and their
/// count, a score written as Python writes a float, and with a scope; and
/// that no page found prints an empty list, with the notice on stderr and
/// exit 1.
#[test]
fn the_json_form_lists_the_pages() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox)?.display().to_string();
    assert_snapshot!(cut_scores(sandbox.run(&["search", "walrus", "--json", "--path", &path])?), @r##"
    {
      "results": [
        {
          "path": "keep.md",
          "snippet": "# keep The >>walrus<< sleeps.",
          "score": 1.956873315363…e-06
        },
        {
          "path": "notes/other.md",
          "snippet": "# other A >>walrus<<, a >>walrus<<, and a seal.",
          "score": 1.340720221606…e-06
        }
      ],
      "summary": {
        "results": 2
      }
    }
    ------- stderr -------
    warning: Skipping notes/bad.md: unreadable, or not valid UTF-8
    "##);
    assert_snapshot!(cut_scores(sandbox.run(&["search", "walrus", "notes", "--json", "--path", &path])?), @r##"
    {
      "results": [
        {
          "path": "notes/other.md",
          "snippet": "# other A >>walrus<<, a >>walrus<<, and a seal.",
          "score": 1.340720221606…e-06
        }
      ],
      "summary": {
        "results": 1
      }
    }
    "##);
    assert_snapshot!(sandbox.run(&["search", "absent", "--json", "--path", &path])?, @r#"
    {
      "results": [],
      "summary": {
        "results": 0
      }
    }
    ------- stderr -------
    No matches found.
    [exit status: 1]
    "#);
    Ok(())
}

/// Checks the refusals, each with exit 2: options that exclude each other,
/// a limit below 1, an empty query, which is refused before the index is
/// read, and a raw query FTS5 cannot parse.
#[test]
fn refusals_exit_2() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = wiki(&sandbox)?.display().to_string();
    let run = |args: &[&str]| {
        let mut argv = vec!["search", "--path", &path];
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(run(&["walrus", "--prefix", "--raw"])?, @"
    ------- stderr -------
    error: Invalid value: --prefix and --raw are mutually exclusive.
    [exit status: 2]
    ");
    assert_snapshot!(run(&["walrus", "--limit", "0"])?, @"
    ------- stderr -------
    error: Invalid value: --limit must be >= 1.
    [exit status: 2]
    ");
    assert_snapshot!(run(&["  "])?, @"
    ------- stderr -------
    error: Please provide a non-empty query.
    [exit status: 2]
    ");
    assert_snapshot!(run(&["walrus OR", "--raw"])?, @r#"
    ------- stderr -------
    warning: Skipping notes/bad.md: unreadable, or not valid UTF-8
    error: Invalid FTS5 query 'walrus OR': fts5: syntax error near ""
    [exit status: 2]
    "#);
    Ok(())
}

/// Checks that a pool `WIKI_THREADS` sizes past the limit of open files is
/// cut to the threads that fit within it, one where the limit leaves room
/// for none, with a warning that names the counts, so the search reads and
/// finds every page: the threads past the limit would fail their reads, and
/// the search pass over those pages.
#[test]
fn a_pool_past_the_limit_of_open_files_is_cut_to_fit() -> TestResult {
    const MANY: usize = 2000;
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(root.join("_index.md"), "# w\n\n***\n")?;
    for page in 0..MANY {
        fs::write(root.join(format!("p{page:04}.md")), "# p\n\nwalrus\n")?;
    }
    let output = sandbox.observe(sandbox.shell(
        "ulimit -S -n 20 && WIKI_THREADS=256 exec \"$0\" search walrus --limit 5000 --path w",
    ))?;
    assert_eq!(
        output.stderr,
        "warning: WIKI_THREADS names 256 threads, but the limit of 20 open files \
        leaves room for 1; running 1\n"
    );
    let found = output
        .stdout
        .split('\n')
        .filter(|line| line.ends_with(".md"))
        .count();
    assert_eq!((output.status.code(), found), (Some(0), MANY));
    Ok(())
}

/// Checks that a page modified after 2262, whose time in nanoseconds is
/// past 64 bits, fails the search with exit 2, as v1 fails it, and is not
/// indexed under a wrong time. macOS stores no time that late.
#[cfg(target_os = "linux")]
#[test]
fn a_page_modified_past_64_bits_of_nanoseconds_exits_2() -> TestResult {
    use std::fs::FileTimes;
    use std::time::Duration;
    use std::time::SystemTime;

    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    // 2300-01-01, in seconds since the epoch.
    let late = SystemTime::UNIX_EPOCH + Duration::from_secs(10_413_792_000);
    let page = fs::File::options().write(true).open(root.join("keep.md"))?;
    page.set_times(FileTimes::new().set_modified(late))?;
    // A file system that stores no time past 2038 keeps another time.
    if page.metadata()?.modified()? != late {
        return Ok(());
    }
    let output = sandbox.run(&["search", "walrus", "--path", &root.display().to_string()])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(
        output
            .stderr
            .contains("cannot index keep.md: its modification time is out of range"),
        "{output}"
    );
    Ok(())
}

/// Cuts the mantissa of each JSON score in `output` to 12 decimals, keeping
/// the exponent as printed: SQLite's BM25 takes the platform's `log`, whose
/// last bit differs between macOS and Linux.
fn cut_scores(mut output: RunOutput) -> RunOutput {
    output.stdout = output
        .stdout
        .split_inclusive('\n')
        .map(|line| {
            let cut = line.split_once("\"score\": ").and_then(|(head, score)| {
                let (mantissa, exponent) = score.split_once('e')?;
                Some((head, mantissa.get(..14).unwrap_or(mantissa), exponent))
            });
            match cut {
                Some((head, mantissa, exponent)) => {
                    format!("{head}\"score\": {mantissa}…e{exponent}")
                }
                None => line.to_owned(),
            }
        })
        .collect();
    output
}

/// Writes the wiki of [`PAGES`] in the sandbox's working folder and returns
/// its root.
fn wiki(sandbox: &Sandbox) -> TestResult<PathBuf> {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: w\ndesc: A wiki.\n---\n\n# w\n\n***\n",
    )?;
    for (name, bytes) in PAGES {
        let path = root.join(name);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(path, bytes)?;
    }
    Ok(root)
}
