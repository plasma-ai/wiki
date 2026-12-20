//! Tests for `search` and the SQLite built into the binary: the index kept
//! level with the pages as they change, in a file of 2.0's own, a page that
//! is not UTF-8, cannot be opened or is swapped for a FIFO after the walk, a
//! corrupt index and others filled again, the fields a page is found by,
//! each failure of a search, the order and the limit of what is found, the
//! scope, and the queries refused.

use std::fs;
use std::num::NonZeroU64;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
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

/// A flag that asks each run to stop at its first check.
static STOPPED: AtomicBool = AtomicBool::new(true);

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
        let query = Query {
            text,
            tag: None,
            prefix: false,
            raw: false,
        };
        self.query(&query, name, limit, support::running())
    }

    /// Runs `query` on the wiki, within `name`, for at most `limit` pages,
    /// under `context`.
    fn query(
        &self,
        query: &Query<'_>,
        name: &str,
        limit: Option<u64>,
        context: Context<'_>,
    ) -> Result<Searched, SearchError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        let run = search::search(
            &mut listing,
            &settings,
            query,
            name,
            limit.and_then(NonZeroU64::new),
            context,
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

/// Checks that the index goes to the file of 2.0, and that v1's index and
/// the files of its write-ahead log are never read, changed or removed: a
/// v1 index that is no database stays as it was.
#[test]
fn the_index_is_kept_in_a_file_of_its_own() -> TestResult {
    let v1: [(&str, &[u8]); 3] = [
        (
            ".wiki/cache/search.db",
            b"no database at all, but long enough to read",
        ),
        (".wiki/cache/search.db-wal", b"no log at all"),
        (".wiki/cache/search.db-shm", b"no shared memory at all"),
    ];
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    for (name, bytes) in v1 {
        sandbox.write(name, bytes)?;
    }
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    for (name, bytes) in v1 {
        assert_eq!(fs::read(sandbox.root.join(name))?, bytes, "{name}");
    }
    assert!(sandbox.root.join(".wiki/cache/search.v2.db").is_file());
    Ok(())
}

/// Checks that a page that is not UTF-8 is told once, when it is first
/// tried, and again once it changes, that the pages beside it are found,
/// and that its record goes with it.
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
    fs::remove_file(sandbox.root.join("bad.md"))?;
    let gone = sandbox.search("walrus", "", None)?;
    assert_eq!((gone.found.len(), gone.notices.len()), (1, 0));
    Ok(())
}

/// Checks that a page whose read fails for a reason that can pass with no
/// change to the page, here a mode it may not be read under, is told on
/// each search, and found once it can be read, its time and size as they
/// were.
#[test]
fn a_page_that_cannot_be_opened_is_found_once_it_can_be() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n"), ("shut.md", b"walrus\n")])?;
    let skip = "Skipping shut.md: unreadable, or not valid UTF-8";
    let shut = sandbox.root.join("shut.md");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000))?;
    for _ in 0..2 {
        let searched = sandbox.search("walrus", "", None)?;
        assert_eq!(searched.notices, [skip]);
        assert_eq!(searched.found.len(), 1);
    }
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o644))?;
    let mut found = sandbox.paths("walrus")?;
    found.sort();
    assert_eq!(found, ["a.md", "shut.md"]);
    Ok(())
}

/// Checks that a page swapped for a FIFO after the walk lists it is skipped
/// with the read notice, as a page that cannot be read is, and that the
/// pages beside it are found: a read of the FIFO would hold the search
/// until a writer came.
///
/// The listing keeps the folder as the first walk read it, so the search's
/// walk lists the page the FIFO took the place of.
#[test]
fn a_page_swapped_for_a_fifo_after_the_walk_is_skipped() -> TestResult {
    let sandbox = Sandbox::new(&[
        ("core/keep.md", b"walrus\n"),
        ("core/swapped.md", b"walrus\n"),
    ])?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &sandbox.git,
    );
    let context = support::running();
    listing.walk(&RelativePath::root(), context).result?;
    let swapped = sandbox.root.join("core/swapped.md");
    fs::remove_file(&swapped)?;
    support::fifo(&swapped)?;
    let query = Query {
        text: "walrus",
        tag: None,
        prefix: false,
        raw: false,
    };
    let run = search::search(&mut listing, &settings, &query, "", None, context);
    let found: Vec<String> = run.result?.into_iter().map(|page| page.path).collect();
    assert_eq!(found, ["core/keep.md"]);
    let notices: Vec<String> = run.notices.iter().map(Notice::description).collect();
    assert_eq!(
        notices,
        ["Skipping core/swapped.md: unreadable, or not valid UTF-8"]
    );
    Ok(())
}

