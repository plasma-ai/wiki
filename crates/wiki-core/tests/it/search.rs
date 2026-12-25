//! Recovery, ownership and read failures of the on-disk search index.

use std::fs;
use std::io::Read as _;
use std::os::unix;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use rusqlite::Connection;
use rustix::fs::Access;
use rustix::fs::access;
use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::git::Git;
use wiki_core::notice::Notice;
use wiki_core::retrieval;
use wiki_core::retrieval_index::RETRIEVAL_SCHEMA_VERSION;
use wiki_core::search;
use wiki_core::search::Query;
use wiki_core::search::SearchError;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;

const WALRUS: Query<'static> = Query {
    text: "walrus",
    tag: None,
    raw: false,
    prefix: false,
};

/// One searchable page and a cache reserved for the test's database and journals.
struct Wiki {
    _guard: TempDir,
    root: PathBuf,
    database: PathBuf,
    settings: Settings,
    git: Git,
}

impl Wiki {
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("wiki");
        fs::create_dir_all(root.join(".wiki/cache"))?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        fs::write(root.join("ice.md"), "walrus\n")?;
        let database = root.join(".wiki/cache/search.v2.db");
        let settings = Settings::new(root.clone(), Vec::new());
        Ok(Self {
            _guard: guard,
            root,
            database,
            settings,
            git: support::git(),
        })
    }

    fn listing(&self) -> Listing<'_> {
        Listing::new(
            self.root.clone(),
            PatternSource::Settings(&self.settings),
            &self.git,
        )
    }

    /// Searches with a fresh walk and connection.
    fn paths(&self, text: &str) -> Result<Vec<String>, SearchError> {
        let query = Query { text, ..WALRUS };
        let run = search::search(
            &mut self.listing(),
            &self.settings,
            &query,
            "",
            None,
            support::running(),
        );
        Ok(run.result?.into_iter().map(|hit| hit.path).collect())
    }

    /// Checks both the refusal and the original bytes, including the journal mode.
    fn assert_preserved(&self) -> TestResult {
        let original = fs::read(&self.database)?;
        let result = self.paths("walrus");
        assert!(
            matches!(result, Err(SearchError::UnknownDatabase)),
            "{result:?}"
        );
        assert_eq!(fs::read(&self.database)?, original);
        Ok(())
    }
}

/// Checks that rebuilding a partial index restores unchanged pages once and later edits replace them.
#[test_case("DROP TABLE notes_fts"; "full text")]
#[test_case("UPDATE meta SET value = '8'; UPDATE notes_fts SET body = ''"; "old text extraction")]
#[test_case("UPDATE meta SET value = '7'; DROP TABLE notes_fts"; "prior schema without postings")]
#[test_case("DROP TABLE files"; "signatures")]
#[test_case("DELETE FROM files"; "missing signature row")]
#[test_case("DELETE FROM notes_fts"; "missing full text row")]
#[test_case("UPDATE files SET fts_rowid = fts_rowid + 1"; "broken full text reference")]
#[test_case("DROP TABLE meta; DELETE FROM notes_fts"; "metadata")]
#[test_case("DELETE FROM meta; DELETE FROM notes_fts"; "schema version")]
#[test_case("DROP TABLE notes_fts_config"; "configuration")]
#[test_case("DELETE FROM notes_fts_config WHERE k = 'version'"; "FTS version")]
#[test_case("DROP TABLE notes_fts_content"; "content")]
#[test_case("DELETE FROM notes_fts_content"; "match missing its content")]
#[test_case("DROP TABLE notes_fts_data"; "data")]
#[test_case("DROP TABLE notes_fts_idx"; "postings")]
#[test_case("DROP TABLE notes_fts_docsize"; "document sizes")]
fn incomplete_indexes_are_rebuilt_as_a_whole(damage: &str) -> TestResult {
    let wiki = Wiki::new()?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    Connection::open(&wiki.database)?.execute_batch(damage)?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    fs::write(wiki.root.join("ice.md"), "beluga whale\n")?;
    assert!(wiki.paths("walrus")?.is_empty());
    assert_eq!(wiki.paths("beluga")?, ["ice.md"]);
    Ok(())
}

