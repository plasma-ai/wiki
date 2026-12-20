//! Tests for `match` that the command's tests and v1's do not hold: v1's
//! test that changes the tree in the middle of a run, under v1's name less
//! `test_`, through the stages a run is made of; a page of one very long
//! line; the order of the lines whatever the thread count; and a run asked
//! to stop in the middle of a search, between lines or inside one.

use std::fs;
use std::os::unix::fs as unix_fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::git::Git;
use wiki_core::matching;
use wiki_core::matching::Hit;
use wiki_core::matching::MatchError;
use wiki_core::matching::MatchMode;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;

/// The flag of a run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The code points of the very long line, far past what a page holds.
const LONG_LINE: usize = 1 << 20;

/// The lines of the page an interrupt stops in the middle of.
const MANY_LINES: usize = 4_000;

/// The hit of the page a race test leaves as it is.
const KEPT: (&str, &str) = ("core/keep.md", "Content for keep.");

/// A wiki in a temporary folder, with what a run of `match` takes.
struct Sandbox {
    _guard: TempDir,
    /// The wiki's root, resolved.
    root: PathBuf,
    /// How a run runs git.
    git: Git,
}

impl Sandbox {
    /// Makes a sandbox whose wiki holds `files`, each a path below the root
    /// and its text, beside its settings.
    fn new(files: &[(&str, &str)]) -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("w");
        fs::create_dir_all(root.join(".wiki"))?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        for (name, text) in files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap_or(&root))?;
            fs::write(path, text)?;
        }
        let git = support::git();
        Ok(Self {
            _guard: guard,
            root,
            git,
        })
    }

    /// Makes a sandbox whose wiki holds a folder for each of `folders`, each
    /// with an index and its pages: v1's `_make_wiki` of
    /// `tests/test_core/_helpers.py`, as `update` leaves it.
    fn folders(folders: &[(&str, &[&str])]) -> TestResult<Self> {
        let mut files = vec![(
            "_index.md".to_owned(),
            "---\nname: root\ndesc: The root wiki.\n---\n\n# root\n\n***\n\nRoot overview.\n"
                .to_owned(),
        )];
        for (folder, pages) in folders {
            files.push((
                format!("{folder}/_index.md"),
                format!(
                    "---\nname: {folder}\ndesc: The {folder} section.\n---\n\n# {folder}\n\n\
                    ***\n\nOverview of {folder}.\n"
                ),
            ));
            for page in *pages {
                files.push((
                    format!("{folder}/{page}.md"),
                    format!(
                        "---\nname: {page}\ndesc: The {page} page.\n---\n\n# {page}\n\n\
                        Content for {page}.\n"
                    ),
                ));
            }
        }
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str()))
            .collect();
        Self::new(&files)
    }

    /// Returns the lines the pattern `pattern` finds in the bodies of the
    /// whole wiki.
    fn match_lines(&self, pattern: &str, context: Context<'_>) -> Result<Vec<Hit>, MatchError> {
        self.match_scope(pattern, "", None, context)
    }

    /// Returns the lines the pattern `pattern` finds in the scope `name`, in
    /// the bodies or in the fields `fields` names.
    fn match_scope(
        &self,
        pattern: &str,
        name: &str,
        fields: Option<&[String]>,
        context: Context<'_>,
    ) -> Result<Vec<Hit>, MatchError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let search = matching::compile(&settings, pattern, false)?;
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        matching::match_lines(&mut listing, &search, name, fields, false, context).result
    }
}

/// Checks that a page deleted between the walk that lists it and its read
/// is passed over, and that the other pages still give their lines, as
/// v1's `test_match_survives_page_deleted_mid_scan` holds.
#[test]
fn match_survives_page_deleted_mid_scan() -> TestResult {
    let sandbox = Sandbox::folders(&[("core", &["keep", "doomed"])])?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let search = matching::compile(&settings, "Content for", false)?;
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &sandbox.git,
    );
    let context = support::running();

    let files = listing
        .walk(&RelativePath::root(), context)
        .result?
        .search_files(false);
    fs::remove_file(sandbox.root.join("core/doomed.md"))?;
    let hits = matching::find_lines(&sandbox.root, &files, &search, None, context).result?;
    let paths: Vec<&str> = hits.iter().map(|hit| hit.path.as_str()).collect();
    assert_eq!(paths, ["core/keep.md"]);
    Ok(())
}

/// A change to a page made between the walk that lists it and its read, of a
/// kind v1's routed test does not make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// The page becomes a folder of its name with a page inside.
    PageToFolder,
    /// The page becomes a symlink to another page of the wiki.
    PageToInnerLink,
    /// The page becomes a symlink to a file outside the wiki.
    PageToOuterLink,
    /// The page becomes a symlink to nothing.
    PageToDanglingLink,
    /// The page loses its permissions.
    PageUnreadable,
    /// The page is cut to no bytes.
    PageEmptied,
    /// The page is written again with bytes that are no UTF-8.
    PageNotUtf8,
    /// The page is written again with CR LF line ends.
    PageCrlf,
    /// The page becomes a FIFO.
    PageToFifo,
}

