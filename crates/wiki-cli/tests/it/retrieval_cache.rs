//! File safety and freshness of the passage index and saved snapshots.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Stdio;

use rustix::fs::Access;
use rustix::fs::access;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::PASSAGE_INDEX;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::snapshot_file;
use crate::support::retrieval::wiki;
use crate::support::spawned::Spawned;

const PASSAGES: &[&str] = &["search", "walrus", "--unit", "passage"];

/// Publishes a snapshot and returns the ID printed for later queries.
fn snapshot(sandbox: &Sandbox) -> TestResult<String> {
    let saved = sandbox.run(&["update", "--snapshot"])?;
    assert!(saved.status.success(), "{saved}");
    Ok(saved
        .stdout
        .strip_suffix('\n')
        .expect("snapshot ID")
        .to_owned())
}

/// Checks that a page index lock lets retrieval refresh and publish a snapshot.
#[test]
fn the_page_and_passage_indexes_use_independent_locks() -> TestResult {
    let sandbox = wiki(&[("sea.md", "walrus\n")])?;
    let cache = sandbox.work().join(".wiki/cache");
    fs::create_dir(&cache)?;
    let page_lock = fs::File::open(cache)?;
    page_lock.try_lock()?;
    for args in [PASSAGES, &["update", "--snapshot"]] {
        let mut command = sandbox.command(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let output = Spawned::new(command)?.finish()?;
        assert!(output.status.success(), "{output:?}");
    }
    Ok(())
}

/// Checks that blank lines and a large single line cannot duplicate a hit across passages.
#[test_case(&"\n".repeat(16 * 1024), "walrus"; "wide paragraph gaps")]
#[test_case(&"entry\n".repeat(20), &format!("walrus {}", "z".repeat(32 * 1024 - 100)); "long line")]
fn overlap_is_bounded_in_live_and_saved_passages(margin: &str, line: &str) -> TestResult {
    let body = format!("start\n{margin}{line}\n{margin}end\n");
    let sandbox = wiki(&[("sea.md", &body)])?;
    let live = document(&sandbox, PASSAGES)?;
    assert_eq!(live["summary"]["candidates"], 1);
    let id = snapshot(&sandbox)?;
    let saved = document(&sandbox, &["search", "walrus", "--snapshot", &id])?;
    assert_eq!(saved, live);
    Ok(())
}

/// Each retrieval command checks the index it will write, including its journals.
#[test_case(&["search", "ice", "--unit", "passage"], ""; "passage search")]
#[test_case(&["map", "--entities"], "-wal"; "entity map")]
#[test_case(&["map", "--topics"], "-shm"; "topic map")]
#[test_case(&["update", "--rebuild-retrieval"], "-journal"; "rebuild")]
fn a_tracked_link_cannot_redirect_a_retrieval_write(args: &[&str], suffix: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::create_dir(root.join(".wiki/cache"))?;
    let file = format!(".wiki/cache/{PASSAGE_INDEX}{suffix}");
    let target = sandbox.home().join("data");
    fs::write(&target, "private")?;
    unix::fs::symlink(target, root.join(&file))?;
    sandbox.git(&root, &["add", "-f", &file])?;
    sandbox.assert_refused(
        sandbox.command(args),
        &[&format!("{file} is a symlink git tracks")],
    )
}

/// Checks that a directory link blocks publishing a snapshot and leaves live queries usable.
#[test_case(true, "redirect is a symlink git tracks"; "tracked link behind an alias")]
#[test_case(false, "linked snapshot directory"; "local link")]
fn a_linked_snapshot_directory_blocks_only_snapshot_access(
    tracked: bool,
    reason: &str,
) -> TestResult {
    let sandbox = wiki(&[("sea.md", "walrus\n")])?;
    let root = sandbox.work();
    fs::create_dir(root.join(".wiki/cache"))?;
    let snapshots = root.join(".wiki/cache/snapshots");
    if tracked {
        sandbox.git(&root, &["init", "-q"])?;
        unix::fs::symlink(sandbox.home(), root.join("redirect"))?;
        unix::fs::symlink(root.join("redirect"), snapshots)?;
        sandbox.git(&root, &["add", "redirect"])?;
    } else {
        unix::fs::symlink(sandbox.home(), snapshots)?;
    }
    sandbox.assert_refused(sandbox.command(&["update", "--snapshot"]), &[reason])?;
    sandbox.assert_refused(
        sandbox.command(&["search", "walrus", "--snapshot", &"a".repeat(64)]),
        &[reason],
    )?;
    assert_eq!(paths(&document(&sandbox, PASSAGES)?), ["sea.md"]);
    Ok(())
}

/// Checks that a link can move the whole cache, but never an individual snapshot.
#[test]
fn a_saved_snapshot_cannot_point_outside_its_directory() -> TestResult {
    let sandbox = wiki(&[("sea.md", "walrus\n")])?;
    // The directory name stays literal when SQLite opens a file by URI.
    let cache = sandbox.home().join("notes?archive#1%20");
    fs::create_dir(&cache)?;
    unix::fs::symlink(&cache, sandbox.work().join(".wiki/cache"))?;
    let id = snapshot(&sandbox)?;
    let query = ["search", "walrus", "--snapshot", &id];
    assert_eq!(paths(&document(&sandbox, &query)?), ["sea.md"]);

    let file = cache.join("snapshots").join(snapshot_file(&id));
    let target = sandbox.home().join("data");
    fs::rename(&file, &target)?;
    unix::fs::symlink(target, file)?;
    sandbox.assert_refused(sandbox.command(&query), &["linked"])
}

/// Building a new cache cannot consume a stranded journal or replace a file.
#[test_case(&format!("{PASSAGE_INDEX}-wal"), "unexpected SQLite journal"; "orphaned log")]
#[test_case("snapshots", "not a directory"; "file in place of snapshot directory")]
fn a_snapshot_preserves_unrelated_files(name: &str, reason: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let cache = sandbox.work().join(".wiki/cache");
    fs::create_dir(&cache)?;
    fs::write(cache.join(name), "private")?;
    sandbox.assert_refused(sandbox.command(&["update", "--snapshot"]), &[reason])
}

/// Checks that a rebuild leaves another SQLite database and its journals intact.
#[test_case(false; "database alone")]
#[test_case(true; "database with side files")]
fn a_retrieval_rebuild_cannot_claim_the_page_index(journals: bool) -> TestResult {
    let sandbox = wiki(&[("sea.md", "walrus\n")])?;
    assert_eq!(
        paths(&document(&sandbox, &["search", "walrus"])?),
        ["sea.md"]
    );
    let cache = sandbox.work().join(".wiki/cache");
    fs::rename(cache.join("pages.db"), cache.join(PASSAGE_INDEX))?;
    if journals {
        fs::write(cache.join(format!("{PASSAGE_INDEX}-wal")), [])?;
        fs::write(
            cache.join(format!("{PASSAGE_INDEX}-shm")),
            vec![b'x'; 32 * 1024],
        )?;
    }
    sandbox.assert_refused(
        sandbox.command(&["update", "--rebuild-retrieval"]),
        &["unrecognized"],
    )
}

/// Checks that SQLite cannot consume an unrelated file beside a valid index.
#[test_case("-wal"; "unrecognized log")]
#[test_case("-shm"; "orphaned shared memory")]
#[test_case("-journal"; "rollback journal")]
fn a_passage_query_preserves_unrelated_journals(suffix: &str) -> TestResult {
    let sandbox = wiki(&[("sea.md", "walrus\n")])?;
    assert_eq!(paths(&document(&sandbox, PASSAGES)?), ["sea.md"]);
    fs::write(
        sandbox
            .work()
            .join(format!(".wiki/cache/{PASSAGE_INDEX}{suffix}")),
        "An unrelated document stored alongside the index.\n",
    )?;
    sandbox.assert_refused(sandbox.command(PASSAGES), &["unexpected SQLite journal"])
}

/// A local link to a database is unsafe even when Git is absent.
#[test]
fn a_retrieval_rebuild_cannot_unlink_a_shared_database() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let cache = sandbox.work().join(".wiki/cache");
    fs::create_dir(&cache)?;
    let target = sandbox.home().join("data");
    fs::write(&target, "private")?;
    fs::hard_link(target, cache.join(PASSAGE_INDEX))?;
    sandbox.assert_refused(
        sandbox.command(&["update", "--rebuild-retrieval"]),
        &["linked"],
    )
}

