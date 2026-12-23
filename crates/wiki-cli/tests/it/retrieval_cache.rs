//! File safety and freshness of the passage index and saved snapshots.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;
use std::process::Stdio;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::spawned::Spawned;

/// Checks that a page index lock lets retrieval refresh and publish a snapshot.
#[test]
fn the_page_and_passage_indexes_use_independent_locks() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(root.join("sea.md"), "walrus\n")?;
    let cache = root.join(".wiki/cache");
    fs::create_dir(&cache)?;
    let page_lock = fs::File::open(cache)?;
    page_lock.try_lock()?;
    for args in [
        &["search", "walrus", "--unit", "passage"][..],
        &["update", "--snapshot"],
    ] {
        let mut command = sandbox.command(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let output = Spawned::new(command)?.finish()?;
        assert!(output.status.success(), "{output:?}");
    }
    Ok(())
}

/// Checks that overlap cannot repeat a large part of a page on every new line.
#[test_case("\n", 16_400, 0; "blank lines")]
#[test_case("a\n", 24, 32_700; "long line")]
fn overlap_is_bounded_in_live_and_saved_passages(
    line: &str,
    count: usize,
    padding: usize,
) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let margin = line.repeat(count);
    let body = format!("{margin}walrus {}\n{margin}", "z".repeat(padding));
    fs::write(sandbox.work().join("sea.md"), body)?;
    let live = document(&sandbox, &["search", "walrus", "--unit", "passage"])?;
    assert_eq!(live["summary"]["candidates"], 1);
    let build = sandbox.run(&["update", "--snapshot"])?;
    assert!(build.status.success(), "{build}");
    let id = build.stdout.strip_suffix('\n').expect("snapshot ID");
    let saved = document(
        &sandbox,
        &["search", "walrus", "--unit", "passage", "--snapshot", id],
    )?;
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
    let file = format!(".wiki/cache/retrieval.v7.db{suffix}");
    let target = sandbox.home().join("data");
    fs::write(&target, "private")?;
    unix::fs::symlink(target, root.join(&file))?;
    sandbox.git(&root, &["add", "-f", &file])?;
    sandbox.assert_refused(
        sandbox.command(args),
        &[&format!("{file} is a symlink git tracks")],
    )
}

/// Publishing and opening a snapshot both check links behind a local alias.
#[test]
fn a_tracked_snapshot_directory_blocks_only_snapshot_access() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::create_dir(root.join(".wiki/cache"))?;
    fs::write(root.join("sea.md"), "walrus\n")?;
    unix::fs::symlink(sandbox.home(), root.join("redirect"))?;
    unix::fs::symlink(root.join("redirect"), root.join(".wiki/cache/snapshots"))?;
    sandbox.git(&root, &["add", "redirect"])?;
    let reason = ["redirect is a symlink git tracks"];
    sandbox.assert_refused(sandbox.command(&["update", "--snapshot"]), &reason)?;
    sandbox.assert_refused(
        sandbox.command(&["search", "walrus", "--snapshot", &"a".repeat(64)]),
        &reason,
    )?;
    let live = sandbox.run(&["search", "walrus", "--unit", "passage"])?;
    assert!(live.status.success(), "{live}");
    Ok(())
}

/// A local link can move the whole cache, never an individual snapshot.
#[test]
fn a_saved_snapshot_cannot_point_outside_its_directory() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    // The directory name stays literal when SQLite opens a file by URI.
    let cache = sandbox.home().join("notes?archive#1%20");
    fs::create_dir(&cache)?;
    unix::fs::symlink(&cache, root.join(".wiki/cache"))?;
    fs::write(root.join("sea.md"), "walrus\n")?;
    let saved = sandbox.run(&["update", "--snapshot"])?;
    assert!(saved.status.success(), "{saved}");
    let id = saved.stdout.strip_suffix('\n').expect("snapshot ID");
    let file = cache.join(format!("snapshots/{id}.v7.db"));
    let target = sandbox.home().join("data");
    fs::rename(&file, &target)?;
    unix::fs::symlink(target, file)?;
    sandbox.assert_refused(
        sandbox.command(&["search", "walrus", "--snapshot", id]),
        &["linked"],
    )
}