/// Checks that an index that is no database is made anew.
#[test]
fn a_corrupt_index_is_made_anew() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    sandbox.write(
        ".wiki/cache/search.v2.db",
        b"no database at all, but long enough to read",
    )?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    Ok(())
}

/// Checks that a temporary failure to open a healthy index leaves it in
/// place for the next search.
#[test]
fn an_index_that_cannot_be_opened_is_kept() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    let database = sandbox.root.join(".wiki/cache/search.v2.db");
    let original = fs::read(&database)?;
    let permissions = fs::metadata(&database)?.permissions();
    fs::set_permissions(&database, fs::Permissions::from_mode(0o000))?;
    let result = sandbox.search("walrus", "", None);
    fs::set_permissions(&database, permissions)?;
    assert!(matches!(result, Err(SearchError::Index(_))));
    assert_eq!(fs::read(database)?, original);
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    Ok(())
}

/// Checks that an index SQLite cannot write, one beside a write-ahead log
/// another user left, and one of another version are each filled again.
#[test]
fn an_index_that_cannot_serve_is_filled_again() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    let cache = sandbox.root.join(".wiki/cache");
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);

    let database = cache.join("search.v2.db");
    fs::set_permissions(&database, fs::Permissions::from_mode(0o444))?;
    sandbox.write("b.md", b"walrus too\n")?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md", "b.md"]);

    sandbox.write(".wiki/cache/search.v2.db-wal", b"")?;
    fs::set_permissions(
        cache.join("search.v2.db-wal"),
        fs::Permissions::from_mode(0o444),
    )?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md", "b.md"]);

    // Rows emptied under an index of another version are filled again, as
    // the version drops the tables.
    let connection = rusqlite::Connection::open(&database)?;
    connection.execute_batch(
        "DELETE FROM notes_fts; UPDATE meta SET value = '2' WHERE key = 'schema_version';",
    )?;
    drop(connection);
    assert_eq!(sandbox.paths("walrus")?, ["a.md", "b.md"]);
    Ok(())
}

/// Checks that a partial index is rebuilt as a whole, so each unchanged
/// page is found once and the next edit replaces its original row.
#[test_case("DROP TABLE notes_fts" ; "missing full text table")]
#[test_case("DROP TABLE files" ; "missing signatures")]
#[test_case("DELETE FROM meta; DELETE FROM notes_fts" ; "missing version")]
fn an_incomplete_index_is_filled_again(damage: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    let database = sandbox.root.join(".wiki/cache/search.v2.db");
    let connection = rusqlite::Connection::open(database)?;
    connection.execute_batch(damage)?;
    drop(connection);

    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    sandbox.write("a.md", b"beluga whale\n")?;
    assert!(sandbox.paths("walrus")?.is_empty());
    assert_eq!(sandbox.paths("beluga")?, ["a.md"]);
    Ok(())
}

/// Checks that editing and removing pages replaces or drops their indexed
/// full-text rows cleanly without leaving stale hits or orphan rows behind.
#[test]
fn edits_and_removals_leave_no_stale_fts_rows() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"narwhal\n"), ("b.md", b"walrus\n")])?;
    assert_eq!(sandbox.paths("narwhal")?, ["a.md"]);
    assert_eq!(sandbox.paths("walrus")?, ["b.md"]);

    sandbox.write("a.md", b"beluga\n")?;
    fs::remove_file(sandbox.root.join("b.md"))?;
    assert!(sandbox.paths("narwhal")?.is_empty());
    assert!(sandbox.paths("walrus")?.is_empty());
    assert_eq!(sandbox.paths("beluga")?, ["a.md"]);

    let db = rusqlite::Connection::open(sandbox.root.join(".wiki/cache/search.v2.db"))?;
    let fts_count: i64 = db.query_row("SELECT COUNT(*) FROM notes_fts", (), |r| r.get(0))?;
    let files_count: i64 = db.query_row("SELECT COUNT(*) FROM files", (), |r| r.get(0))?;
    assert_eq!(fts_count, 1);
    assert_eq!(files_count, 1);
    Ok(())
}