/// Checks that a page changed between the walk that lists it and its
/// read, on one and on four threads, gives v1's outcome: the hits as
/// the read finds the page, or the failure in v1's `OSError` words, with
/// the wiki's root written `<root>`. A FIFO or a folder in the page's place
/// is no regular file, and is refused before its read, as a FIFO's would
/// wait for a writer.
#[test_case(Change::PageToFolder, Err("Cannot read core/changed.md (not a regular file).") ; "a page that becomes a folder of its name")]
#[test_case(Change::PageToInnerLink, Ok(&[("core/changed.md", "Content for keep."), KEPT]) ; "a page that becomes a link inside")]
#[test_case(Change::PageToOuterLink, Ok(&[("core/changed.md", "Content for outside."), KEPT]) ; "a page that becomes a link outside")]
#[test_case(Change::PageToDanglingLink, Ok(&[KEPT]) ; "a page that becomes a dangling link")]
#[test_case(Change::PageUnreadable, Err("[Errno 13] Permission denied: '<root>/core/changed.md'") ; "a page that becomes unreadable")]
#[test_case(Change::PageEmptied, Ok(&[KEPT]) ; "a page cut to no bytes")]
#[test_case(Change::PageNotUtf8, Ok(&[KEPT]) ; "a page given bytes that are no UTF-8")]
#[test_case(Change::PageCrlf, Ok(&[("core/changed.md", "Content for crlf."), KEPT]) ; "a page given CR LF line ends")]
#[test_case(Change::PageToFifo, Err("Cannot read core/changed.md (not a regular file).") ; "a page that becomes a FIFO")]
fn match_survives_a_page_changed_after_the_walk(
    change: Change,
    expected: Result<&[(&str, &str)], &str>,
) -> TestResult {
    for threads in [1, 4] {
        let sandbox = Sandbox::folders(&[("core", &["keep", "changed"])])?;
        let outside = sandbox.root.with_file_name("outside.md");
        let settings = Settings::new(sandbox.root.clone(), Vec::new());
        let search = matching::compile(&settings, "Content for", false)?;
        let mut listing = Listing::new(
            sandbox.root.clone(),
            PatternSource::Settings(&settings),
            &sandbox.git,
        );
        let context = support::running();
        let files = listing
            .walk(&RelativePath::root(), context)
            .result?
            .search_files(false);
        let page = sandbox.root.join("core/changed.md");
        change_page(&page, &outside, change)?;
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()?;
        let found = pool
            .install(|| matching::find_lines(&sandbox.root, &files, &search, None, context).result);
        let root = sandbox.root.display().to_string();
        let found: Result<Vec<(String, String)>, String> = found
            .map(|hits| {
                hits.iter()
                    .map(|hit| (hit.path.as_str().to_owned(), hit.line.clone()))
                    .collect()
            })
            .map_err(|error| error.to_string().replace(&root, "<root>"));
        let expected: Result<Vec<(String, String)>, String> = expected
            .map(|hits| {
                hits.iter()
                    .map(|&(path, line)| (path.to_owned(), line.to_owned()))
                    .collect()
            })
            .map_err(str::to_owned);
        assert_eq!(found, expected, "{change:?} on {threads}");
    }
    Ok(())
}

/// Makes `change` to the page `page`, for
/// [`match_survives_a_page_changed_after_the_walk`]; `outside` is a page
/// outside the wiki.
fn change_page(page: &Path, outside: &Path, change: Change) -> TestResult {
    fs::write(outside, "---\nname: outside\n---\n\nContent for outside.\n")?;
    match change {
        Change::PageToFolder => {
            fs::remove_file(page)?;
            fs::create_dir(page)?;
            fs::write(page.join("inner.md"), "Content for inner.\n")?;
        }
        Change::PageToInnerLink => {
            fs::remove_file(page)?;
            unix_fs::symlink("keep.md", page)?;
        }
        Change::PageToOuterLink => {
            fs::remove_file(page)?;
            unix_fs::symlink(outside, page)?;
        }
        Change::PageToDanglingLink => {
            fs::remove_file(page)?;
            unix_fs::symlink("missing.md", page)?;
        }
        Change::PageUnreadable => fs::set_permissions(page, fs::Permissions::from_mode(0o000))?,
        Change::PageEmptied => fs::write(page, "")?,
        Change::PageNotUtf8 => fs::write(page, b"---\nname: x\n---\n\nContent for \xff.\n")?,
        Change::PageCrlf => fs::write(page, "---\r\nname: x\r\n---\r\n\r\nContent for crlf.\r\n")?,
        Change::PageToFifo => {
            fs::remove_file(page)?;
            support::fifo(page)?;
        }
    }
    Ok(())
}