/// Checks that a same-size replacement changes the live index and leaves the saved text intact.
#[test]
fn a_replacement_does_not_reuse_the_old_snapshot() -> TestResult {
    let sandbox = wiki(&[("sea.md", "walrus\n")])?;
    let page = sandbox.work().join("sea.md");
    let modified = fs::metadata(&page)?.modified()?;
    let id = snapshot(&sandbox)?;
    let snapshots = sandbox.work().join(".wiki/cache/snapshots");
    let file = snapshots.join(snapshot_file(&id));
    assert!(fs::metadata(&file)?.permissions().readonly());

    let replacement = sandbox.work().join("replacement");
    fs::write(&replacement, "beluga\n")?;
    fs::File::options()
        .write(true)
        .open(&replacement)?
        .set_modified(modified)?;
    fs::rename(replacement, &page)?;
    assert_eq!(fs::metadata(&page)?.modified()?, modified);

    let live = document(&sandbox, &["search", "beluga", "--unit", "passage"])?;
    assert_eq!(paths(&live), ["sea.md"]);
    let next = snapshot(&sandbox)?;
    assert_ne!(next, id);
    assert_eq!(
        document(&sandbox, &["search", "beluga", "--snapshot", &next])?,
        live
    );
    let saved = document(&sandbox, &["search", "walrus", "--snapshot", &id])?;
    assert_eq!(saved["results"][0]["passages"][0]["text"], "walrus");
    let query = ["search", "beluga", "--snapshot", &id];
    let absent = sandbox.run(&query)?;
    assert_eq!(absent.status.code(), Some(1), "{absent}");
    assert_eq!(absent.stderr, "No matches found.\n");

    // A file restored under the wrong name must not silently change an old query.
    fs::rename(snapshots.join(snapshot_file(&next)), file)?;
    sandbox.assert_refused(sandbox.command(&query), &["different ID"])
}