/// Checks that upgrading old signatures restores descriptions missed after byte order marks.
#[test_case("3", true; "signatures without row IDs")]
#[test_case("4", false; "unchanged frontmatter")]
#[test_case("5", true; "missing full text table")]
#[test_case("6", false; "previous signatures")]
#[test_case("6", true; "previous signatures without full text")]
fn a_legacy_index_rereads_unchanged_frontmatter(version: &str, missing: bool) -> TestResult {
    let wiki = Wiki::new()?;
    fs::write(
        wiki.root.join("ice.md"),
        "---\nname: ice\n\u{feff}\u{feff}\u{feff}desc: orbit\n---\nbody\n",
    )?;
    assert_eq!(wiki.paths("orbit")?, ["ice.md"]);
    let index = Connection::open(&wiki.database)?;
    index.execute_batch(
        "DROP TABLE files;
        CREATE TABLE files (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL);
        UPDATE notes_fts SET desc = '';",
    )?;
    let page = fs::metadata(wiki.root.join("ice.md"))?;
    index.execute(
        "INSERT INTO files VALUES ('ice.md', ?, ?)",
        (
            page.mtime() * 1_000_000_000 + page.mtime_nsec(),
            i64::try_from(page.size())?,
        ),
    )?;
    if version != "3" {
        index.execute_batch(
            "ALTER TABLE files ADD COLUMN fts_rowid INTEGER;
            UPDATE files SET fts_rowid = (SELECT rowid FROM notes_fts);",
        )?;
    }
    if missing {
        index.execute_batch("DROP TABLE notes_fts")?;
    }
    index.execute(
        "UPDATE meta SET value = ? WHERE key = 'schema_version'",
        (version,),
    )?;
    drop(index);
    assert_eq!(wiki.paths("orbit")?, ["ice.md"]);
    Ok(())
}

/// Checks that local header or data damage is repaired from the current files.
#[test_case(true; "header")]
#[test_case(false; "data pages")]
fn only_identifiable_damage_allows_replacement(header: bool) -> TestResult {
    let wiki = Wiki::new()?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    let size: u32 =
        Connection::open(&wiki.database)?.query_row("PRAGMA page_size", (), |row| row.get(0))?;
    let mut bytes = fs::read(&wiki.database)?;
    if header {
        bytes[..16].fill(0xff);
    } else {
        bytes[usize::try_from(size)?..].fill(0xff);
    }
    fs::write(&wiki.database, bytes)?;
    fs::write(wiki.root.join("ice.md"), "a seal\n")?;
    assert_eq!(wiki.paths("seal")?, ["ice.md"]);
    assert!(wiki.paths("walrus")?.is_empty());
    Ok(())
}

/// Checks that recovery never unlinks a read-only file through a writable parent.
#[test]
fn a_damaged_read_only_index_is_rebuilt_privately() -> TestResult {
    let wiki = Wiki::new()?;
    let damaged = [0xff; 512];
    fs::write(&wiki.database, damaged)?;
    fs::set_permissions(&wiki.database, fs::Permissions::from_mode(0o444))?;
    if access(&wiki.database, Access::WRITE_OK).is_ok() {
        return Ok(());
    }
    let inode = fs::metadata(&wiki.database)?.ino();
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    assert_eq!(fs::metadata(&wiki.database)?.ino(), inode);
    assert_eq!(fs::read(&wiki.database)?, damaged);
    Ok(())
}