/// Checks that a page of one very long line is searched whole, by a
/// pattern the automaton runs and by one with a lookaround the
/// backtracking engine runs, with the line's own number.
#[test]
fn a_page_of_one_very_long_line_is_searched_whole() -> TestResult {
    // A word character that is not ASCII sends a spelled `\b` to the
    // backtracking engine.
    let line = format!("{} é needle!", "x".repeat(LONG_LINE));
    let page = format!("---\nname: long\n---\n{line}\n");
    let sandbox = Sandbox::new(&[("long.md", &page)])?;
    for pattern in ["needle!$", r"\bneedle(?=!)", r"(?<=é )needle\b"] {
        let hits = sandbox.match_lines(pattern, support::running())?;
        let found: Vec<(&str, usize, bool)> = hits
            .iter()
            .map(|hit| (hit.path.as_str(), hit.line_number, hit.line == line))
            .collect();
        assert_eq!(found, [("long.md", 4, true)], "{pattern}");
    }
    let hits = sandbox.match_lines(r"\bneedle(?=\?)", support::running())?;
    assert_eq!(hits, []);
    Ok(())
}

/// Checks that the lines come in the walk's order of the files, and each
/// file's in its own order, whether the pool has one thread or several.
#[test]
fn the_lines_come_in_the_walks_order_on_any_pool() -> TestResult {
    let pages: Vec<(String, String)> = (0..64)
        .map(|index| {
            (
                format!("f{}/p{index:02}.md", index % 4),
                format!("# p{index}\n\nhit {index}\nmiss\nhit again\n"),
            )
        })
        .collect();
    let files: Vec<(&str, &str)> = pages
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    let sandbox = Sandbox::new(&files)?;
    let mut expected = Vec::new();
    for folder in 0..4 {
        for index in (folder..64).step_by(4) {
            let path = format!("f{folder}/p{index:02}.md");
            expected.push((path.clone(), 3, format!("hit {index}")));
            expected.push((path, 5, "hit again".to_owned()));
        }
    }
    for threads in [1, 8] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()?;
        let hits = pool.install(|| sandbox.match_lines("^hit", support::running()))?;
        let found: Vec<(String, usize, String)> = hits
            .into_iter()
            .map(|hit| (hit.path.as_str().to_owned(), hit.line_number, hit.line))
            .collect();
        assert_eq!(found, expected, "{threads} threads");
    }
    Ok(())
}

/// Checks that a run asked to stop while it searches a page stops, with the
/// interrupt, where the page is the one file: at the line it has reached,
/// and in the middle of one line the backtracking engine would take ages
/// over, between the rounds of its search. Another thread sets the flag
/// once the search is under way, well before the page's search would end.
/// The filter keeps each line, and the backtracking engine tries each way
/// to split the run of `a` before the lookaround fails.
#[test_case(" q!", MANY_LINES, r"\w*\w* q(?=c)"; "between lines")]
#[test_case("", 1, r"(\w+\s?)+(?<!\w)$"; "inside a line")]
fn a_run_asked_to_stop_in_the_middle_of_a_search_stops(
    tail: &str,
    lines: usize,
    pattern: &str,
) -> TestResult {
    let line = format!("{}{tail}", "a".repeat(40));
    let body = format!("{line}\n").repeat(lines);
    let sandbox = Sandbox::new(&[("long.md", &body)])?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let search = matching::compile(&settings, pattern, false)?;
    let files = [RelativePath::new("long.md")?];
    let stop = AtomicBool::new(false);
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(50));
            stop.store(true, Ordering::Relaxed);
        });
        matching::find_lines(&sandbox.root, &files, &search, None, Context::new(&stop)).result
    });
    assert!(
        matches!(result, Err(MatchError::Interrupted(_))),
        "{result:?}"
    );
    Ok(())
}

/// Checks that a search that cannot finish a line is the run's error, which
/// names the file, where Python's engine answers.
#[test]
fn a_search_that_runs_out_of_its_stack_names_the_file() -> TestResult {
    // The line holds the `b` the line filter asks for, so the pattern
    // itself runs, a round of its repeat for each `a`.
    // A path search must still report this error after its first hit.
    let page = format!("b\n{}b\n", "a".repeat(1_000_001));
    let sandbox = Sandbox::new(&[("deep.md", &page)])?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let search = matching::compile(&settings, "(?:(?=a)a)*b", false)?;
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &sandbox.git,
    );
    let result = matching::match_mode(
        &mut listing,
        &search,
        "",
        None,
        false,
        MatchMode::Paths,
        support::running(),
    )
    .result;
    let Err(error @ MatchError::Search { .. }) = result else {
        anyhow::bail!("not a search error: {result:?}");
    };
    assert_eq!(
        error.to_string(),
        "cannot match the regex '(?:(?=a)a)*b' against a line of deep.md"
    );
    Ok(())
}