/// Checks that a page is found by each field of its row: its name and its
/// title where they differ from its stem, its description, a heading, its
/// tags, and a prefix of a word under `prefix`.
#[test_case("seal", false ; "the name")]
#[test_case("otter", false ; "the title")]
#[test_case("haddock", false ; "the description")]
#[test_case("kelp", false ; "a heading")]
#[test_case("arctic", false ; "a tag")]
#[test_case("walr", true ; "a prefix")]
fn a_page_is_found_by_each_field(text: &str, prefix: bool) -> TestResult {
    let sandbox = Sandbox::new(&[(
        "a.md",
        b"---\nname: seal\ntitle: otter\ndesc: haddock\ntags: [arctic]\n---\n\n\
        ## kelp\n\nwalrus\n",
    )])?;
    let query = Query {
        text,
        tag: None,
        prefix,
        raw: false,
    };
    let searched = sandbox.query(&query, "", None, support::running())?;
    let paths: Vec<&str> = searched
        .found
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(paths, ["a.md"]);
    Ok(())
}

/// Checks each failure of a search: a scope that names no folder, an
/// interrupt met as the scope resolves and as the walk lists, a folder the
/// walk cannot list, a field that cannot be read, a cache folder that
/// cannot be made or written, and an index that cannot be opened.
#[test]
fn each_failure_of_a_search_is_its_own() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n"), ("shut/b.md", b"walrus\n")])?;
    let query = Query {
        text: "walrus",
        tag: None,
        prefix: false,
        raw: false,
    };

    let missing = sandbox.search("walrus", "missing", None).err();
    assert_eq!(
        missing.map(|error| error.to_string()).as_deref(),
        Some("Wiki folder not found: 'missing'")
    );
    for name in ["shut", ""] {
        let stopped = sandbox
            .query(&query, name, None, Context::new(&STOPPED))
            .err();
        assert!(
            matches!(stopped, Some(SearchError::Interrupted(_))),
            "{name:?}: {stopped:?}"
        );
    }

    let shut = sandbox.root.join("shut");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000))?;
    let unlisted = sandbox.search("walrus", "", None).err();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o755))?;
    assert!(
        matches!(unlisted, Some(SearchError::Walk(_))),
        "{unlisted:?}"
    );

    // Two byte order marks place each key line on the line above it, which
    // holds no colon, where v1 raises.
    sandbox.write(
        "c.md",
        "---\n\u{feff}\u{feff}a: b\n# c\ntags: [x]\n---\n\nwalrus\n".as_bytes(),
    )?;
    let unread = sandbox.search("walrus", "", None).err();
    assert!(
        matches!(unread, Some(SearchError::ReadField { .. })),
        "{unread:?}"
    );
    fs::remove_file(sandbox.root.join("c.md"))?;

    let cache = sandbox.root.join(".wiki/cache");
    fs::remove_dir_all(&cache)?;
    sandbox.write(".wiki/cache", b"")?;
    let unmade = sandbox.search("walrus", "", None).err();
    assert!(
        matches!(unmade, Some(SearchError::Cache { .. })),
        "{unmade:?}"
    );

    fs::remove_file(&cache)?;
    fs::create_dir(&cache)?;
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o555))?;
    let unwritten = sandbox.search("walrus", "", None).err();
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o755))?;
    assert!(
        matches!(unwritten, Some(SearchError::Gitignore(_))),
        "{unwritten:?}"
    );

    let directory = cache.join("search.v2.db");
    fs::create_dir(&directory)?;
    let unopened = sandbox.search("walrus", "", None).err();
    assert!(
        matches!(unopened, Some(SearchError::Index(_))),
        "{unopened:?}"
    );
    assert!(directory.is_dir());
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
    let blank = Query {
        text: " \n",
        tag: None,
        prefix: false,
        raw: true,
    };
    let error = sandbox.query(&blank, "", None, support::running()).err();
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