/// A cache can be relocated as a whole. A snapshot directory must not
/// redirect a write, even if a local link has never been added to Git.
#[test]
fn snapshots_cannot_be_published_through_a_directory_link() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let cache = sandbox.work().join(".wiki/cache");
    fs::create_dir(&cache)?;
    unix::fs::symlink(sandbox.home(), cache.join("snapshots"))?;
    sandbox.assert_refused(
        sandbox.command(&["update", "--snapshot"]),
        &["linked snapshot directory"],
    )
}

/// Building a new cache cannot consume a stranded journal or replace a file.
#[test_case("retrieval.v7.db-wal", "unexpected SQLite journal"; "orphaned log")]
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
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("sea.md"), "walrus\n")?;
    let page = sandbox.run(&["search", "walrus"])?;
    assert!(page.status.success(), "{page}");
    let cache = sandbox.work().join(".wiki/cache");
    fs::rename(cache.join("search.v2.db"), cache.join("retrieval.v7.db"))?;
    if journals {
        fs::write(cache.join("retrieval.v7.db-wal"), [])?;
        fs::write(cache.join("retrieval.v7.db-shm"), vec![b'x'; 32 * 1024])?;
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
    let sandbox = Sandbox::wiki()?;
    let cache = sandbox.work().join(".wiki/cache");
    fs::write(sandbox.work().join("sea.md"), "walrus\n")?;
    let built = sandbox.run(&["update", "--rebuild-retrieval"])?;
    assert!(built.status.success(), "{built}");
    fs::write(
        cache.join(format!("retrieval.v7.db{suffix}")),
        "An unrelated document stored alongside the index.\n",
    )?;
    sandbox.assert_refused(
        sandbox.command(&["search", "walrus", "--unit", "passage"]),
        &["unexpected SQLite journal"],
    )
}

/// A local link to a database is unsafe even when Git is absent.
#[test]
fn a_retrieval_rebuild_cannot_unlink_a_shared_database() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let cache = sandbox.work().join(".wiki/cache");
    fs::create_dir(&cache)?;
    let target = sandbox.home().join("data");
    fs::write(&target, "private")?;
    fs::hard_link(target, cache.join("retrieval.v7.db"))?;
    sandbox.assert_refused(
        sandbox.command(&["update", "--rebuild-retrieval"]),
        &["linked"],
    )
}

/// SQLite must never wait on a journal with no writer.
#[test]
fn a_fifo_at_the_retrieval_journal_is_refused() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let cache = sandbox.work().join(".wiki/cache");
    fs::create_dir(&cache)?;
    let journal = cache.join("retrieval.v7.db-journal");
    let made = Command::new("mkfifo").arg(&journal).status()?;
    anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
    sandbox.assert_refused(
        sandbox.command(&["search", "ice", "--unit", "passage"]),
        &["not a regular file"],
    )
}