/// Checks that a corrupt header cannot leave the rollback journal orphaned.
#[test]
fn recovery_keeps_a_rollback_journal_with_its_database() -> TestResult {
    let wiki = Wiki::new()?;
    let journal = wiki.database.with_extension("db-journal");
    fs::write(&wiki.database, [0xff; 512])?;
    fs::write(&journal, b"\0keep")?;
    wiki.assert_preserved()?;
    assert_eq!(fs::read(journal)?, b"\0keep");
    Ok(())
}

/// Checks that a damaged catalog cannot establish ownership even when the header is intact.
#[test]
fn an_unreadable_catalog_prevents_replacement() -> TestResult {
    let wiki = Wiki::new()?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    let mut bytes = fs::read(&wiki.database)?;
    // The catalog page type immediately follows SQLite's 100-byte header.
    bytes[100] = 0;
    fs::write(&wiki.database, bytes)?;
    wiki.assert_preserved()
}

/// Checks that similar names, versions and even a real wiki index do not authorize deleting foreign data.
#[test_case(false, "CREATE TABLE files (draft TEXT); INSERT INTO files VALUES ('keep')"; "same table name")]
#[test_case(false, "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT); INSERT INTO meta VALUES ('schema_version', '3')"; "version alone")]
#[test_case(false, "CREATE VIRTUAL TABLE notes_fts USING fts5(body)"; "another full text index")]
#[test_case(false, "CREATE TABLE files (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL);
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
    INSERT INTO meta VALUES ('schema_version', 'external')"; "another tracker")]
#[test_case(false, "CREATE TABLE files (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL, fts_rowid INTEGER);
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
    INSERT INTO meta VALUES ('schema_version', '7')"; "mismatched signature version")]
#[test_case(false, "PRAGMA application_id = 42"; "another application")]
#[test_case(true, "INSERT INTO meta VALUES ('author', 'Ada')"; "foreign metadata")]
#[test_case(true, "CREATE TABLE drafts (body TEXT)"; "foreign table")]
#[test_case(true, "DROP TABLE notes_fts_data; CREATE TABLE notes_fts_data (draft TEXT)"; "foreign backing table")]
#[test_case(true, "CREATE TRIGGER files AFTER DELETE ON files BEGIN SELECT 1; END"; "foreign trigger")]
fn foreign_and_mixed_databases_are_preserved(warm: bool, schema: &str) -> TestResult {
    let wiki = Wiki::new()?;
    if warm {
        assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
        // An incomplete index would ordinarily be rebuilt.
        Connection::open(&wiki.database)?.execute_batch("DELETE FROM meta")?;
    }
    Connection::open(&wiki.database)?.execute_batch(schema)?;
    wiki.assert_preserved()?;
    let log = wiki.database.with_extension("db-wal");
    fs::write(&log, b"")?;
    fs::set_permissions(&log, fs::Permissions::from_mode(0o444))?;
    wiki.assert_preserved()
}

/// Checks that the last SQLite close cannot checkpoint another application's pending writes.
#[test]
fn an_uncheckpointed_foreign_log_survives_the_refusal() -> TestResult {
    let wiki = Wiki::new()?;
    let other = wiki.root.with_file_name("drafts.db");
    let writer = Connection::open(&other)?;
    writer.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE drafts (body TEXT); INSERT INTO drafts VALUES ('keep')")?;
    let pending = fs::read(other.with_extension("db-wal"))?;
    let log = wiki.database.with_extension("db-wal");
    fs::copy(&other, &wiki.database)?;
    fs::write(&log, &pending)?;
    drop(writer);

    wiki.assert_preserved()?;
    assert_eq!(fs::read(log)?, pending);
    Ok(())
}

/// Checks that a new index cannot erase orphaned SQLite files but an empty log is harmless.
#[test_case("db-wal"; "write ahead log")]
#[test_case("db-shm"; "shared memory")]
#[test_case("db-journal"; "rollback journal")]
fn a_nonempty_journal_prevents_creation(extension: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let journal = wiki.database.with_extension(extension);
    fs::write(&journal, b"other data")?;
    assert!(matches!(
        wiki.paths("walrus"),
        Err(SearchError::UnknownDatabase)
    ));
    assert_eq!(fs::read(&journal)?, b"other data");
    assert!(!wiki.database.try_exists()?);
    fs::write(&journal, b"")?;
    if extension != "db-journal" {
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o444))?;
    }
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    Ok(())
}