/// Checks that a refresh drops deleted metadata hits and preserves a match across passages.
#[test]
fn refreshing_an_unchanged_page_drops_a_deleted_draft() -> TestResult {
    // The first two lines fill a passage. The next one needs the final word too.
    let passage_words = 256;
    let reef = "reef ".repeat(passage_words - 1);
    let sandbox = wiki(&[
        ("draft.md", "---\ntitle: Walrus beluga\n---\n"),
        ("sea.md", &format!("{reef}\nwalrus\nbeluga\n")),
    ])?;
    let query = ["search", "walrus beluga", "--unit", "passage"];
    let first = document(&sandbox, &query)?;
    let mut hits = paths(&first);
    hits.sort_unstable();
    assert_eq!(hits, ["draft.md", "sea.md"]);

    let root = sandbox.work();
    fs::remove_file(root.join("draft.md"))?;
    fs::copy(root.join("sea.md"), root.join("copy"))?;
    fs::rename(root.join("copy"), root.join("sea.md"))?;
    let warm = document(&sandbox, &query)?;
    assert_eq!(paths(&warm), ["sea.md"]);
    fs::remove_dir_all(root.join(".wiki/cache"))?;
    assert_eq!(document(&sandbox, &query)?, warm);
    Ok(())
}

/// Checks that a temporary index serves live edits while an explicit rebuild reports the failure.
#[test_case(PASSAGE_INDEX, Some(0o444); "read-only database")]
#[test_case(".", Some(0o555); "read-only folder")]
#[test_case(PASSAGE_INDEX, None; "unreadable header")]
fn an_unusable_cache_can_search_but_cannot_rebuild(name: &str, mode: Option<u32>) -> TestResult {
    let sandbox = wiki(&[("sea.md", "walrus\n")])?;
    assert_eq!(paths(&document(&sandbox, PASSAGES)?), ["sea.md"]);
    let cache = sandbox.work().join(".wiki/cache");
    let database = cache.join(PASSAGE_INDEX);
    let path = cache.join(name);
    let permissions = fs::metadata(&path)?.permissions();
    let (warning, error) = if let Some(mode) = mode {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
        if access(&path, Access::WRITE_OK).is_ok() {
            fs::set_permissions(&path, permissions)?;
            return Ok(());
        }
        (
            "is read-only. Restore write access to reuse the index.",
            "read-only retrieval index",
        )
    } else {
        fs::write(&database, "unrecognized database")?;
        (
            "has an unreadable header. Stop searches and move the database and its \
             journals aside to rebuild it.",
            "unreadable header",
        )
    };
    let before = fs::read(&database)?;
    fs::write(sandbox.work().join("sea.md"), "beluga\n")?;
    let live = sandbox.run(&["search", "beluga", "--unit", "passage", "--json"])?;
    assert!(live.status.success(), "{live}");
    assert_eq!(paths(&serde_json::from_str(&live.stdout)?), ["sea.md"]);
    assert_eq!(
        live.stderr,
        format!(
            "warning: Using a temporary passage index because .wiki/cache/{PASSAGE_INDEX} {warning}\n"
        )
    );
    assert_eq!(fs::read(&database)?, before);
    sandbox.assert_refused(
        sandbox.command(&["update", "--rebuild-retrieval"]),
        &[PASSAGE_INDEX, error],
    )?;
    fs::set_permissions(&path, permissions)?;
    Ok(())
}