/// The live index picks up a same-size replacement that restores mtime.
/// The old snapshot must continue to return only its original text.
#[test]
fn a_replacement_does_not_reuse_the_old_snapshot() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page = sandbox.work().join("sea.md");
    fs::write(&page, "walrus\n")?;
    let modified = fs::metadata(&page)?.modified()?;
    let first = sandbox.run(&["update", "--snapshot"])?;
    assert!(first.status.success(), "{first}");
    let id = first.stdout.strip_suffix('\n').expect("snapshot ID");
    let snapshots = sandbox.work().join(".wiki/cache/snapshots");
    let file = snapshots.join(format!("{id}.v7.db"));
    assert!(fs::metadata(&file)?.permissions().readonly());

    let replacement = sandbox.work().join("replacement");
    fs::write(&replacement, "beluga\n")?;
    fs::File::options()
        .write(true)
        .open(&replacement)?
        .set_modified(modified)?;
    fs::rename(replacement, &page)?;
    assert_eq!(fs::metadata(&page)?.modified()?, modified);

    let live = sandbox.run(&["search", "beluga", "--unit", "passage"])?;
    assert!(live.status.success(), "{live}");
    assert!(live.stdout.contains("sea.md"), "{live}");
    let second = sandbox.run(&["update", "--snapshot"])?;
    assert!(second.status.success(), "{second}");
    assert_ne!(second.stdout, first.stdout);
    let saved = sandbox.run(&["search", "walrus", "--snapshot", id])?;
    assert!(saved.status.success(), "{saved}");
    assert!(saved.stdout.contains("sea.md"), "{saved}");
    let absent = sandbox.run(&["search", "beluga", "--snapshot", id])?;
    assert_eq!(absent.status.code(), Some(1), "{absent}");

    // A file restored under the wrong name must not silently change an old query.
    let new_id = second.stdout.strip_suffix('\n').expect("snapshot ID");
    fs::rename(snapshots.join(format!("{new_id}.v7.db")), file)?;
    sandbox.assert_refused(
        sandbox.command(&["search", "beluga", "--snapshot", id]),
        &["different ID"],
    )
}

/// A title-only draft and a match across a passage boundary both survive
/// indexing. After a save and a deletion only the surviving page should match.
#[test]
fn refreshing_an_unchanged_page_drops_a_deleted_draft() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let draft = root.join("draft.md");
    let page = root.join("sea.md");
    fs::write(&draft, "---\ntitle: Walrus beluga\n---\n")?;
    // The last two lines need to overlap for both query terms to match.
    let reef = "reef ".repeat(125);
    let island = "island ".repeat(105);
    let storm = "storm ".repeat(35);
    fs::write(&page, format!("{reef}\n{island}\nwalrus\n{storm}beluga\n"))?;
    let query = ["search", "walrus beluga", "--unit", "passage"];
    let first = sandbox.run(&query)?;
    assert!(first.status.success(), "{first}");
    assert!(first.stdout.contains("draft.md"), "{first}");
    assert!(first.stdout.contains("sea.md"), "{first}");

    fs::remove_file(draft)?;
    let copy = root.join("copy");
    fs::copy(&page, &copy)?;
    fs::rename(copy, page)?;
    let next = sandbox.run(&query)?;
    assert!(next.status.success(), "{next}");
    assert!(next.stdout.contains("sea.md"), "{next}");
    assert!(!next.stdout.contains("draft.md"), "{next}");
    Ok(())
}

/// Read-only caches serve live edits through a temporary index. An explicit
/// rebuild must report that it cannot save the result.
#[test_case(false; "read-only database")]
#[test_case(true; "read-only folder")]
fn a_read_only_cache_can_search_but_cannot_rebuild(folder: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let page = sandbox.work().join("sea.md");
    fs::write(&page, "walrus\n")?;
    let built = sandbox.run(&["update", "--rebuild-retrieval"])?;
    assert!(built.status.success(), "{built}");
    let cache = sandbox.work().join(".wiki/cache");
    let database = cache.join("retrieval.v7.db");
    let before = fs::read(&database)?;
    let (path, mode) = if folder {
        (&cache, 0o555)
    } else {
        (&database, 0o444)
    };
    let permissions = fs::metadata(path)?.permissions();
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    fs::write(&page, "beluga\n")?;
    let live = sandbox.run(&["search", "beluga", "--unit", "passage"])?;
    assert!(live.status.success(), "{live}");
    assert!(live.stdout.contains("sea.md"), "{live}");
    assert_eq!(
        live.stderr,
        "warning: Using a temporary passage index because .wiki/cache/retrieval.v7.db is \
         read-only. Restore write access to reuse the index.\n"
    );
    assert_eq!(fs::read(&database)?, before);
    sandbox.assert_refused(
        sandbox.command(&["update", "--rebuild-retrieval"]),
        &["read-only retrieval index"],
    )?;
    fs::set_permissions(path, permissions)?;
    Ok(())
}