/// Checks that an untracked cache link permits creation but never disposal of an unknown file.
#[test]
fn a_linked_cache_protects_an_unknown_header() -> TestResult {
    let wiki = Wiki::new()?;
    let cache = wiki.root.join(".wiki/cache");
    let other = wiki.root.with_file_name("elsewhere");
    fs::rename(&cache, &other)?;
    unix::fs::symlink(&other, &cache)?;
    fs::write(&wiki.database, "a draft at the cache path")?;
    wiki.assert_preserved()?;
    fs::write(&wiki.database, b"")?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    Ok(())
}

/// Checks that cancellation stops a wait for creation, recovery or refresh without
/// publishing a new index, rolling back a writer or losing a pending edit.
#[test_case(false, false; "creation")]
#[test_case(true, false; "refresh")]
#[test_case(true, true; "recovery while another search holds the index")]
fn a_locked_refresh_is_interruptible(warm: bool, damaged: bool) -> TestResult {
    let wiki = Wiki::new()?;
    let cache = fs::File::open(wiki.root.join(".wiki/cache"))?;
    let writer = if damaged {
        fs::write(&wiki.database, [0xff; 512])?;
        cache.lock_shared()?;
        None
    } else if warm {
        assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
        let writer = Connection::open(&wiki.database)?;
        writer.execute_batch("BEGIN IMMEDIATE")?;
        Some(writer)
    } else {
        cache.lock()?;
        None
    };
    fs::write(wiki.root.join("ice.md"), "beluga whale\n")?;

    let stop = AtomicBool::new(false);
    let (send, receive) = mpsc::channel();
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            let run = search::search(
                &mut wiki.listing(),
                &wiki.settings,
                &WALRUS,
                "",
                None,
                Context::new(&stop),
            );
            let _ = send.send(run.result);
        });
        let blocked = receive.recv_timeout(Duration::from_millis(200));
        stop.store(true, Ordering::Release);
        let result = receive.recv_timeout(Duration::from_secs(3));
        drop(cache);
        if let Some(writer) = writer {
            writer.execute_batch("ROLLBACK")?;
        }
        assert!(
            matches!(blocked, Err(mpsc::RecvTimeoutError::Timeout)),
            "{blocked:?}"
        );
        Ok::<_, rusqlite::Error>(result)
    })??;
    assert!(
        matches!(result, Err(SearchError::Interrupted(_))),
        "{result:?}"
    );
    assert_eq!(wiki.database.try_exists()?, warm);
    if damaged {
        assert_eq!(fs::read(&wiki.database)?, [0xff; 512]);
    }
    assert_eq!(wiki.paths("beluga")?, ["ice.md"]);
    Ok(())
}

/// Checks that a read-only index with a live writer still returns current results without replacement.
#[test_case("db"; "index")]
#[test_case("db-wal"; "write ahead log")]
#[test_case("db-shm"; "shared memory")]
fn read_only_search_leaves_a_live_index_in_place(extension: &str) -> TestResult {
    let wiki = Wiki::new()?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    let original = fs::read(&wiki.database)?;
    let inode = fs::metadata(&wiki.database)?.ino();
    // Hold this handle until the writer closes. An earlier close would release
    // the process's SQLite locks. Leave a committed change in the log.
    let mut file = fs::File::open(&wiki.database)?;
    let writer = Connection::open(&wiki.database)?;
    writer.execute_batch(
        "UPDATE meta SET value = '4' WHERE key = 'schema_version'; BEGIN IMMEDIATE",
    )?;
    let member = wiki.database.with_extension(extension);
    fs::set_permissions(&member, fs::Permissions::from_mode(0o444))?;
    if access(&member, Access::WRITE_OK).is_ok() {
        return Ok(());
    }
    fs::write(wiki.root.join("ice.md"), "a beluga whale\n")?;
    assert_eq!(wiki.paths("beluga")?, ["ice.md"]);
    assert_eq!(fs::metadata(&wiki.database)?.ino(), inode);
    assert!(fs::metadata(&member)?.permissions().readonly());
    let mut after = Vec::new();
    file.read_to_end(&mut after)?;
    assert_eq!(after, original);
    fs::set_permissions(&member, fs::Permissions::from_mode(0o644))?;
    writer.execute_batch("ROLLBACK")?;
    drop(writer);
    assert_eq!(wiki.paths("beluga")?, ["ice.md"]);
    Ok(())
}

