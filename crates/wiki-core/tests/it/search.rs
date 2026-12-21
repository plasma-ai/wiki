//! Tests for `search` and the SQLite built into the binary: the index kept
//! level with the pages as they change, in a file of 2.0's own, a page that
//! is not UTF-8, cannot be opened or is swapped for a FIFO after the walk, a
//! corrupt index and others filled again, the fields a page is found by,
//! each failure of a search, the order and the limit of what is found, the
//! scope, and the queries refused.

use std::fs;
use std::num::NonZeroU64;
use std::os::unix;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Barrier;
use std::sync::atomic::AtomicBool;
use std::thread;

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

/// Every reader arriving at an empty cache sees the first index.
#[test]
fn concurrent_first_searches_share_the_index() -> TestResult {
    const READERS: usize = 4;
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    let start = Barrier::new(READERS);
    let search = || {
        start.wait();
        sandbox.paths("walrus")
    };
    thread::scope(|threads| -> TestResult {
        let readers: [_; READERS] = std::array::from_fn(|_| threads.spawn(search));
        for reader in readers {
            assert_eq!(reader.join().expect("the search should finish")?, ["a.md"]);
        }
        Ok(())
    })?;
    sandbox.write("a.md", b"seal\n")?;
    assert!(sandbox.paths("walrus")?.is_empty());
    assert_eq!(sandbox.paths("seal")?, ["a.md"]);
    Ok(())
}

/// Checks that a damaged header or a damaged page below the catalog
/// leaves the search able to rebuild its own index.
#[test_case(true ; "header")]
#[test_case(false ; "data pages")]
fn a_corrupt_index_is_made_anew(header: bool) -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    if header {
        sandbox.write(
            ".wiki/cache/search.v2.db",
            b"no database at all, but long enough to read",
        )?;
    } else {
        assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
        let database = sandbox.root.join(".wiki/cache/search.v2.db");
        let page_size: i64 =
            rusqlite::Connection::open(&database)?
                .query_row("PRAGMA page_size", (), |row| row.get(0))?;
        let page_size = usize::try_from(page_size)?;
        let mut bytes = fs::read(&database)?;
        assert!(bytes.len() > page_size);
        bytes[page_size..].fill(0xff);
        fs::write(database, bytes)?;
    }
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    Ok(())
}

/// A damaged catalog cannot establish that a database belongs to wiki.
#[test]
fn an_unreadable_catalog_is_left_alone() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    let database = sandbox.root.join(".wiki/cache/search.v2.db");
    let mut damaged = fs::read(&database)?;
    // Invalidate the catalog's page type just past the SQLite header.
    damaged[100] = 0;
    fs::write(&database, &damaged)?;
    let error = sandbox.search("walrus", "", None).err().unwrap();
    assert!(matches!(error, SearchError::UnknownDatabase));
    assert!(error.to_string().contains(".wiki/cache/search.v2.db"));
    assert_eq!(fs::read(database)?, damaged);
    Ok(())
}

/// Checks that a database at the cache path stays byte for byte as it was,
/// including its journal mode, when the schema does not identify our index.
#[test_case("CREATE TABLE files (draft TEXT); INSERT INTO files VALUES ('keep')" ; "files")]
#[test_case("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
    INSERT INTO meta VALUES ('schema_version', '3')" ; "a version alone")]
#[test_case("CREATE VIRTUAL TABLE notes_fts USING fts5(body)" ; "another text index")]
#[test_case("CREATE TABLE files (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL);
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
    INSERT INTO meta VALUES ('schema_version', 'external')" ; "another file tracker")]
#[test_case("PRAGMA application_id = 42" ; "another application")]
fn an_unrecognized_database_is_left_alone(schema: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    let cache = sandbox.root.join(".wiki/cache");
    fs::create_dir(&cache)?;
    let database = cache.join("search.v2.db");
    rusqlite::Connection::open(&database)?.execute_batch(schema)?;
    let original = fs::read(&database)?;
    for stale in [false, true] {
        if stale {
            let log = cache.join("search.v2.db-wal");
            fs::write(&log, b"")?;
            fs::set_permissions(log, fs::Permissions::from_mode(0o444))?;
        }
        assert!(matches!(
            sandbox.search("walrus", "", None),
            Err(SearchError::UnknownDatabase)
        ));
        assert_eq!(fs::read(&database)?, original);
    }
    Ok(())
}

