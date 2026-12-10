//! Tests for `search` and the SQLite built into the binary: the index kept
//! level with the pages as they change, a page that cannot be read, a
//! corrupt index, the order and the limit of what is found, the scope, and
//! the queries refused.

use std::fs;
use std::num::NonZeroU64;
use std::path::PathBuf;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::git::Git;
use wiki_core::notice::Notice;
use wiki_core::search;
use wiki_core::search::Query;
use wiki_core::search::SearchError;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;

/// A wiki in a temporary folder, with what a run of `search` takes.
struct Sandbox {
    _guard: TempDir,
    /// The wiki's root, resolved.
    root: PathBuf,
    /// How a run runs git.
    git: Git,
}

/// What one search returned: the path and the score of each page found, and
/// the notices.
struct Searched {
    /// The pages found, best first, by path and score.
    found: Vec<(String, f64)>,
    /// The notices, as their descriptions.
    notices: Vec<String>,
}

impl Sandbox {
    /// Makes a sandbox whose wiki holds `files`, each a path below the root
    /// and its bytes, beside its settings.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made and writes its settings"
    )]
    fn new(files: &[(&str, &[u8])]) -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("w");
        fs::create_dir_all(root.join(".wiki"))?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        let sandbox = Self {
            _guard: guard,
            root,
            git: support::git(),
        };
        for (name, bytes) in files {
            sandbox.write(name, bytes)?;
        }
        Ok(sandbox)
    }

    /// Writes `bytes` to the file `name` below the root.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes and changes the files of the tree it builds"
    )]
    fn write(&self, name: &str, bytes: &[u8]) -> TestResult {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap_or(&self.root))?;
        fs::write(path, bytes)?;
        Ok(())
    }

    /// Searches the wiki for `text`, within `name`, for at most `limit`
    /// pages.
    fn search(&self, text: &str, name: &str, limit: Option<u64>) -> Result<Searched, SearchError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        let query = Query {
            text,
            tag: None,
            prefix: false,
            raw: false,
        };
        let run = search::search(
            &mut listing,
            &settings,
            &query,
            name,
            limit.and_then(NonZeroU64::new),
            support::running(),
        );
        Ok(Searched {
            found: run
                .result?
                .into_iter()
                .map(|page| (page.path, page.score))
                .collect(),
            notices: run.notices.iter().map(Notice::description).collect(),
        })
    }

    /// Returns the paths `search` finds for `text` in the whole wiki.
    fn paths(&self, text: &str) -> TestResult<Vec<String>> {
        Ok(self
            .search(text, "", None)?
            .found
            .into_iter()
            .map(|(path, _)| path)
            .collect())
    }
}

/// Checks that the bundled SQLite makes a full-text table and matches a row of
/// it, which a library built without FTS5 cannot do.
#[test]
fn bundled_sqlite_matches_a_row_of_a_full_text_table() -> TestResult {
    search::check_full_text()?;
    Ok(())
}

/// Checks that each search sees the pages as they are now: a page added,
/// one changed and one removed after the index was filled, and that index
/// pages are never found.
#[test]
fn the_index_follows_the_pages_as_they_change() -> TestResult {
    let sandbox = Sandbox::new(&[
        ("_index.md", b"# w\n\nwalrus listed here\n"),
        ("a.md", b"# a\n\nwalrus\n"),
        ("b.md", b"# b\n\nnothing\n"),
    ])?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    sandbox.write("b.md", b"# b\n\nthe walrus came\n")?;
    sandbox.write("c/d.md", b"# d\n\nwalrus too\n")?;
    fs::remove_file(sandbox.root.join("a.md"))?;
    let mut found = sandbox.paths("walrus")?;
    found.sort();
    assert_eq!(found, ["b.md", "c/d.md"]);
    assert!(sandbox.root.join(".wiki/cache/.gitignore").is_file());
    Ok(())
}

/// Checks that a page that is not UTF-8 is told once, when it is first
/// tried, and again once it changes, and that the pages beside it are found.
#[test]
fn a_page_that_cannot_be_read_is_told_once_until_it_changes() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n"), ("bad.md", b"\xff walrus\n")])?;
    let skip = "Skipping bad.md: unreadable, or not valid UTF-8";
    let first = sandbox.search("walrus", "", None)?;
    assert_eq!(first.notices, [skip]);
    assert_eq!(first.found.len(), 1);
    assert!(sandbox.search("walrus", "", None)?.notices.is_empty());
    sandbox.write("bad.md", b"\xfe\xff walrus walrus\n")?;
    assert_eq!(sandbox.search("walrus", "", None)?.notices, [skip]);
    Ok(())
}

/// Checks that an index that is no database is made anew.
#[test]
fn a_corrupt_index_is_made_anew() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    sandbox.write(
        ".wiki/cache/search.db",
        b"no database at all, but long enough to read",
    )?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    Ok(())
}

/// Checks that pages of one score are ordered by path, so a limit cuts the
/// same ones whatever the order they were written in, and that a scope
/// keeps the pages of its folder and of the folders below it alone.
#[test_case("", Some(2), &["p01.md", "p02.md"] ; "a limit keeps the first by path")]
#[test_case("x", None, &["x/p03.md", "x/y/p04.md"] ; "a scope keeps its subtree")]
#[test_case("x/y", Some(5), &["x/y/p04.md"] ; "a nested scope")]
fn ties_are_ordered_by_path(name: &str, limit: Option<u64>, expected: &[&str]) -> TestResult {
    let sandbox = Sandbox::new(&[
        ("p02.md", b"same\n"),
        ("x/y/p04.md", b"same\n"),
        ("xa/p05.md", b"same\n"),
        ("x/p03.md", b"same\n"),
        ("p01.md", b"same\n"),
    ])?;
    let searched = sandbox.search("same", name, limit)?;
    let paths: Vec<&str> = searched
        .found
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(paths, expected);
    Ok(())
}

/// Checks that a query with no term is refused after the wiki is walked,
/// and that a raw expression FTS5 cannot parse is refused in v1's words.
#[test]
fn queries_fts5_cannot_run_are_refused() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    let error = sandbox.search(" \t ", "", None).err();
    assert!(matches!(error, Some(SearchError::EmptyQuery)), "{error:?}");
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &sandbox.git,
    );
    let query = Query {
        text: "walrus AND",
        tag: Some("t\"x"),
        prefix: false,
        raw: true,
    };
    let run = search::search(
        &mut listing,
        &settings,
        &query,
        "",
        None,
        support::running(),
    );
    let message = run.result.err().map(|error| error.to_string());
    assert_eq!(
        message.as_deref(),
        Some(
            "Invalid FTS5 query '(walrus AND) AND tags:\"t\"\"x\"': fts5: syntax error near \")\""
        )
    );
    Ok(())
}