/// Checks that an inaccessible database is kept for the next query.
#[test]
fn an_open_failure_does_not_trigger_corruption_recovery() -> TestResult {
    let wiki = Wiki::new()?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    let original = fs::read(&wiki.database)?;
    fs::set_permissions(&wiki.database, fs::Permissions::from_mode(0o000))?;
    if access(&wiki.database, Access::READ_OK).is_err() {
        let result = wiki.paths("walrus");
        assert!(matches!(result, Err(SearchError::Index(_))), "{result:?}");
    }
    fs::set_permissions(&wiki.database, fs::Permissions::from_mode(0o644))?;
    assert_eq!(fs::read(&wiki.database)?, original);
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    Ok(())
}

/// Checks that replacing a listed page cannot block a read or index an outside file.
#[test_case(false; "fifo")]
#[test_case(true; "symlink")]
fn a_non_file_substituted_after_listing_is_skipped(link: bool) -> TestResult {
    let wiki = Wiki::new()?;
    let swapped = wiki.root.join("swapped.md");
    fs::write(&swapped, "walrus\n")?;
    let mut listing = wiki.listing();
    let context = support::running();
    listing.walk(&RelativePath::root(), context).result?;
    fs::remove_file(&swapped)?;
    if link {
        let outside = wiki.root.with_file_name("elsewhere.md");
        fs::write(&outside, "walrus\n")?;
        unix::fs::symlink(outside, &swapped)?;
    } else {
        support::fifo(&swapped)?;
    }

    let run = search::search(&mut listing, &wiki.settings, &WALRUS, "", None, context);
    let found = run.result?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "ice.md");
    assert!(matches!(run.notices.as_slice(), [Notice::ReadSkip { path }] if path == "swapped.md"));
    Ok(())
}

/// Checks that a warm search stays read-only when a later addition sorts first.
#[test]
fn a_warm_search_matches_signatures_by_path() -> TestResult {
    let wiki = Wiki::new()?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    fs::write(wiki.root.join("bay.md"), "beluga whale\n")?;
    assert_eq!(wiki.paths("beluga")?, ["bay.md"]);

    let writer = Connection::open(&wiki.database)?;
    writer.execute_batch("BEGIN IMMEDIATE")?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    assert_eq!(wiki.paths("beluga")?, ["bay.md"]);
    Ok(())
}