/// Checks that even the last close of SQLite leaves another database's
/// uncheckpointed changes in its write-ahead log.
#[test]
fn a_foreign_write_ahead_log_is_left_alone() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    let other = sandbox.root.with_file_name("other.db");
    let connection = rusqlite::Connection::open(&other)?;
    connection.execute_batch(
        "PRAGMA journal_mode=WAL;
        CREATE TABLE files (draft TEXT);
        INSERT INTO files VALUES ('keep');",
    )?;
    let original = fs::read(&other)?;
    let pending = fs::read(other.with_file_name("other.db-wal"))?;
    drop(connection);
    let database = ".wiki/cache/search.v2.db";
    let log = ".wiki/cache/search.v2.db-wal";
    sandbox.write(database, &original)?;
    sandbox.write(log, &pending)?;
    assert!(matches!(
        sandbox.search("walrus", "", None),
        Err(SearchError::UnknownDatabase)
    ));
    assert_eq!(fs::read(sandbox.root.join(database))?, original);
    assert_eq!(fs::read(sandbox.root.join(log))?, pending);
    Ok(())
}

/// Checks that opening a fresh database cannot erase a nonempty companion
/// and that a stale empty log does not block the first search.
#[test_case("-wal" ; "write ahead log")]
#[test_case("-shm" ; "shared memory")]
#[test_case("-journal" ; "rollback journal")]
fn a_journal_without_a_database_is_left_alone(suffix: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    let name = format!(".wiki/cache/search.v2.db{suffix}");
    sandbox.write(&name, b"other data")?;
    let journal = sandbox.root.join(&name);
    assert!(matches!(
        sandbox.search("walrus", "", None),
        Err(SearchError::UnknownDatabase)
    ));
    assert_eq!(fs::read(&journal)?, b"other data");
    if suffix != "-journal" {
        fs::write(&journal, b"")?;
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o444))?;
        assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    }
    Ok(())
}

/// Checks that even a genuine index cannot be rebuilt over unrelated data.
#[test_case("INSERT INTO meta VALUES ('author', 'Ada')" ; "other metadata")]
#[test_case("CREATE TABLE drafts (body TEXT)" ; "another table")]
#[test_case("DROP TABLE notes_fts_data; CREATE TABLE notes_fts_data (draft TEXT)" ; "another backing table")]
#[test_case("CREATE TRIGGER files AFTER DELETE ON files BEGIN SELECT 1; END" ; "a trigger")]
fn a_mixed_database_is_left_alone(extra: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    let database = sandbox.root.join(".wiki/cache/search.v2.db");
    let connection = rusqlite::Connection::open(&database)?;
    connection.execute("DELETE FROM meta", ())?;
    connection.execute_batch(extra)?;
    drop(connection);
    let original = fs::read(&database)?;
    assert!(matches!(
        sandbox.search("walrus", "", None),
        Err(SearchError::UnknownDatabase)
    ));
    assert_eq!(fs::read(&database)?, original);
    Ok(())
}

/// Checks that neither a database nor one of its journals can redirect
/// SQLite's writes, even to a file the corruption retry could discard.
#[test_case("", false ; "database")]
#[test_case("", true ; "hard link")]
#[test_case("-journal", false ; "rollback journal")]
#[test_case("-wal", true ; "write ahead log")]
#[test_case("-shm", false ; "shared memory")]
fn a_linked_database_or_journal_is_left_alone(suffix: &str, hard: bool) -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    let cache = sandbox.root.join(".wiki/cache");
    fs::create_dir(&cache)?;
    let database = cache.join(format!("search.v2.db{suffix}"));
    let other = sandbox.root.with_file_name("other.db");
    rusqlite::Connection::open(&other)?
        .execute_batch("CREATE TABLE files (draft TEXT); INSERT INTO files VALUES ('keep')")?;
    if hard {
        fs::hard_link(&other, &database)?;
    } else {
        unix::fs::symlink(&other, &database)?;
    }
    let original = fs::read(&other)?;
    assert!(matches!(
        sandbox.search("walrus", "", None),
        Err(SearchError::LinkedDatabase)
    ));
    assert_eq!(fs::read(&database)?, original);
    assert_eq!(fs::read(&other)?, original);
    Ok(())
}

/// Checks that a linked cache may hold an empty database, but never gives
/// search permission to discard an unknown file in the target folder.
#[test]
fn a_linked_cache_only_rebuilds_its_own_database() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    let other = sandbox.root.with_file_name("cache");
    fs::create_dir(&other)?;
    unix::fs::symlink(&other, sandbox.root.join(".wiki/cache"))?;
    let database = other.join("search.v2.db");
    let original = b"a draft at the cache path";
    fs::write(&database, original)?;
    assert!(matches!(
        sandbox.search("walrus", "", None),
        Err(SearchError::UnknownDatabase)
    ));
    assert_eq!(fs::read(&database)?, original);
    fs::write(&database, b"")?;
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