/// Checks that a field is searched by the value of each of its lines, as v1
/// reads each: by the key the composed block names on its line, as text
/// with no key on a line of the field the block names no key on, and by
/// the line grammar where the block does not compose; and that a page with
/// no block has no field to search.
#[test]
fn each_line_of_a_field_is_read_as_v1_reads_it() -> TestResult {
    let sandbox = Sandbox::new(&[
        (
            "composed.md",
            "---\nname: composed\ndesc: >\n  desc: folded\n---\n\ndesc: body\n",
        ),
        (
            "grammar.md",
            "---\nname: [grammar\ndesc: desc: plain\n---\n\ndesc: body\n",
        ),
        ("bare.md", "desc: body\n"),
    ])?;
    let desc = [String::from("desc")];
    let hits = sandbox.match_scope("^desc", "", Some(&desc), support::running())?;
    let found: Vec<(&str, usize, &str)> = hits
        .iter()
        .map(|hit| (hit.path.as_str(), hit.line_number, hit.line.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            ("composed.md", 4, "  desc: folded"),
            ("grammar.md", 3, "desc: desc: plain"),
        ]
    );
    Ok(())
}

/// Checks that a field match sees the value alone and reports the original marked line.
#[test_case("page"; "composed")]
#[test_case("[page"; "line grammar")]
fn match_skips_byte_order_marks_before_a_field_key(name: &str) -> TestResult {
    let line = "\u{feff}\u{feff}desc: Kiwi";
    let page = format!("---\nname: {name}\n{line}\n---\n\n# page\n");
    let sandbox = Sandbox::new(&[("page.md", &page)])?;
    let desc = [String::from("desc")];
    let hits = sandbox.match_scope("^Kiwi$", "", Some(&desc), support::running())?;
    let found: Vec<(&str, usize, &str)> = hits
        .iter()
        .map(|hit| (hit.path.as_str(), hit.line_number, hit.line.as_str()))
        .collect();
    assert_eq!(found, [("page.md", 3, line)]);
    let hits = sandbox.match_scope("desc:", "", Some(&desc), support::running())?;
    assert!(hits.is_empty());
    Ok(())
}

/// Checks each failure of a run, with v1's words where v1 words it: a
/// number too long for `int`, a scope that names no folder, a folder the
/// walk cannot list, a page that cannot be read, and an interrupt met as
/// the scope resolves, as the walk lists and before the files are read.
#[test]
fn each_failure_of_a_run_is_its_own() -> TestResult {
    let sandbox = Sandbox::new(&[("page.md", "text\n"), ("shut/page.md", "text\n")])?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());

    let digits = matching::compile(&settings, &format!("a{{{}}}", "9".repeat(5_000)), false);
    assert!(matches!(digits, Err(MatchError::Digits(_))), "{digits:?}");

    let missing = sandbox.match_scope("x", "missing", None, support::running());
    let Err(error @ MatchError::Scope(_)) = missing else {
        anyhow::bail!("not a scope error: {missing:?}");
    };
    assert_eq!(error.to_string(), "Wiki folder not found: 'missing'");

    for name in ["shut", ""] {
        let stopped = sandbox.match_scope("x", name, None, Context::new(&STOPPED));
        assert!(
            matches!(stopped, Err(MatchError::Interrupted(_))),
            "{name:?}: {stopped:?}"
        );
    }
    let search = matching::compile(&settings, "x", false)?;
    let files = [RelativePath::new("page.md")?];
    let stopped =
        matching::find_lines(&sandbox.root, &files, &search, None, Context::new(&STOPPED));
    assert!(
        matches!(stopped.result, Err(MatchError::Interrupted(_))),
        "{:?}",
        stopped.result
    );

    let page = sandbox.root.join("page.md");
    fs::set_permissions(&page, fs::Permissions::from_mode(0o000))?;
    let unread = sandbox.match_lines("x", support::running());
    fs::set_permissions(&page, fs::Permissions::from_mode(0o644))?;
    let Err(error @ MatchError::Read(_)) = unread else {
        anyhow::bail!("not a read error: {unread:?}");
    };
    assert_eq!(
        error.to_string(),
        format!("[Errno 13] Permission denied: '{}'", page.display())
    );

    let shut = sandbox.root.join("shut");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000))?;
    let unlisted = sandbox.match_lines("x", support::running());
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o755))?;
    let Err(error @ MatchError::Walk(_)) = unlisted else {
        anyhow::bail!("not a walk error: {unlisted:?}");
    };
    assert_eq!(
        error.to_string(),
        format!("[Errno 13] Permission denied: '{}'", shut.display())
    );
    Ok(())
}