/// Checks that a failed stat preserves the last readable text until the page is known to be gone.
#[test]
fn a_page_that_cannot_be_statted_keeps_its_hit() -> TestResult {
    let wiki = Wiki::new()?;
    let folder = wiki.root.join("notes");
    fs::create_dir(&folder)?;
    fs::write(folder.join("seal.md"), "walrus\n")?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md", "notes/seal.md"]);
    let mut listing = wiki.listing();
    let context = support::running();
    listing.walk(&RelativePath::root(), context).result?;
    // A component that stopped being a directory makes stat fail with
    // ENOTDIR even when the test runs as root.
    fs::rename(&folder, wiki.root.join(".moved"))?;
    fs::write(&folder, b"")?;
    // The page keeps its entry, so even a writer holding the lock need
    // not delay the result.
    let writer = Connection::open(&wiki.database)?;
    writer.execute_batch("BEGIN IMMEDIATE")?;
    let run = search::search(&mut listing, &wiki.settings, &WALRUS, "", None, context);
    writer.execute_batch("ROLLBACK")?;
    assert_eq!(run.result?.len(), 2);
    assert!(
        matches!(run.notices.as_slice(), [Notice::ReadSkip { path }] if path == "notes/seal.md")
    );

    fs::remove_file(&folder)?;
    let run = search::search(&mut listing, &wiki.settings, &WALRUS, "", None, context);
    let found = run.result?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "ice.md");
    assert!(run.notices.is_empty(), "{:?}", run.notices);
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    Ok(())
}

/// Checks that marking pages read-only keeps their existing full-text entries.
#[test]
fn making_pages_read_only_does_not_reindex_them() -> TestResult {
    let wiki = Wiki::new()?;
    fs::write(wiki.root.join("sea.md"), "beluga\n")?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    // The file signatures may change, but the FTS5 index blocks should not.
    let observer = Connection::open(&wiki.database)?;
    let postings = || {
        observer.query_row(
            "SELECT group_concat(hex(block) ORDER BY id) FROM notes_fts_data",
            (),
            |row| row.get::<_, String>(0),
        )
    };
    let original = postings()?;
    for name in ["ice.md", "sea.md"] {
        fs::set_permissions(wiki.root.join(name), fs::Permissions::from_mode(0o444))?;
    }
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    assert_eq!(postings()?, original);

    // The next search should find the refreshed signatures without writing.
    let version = || observer.query_row("PRAGMA data_version", (), |row| row.get::<_, i64>(0));
    let refreshed = version()?;
    assert_eq!(wiki.paths("beluga")?, ["sea.md"]);
    assert_eq!(version()?, refreshed);
    Ok(())
}

/// Checks that a permissions failure is retried without a change to the file's size or time.
#[test]
fn a_transient_read_failure_does_not_cache_an_empty_hit() -> TestResult {
    let wiki = Wiki::new()?;
    let page = wiki.root.join("shut.md");
    fs::write(&page, "walrus\n")?;
    fs::set_permissions(&page, fs::Permissions::from_mode(0o000))?;
    if access(&page, Access::READ_OK).is_ok() {
        return Ok(());
    }
    for _ in 0..2 {
        let mut listing = wiki.listing();
        let run = search::search(
            &mut listing,
            &wiki.settings,
            &WALRUS,
            "",
            None,
            support::running(),
        );
        let found = run.result?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "ice.md");
        assert!(matches!(run.notices.as_slice(), [Notice::ReadSkip { path }] if path == "shut.md"));
    }
    fs::set_permissions(page, fs::Permissions::from_mode(0o644))?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md", "shut.md"]);
    Ok(())
}

/// Checks that interruption and walk failure take precedence over preparing the cache.
#[test]
fn an_incomplete_walk_never_opens_the_index() -> TestResult {
    let wiki = Wiki::new()?;
    let folder = wiki.root.join("notes");
    fs::create_dir(&folder)?;
    let stopped = AtomicBool::new(true);
    for name in ["", "notes"] {
        let mut listing = wiki.listing();
        let run = search::search(
            &mut listing,
            &wiki.settings,
            &WALRUS,
            name,
            None,
            Context::new(&stopped),
        );
        assert!(matches!(run.result, Err(SearchError::Interrupted(_))));
    }
    assert!(!wiki.database.try_exists()?);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000))?;
    if access(&folder, Access::READ_OK).is_err() {
        let result = wiki.paths("walrus");
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755))?;
        assert!(matches!(result, Err(SearchError::Walk(_))), "{result:?}");
        assert!(!wiki.database.try_exists()?);
    }
    Ok(())
}