/// Another writer may still hold the database when permissions change.
#[test_case("" ; "index")]
#[test_case("-wal" ; "write ahead log")]
#[test_case("-shm" ; "shared memory")]
fn a_read_only_index_stays_in_place(suffix: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n")])?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md"]);
    let cache = sandbox.root.join(".wiki/cache");
    let database = cache.join("search.v2.db");
    let member = cache.join(format!("search.v2.db{suffix}"));
    let writer = rusqlite::Connection::open(&database)?;
    // Commit into the WAL, then keep the next transaction open.
    writer.execute_batch(
        "UPDATE meta SET value = '3' WHERE key = 'schema_version'; BEGIN IMMEDIATE",
    )?;
    let original = fs::metadata(&database)?;
    fs::set_permissions(&member, fs::Permissions::from_mode(0o444))?;
    sandbox.write("b.md", b"walrus too\n")?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md", "b.md"]);
    assert_eq!(fs::metadata(&database)?.ino(), original.ino());
    assert!(fs::metadata(&member)?.permissions().readonly());
    fs::set_permissions(&member, fs::Permissions::from_mode(0o644))?;
    writer.execute_batch("UPDATE meta SET value = '2' WHERE key = 'schema_version'; COMMIT")?;
    drop(writer);
    assert_eq!(sandbox.paths("walrus")?, ["a.md", "b.md"]);
    Ok(())
}

/// An outdated index is rebuilt even when the page did not change.
#[test]
fn an_outdated_index_is_filled_again() -> TestResult {
    let sandbox = Sandbox::new(&[("a.md", b"walrus\n"), ("b.md", b"walrus too\n")])?;
    assert_eq!(sandbox.paths("walrus")?, ["a.md", "b.md"]);
    let database = sandbox.root.join(".wiki/cache/search.v2.db");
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
#[test_case("DROP TABLE meta; DELETE FROM notes_fts" ; "missing metadata")]
#[test_case("DELETE FROM meta; DELETE FROM notes_fts" ; "missing version")]
#[test_case("DROP TABLE notes_fts_config" ; "missing configuration")]
#[test_case("DELETE FROM notes_fts_config WHERE k = 'version'" ; "missing FTS version")]
#[test_case("DROP TABLE notes_fts_content" ; "missing content")]
#[test_case("DROP TABLE notes_fts_data" ; "missing data")]
#[test_case("DROP TABLE notes_fts_idx" ; "missing index")]
#[test_case("DROP TABLE notes_fts_docsize" ; "missing document sizes")]
#[test_case("ALTER TABLE files DROP COLUMN fts_rowid;
    UPDATE meta SET value = '3'; DELETE FROM notes_fts" ; "old signatures")]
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

/// Checks that an unchanged page is indexed again when an older reader
/// missed its description after repeated byte order marks.
#[test]
fn a_version_four_index_picks_up_the_description() -> TestResult {
    let sandbox = Sandbox::new(&[(
        "x.md",
        "---\nname: x\n\u{feff}\u{feff}\u{feff}desc: orbit\n---\nbody\n".as_bytes(),
    )])?;
    assert_eq!(sandbox.paths("orbit")?, ["x.md"]);
    let database = sandbox.root.join(".wiki/cache/search.v2.db");
    rusqlite::Connection::open(database)?.execute_batch(
        "UPDATE notes_fts SET desc = '';
        UPDATE meta SET value = '4' WHERE key = 'schema_version';",
    )?;
    assert_eq!(sandbox.paths("orbit")?, ["x.md"]);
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
/// tags, and a prefix of a word under `prefix`. Byte order marks before
/// the name must not shift the tags field onto its preceding comment.
#[test_case("seal", false ; "the name")]
#[test_case("otter", false ; "the title")]
#[test_case("haddock", false ; "the description")]
#[test_case("kelp", false ; "a heading")]
#[test_case("arctic", false ; "a tag")]
#[test_case("walr", true ; "a prefix")]
fn a_page_is_found_by_each_field(text: &str, prefix: bool) -> TestResult {
    let sandbox = Sandbox::new(&[(
        "a.md",
        "---\n\u{feff}\u{feff}name: seal\ntitle: otter\ndesc: haddock\n# tags\ntags: [arctic]\n---\n\n\
        ## kelp\n\nwalrus\n".as_bytes(),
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
/// walk cannot list, a cache folder that cannot be made or written, and
/// an index that cannot be opened.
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

    let cache = sandbox.root.join(".wiki/cache");
    assert!(!cache.try_exists()?);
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
        matches!(unopened, Some(SearchError::NotFile { .. })),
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
    let query = Query {
        text: "\"bad\ncolumn\x1b\":walrus",
        ..blank
    };
    let error = sandbox.query(&query, "", None, support::running()).err();
    let message = error
        .expect("a bad column should fail the search")
        .to_string();
    assert!(message.contains("no such column"));
    assert!(!message.contains(['\n', '\x1b']), "{message:?}");
    Ok(())
}