/// Checks that a blocked cache or database path is reported without replacing the obstruction.
#[test]
fn search_never_replaces_an_obstructed_cache() -> TestResult {
    let wiki = Wiki::new()?;
    let cache = wiki.root.join(".wiki/cache");
    fs::remove_dir(&cache)?;
    fs::write(&cache, b"keep")?;
    assert!(matches!(
        wiki.paths("walrus"),
        Err(SearchError::Cache { .. })
    ));
    assert_eq!(fs::read(&cache)?, b"keep");

    fs::remove_file(&cache)?;
    fs::create_dir(&cache)?;
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o555))?;
    if access(&cache, Access::WRITE_OK).is_err() {
        let result = wiki.paths("walrus");
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o755))?;
        assert!(
            matches!(result, Err(SearchError::Gitignore(_))),
            "{result:?}"
        );
    }
    fs::create_dir(&wiki.database)?;
    assert!(matches!(
        wiki.paths("walrus"),
        Err(SearchError::NotFile { .. })
    ));
    assert!(wiki.database.is_dir());
    Ok(())
}

/// Checks that evidence search recovers a broken full-text reference before the page changes.
#[test]
fn evidence_search_recovers_a_broken_reference() -> TestResult {
    let wiki = Wiki::new()?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    Connection::open(&wiki.database)?.execute("UPDATE files SET fts_rowid = fts_rowid + 1", ())?;
    let report = search::search_evidence(
        &mut wiki.listing(),
        &wiki.settings,
        &WALRUS,
        "",
        None,
        &search::SearchOptions::default(),
        support::running(),
    )
    .result?;
    assert_eq!(report.hits.len(), 1);
    assert_eq!(report.hits[0].path, "ice.md");
    assert_eq!(report.hits[0].passages[0].text, "walrus");
    Ok(())
}

/// A digest mismatch means the indexed offsets may belong to another
/// revision. Keep the stored evidence without attributing live turns to it.
#[test]
fn a_mismatched_page_keeps_the_indexed_passage() -> TestResult {
    let wiki = Wiki::new()?;
    let log = "user: Where is the walrus?\nassistant: On the ice.";
    fs::write(wiki.root.join("ice.md"), log)?;
    let search = || {
        retrieval::search_passages(
            &mut wiki.listing(),
            &wiki.settings,
            &WALRUS,
            "",
            None,
            &retrieval::PassageSearchOptions {
                conversation: true,
                ..Default::default()
            },
            support::running(),
        )
        .result
    };
    let live = search()?;
    assert_eq!(live.hits[0].passages[0].role.as_deref(), Some("mixed"));

    let database = format!(".wiki/cache/retrieval.v{RETRIEVAL_SCHEMA_VERSION}.db");
    Connection::open(wiki.root.join(database))?
        .execute("UPDATE pages SET digest = zeroblob(32)", ())?;
    let cached = search()?;
    let passage = &cached.hits[0].passages[0];
    assert!(passage.role.is_none());
    assert_eq!(passage.text, log);
    assert_eq!(passage.span, live.hits[0].passages[0].span);
    Ok(())
}

/// An orphaned full-text path cannot redirect evidence reads outside the page set.
#[test]
fn evidence_reads_only_the_walked_file_for_a_hit() -> TestResult {
    let wiki = Wiki::new()?;
    assert_eq!(wiki.paths("walrus")?, ["ice.md"]);
    fs::write(
        wiki.root.join(".wiki/private.txt"),
        "walrus and private data\n",
    )?;
    Connection::open(&wiki.database)?
        .execute("UPDATE notes_fts SET path = '.wiki/private.txt'", ())?;
    let report = search::search_evidence(
        &mut wiki.listing(),
        &wiki.settings,
        &WALRUS,
        "",
        None,
        &search::SearchOptions::default(),
        support::running(),
    )
    .result?;
    assert!(report.hits.is_empty());
    Ok(())
}
