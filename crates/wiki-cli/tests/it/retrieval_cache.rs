//! File safety and freshness of the passage index and saved snapshots.

use std::fs;
use std::os::unix;
use std::process::Command;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;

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
    let file = format!(".wiki/cache/retrieval.v6.db{suffix}");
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
    let file = cache.join(format!("snapshots/{id}.v6.db"));
    let target = sandbox.home().join("data");
    fs::rename(&file, &target)?;
    unix::fs::symlink(target, file)?;
    sandbox.assert_refused(
        sandbox.command(&["search", "walrus", "--snapshot", id]),
        &["linked"],
    )
}

/// Even an explicit rebuild must leave another SQLite database intact.
#[test]
fn a_retrieval_rebuild_cannot_claim_the_page_index() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("sea.md"), "walrus\n")?;
    let page = sandbox.run(&["search", "walrus"])?;
    assert!(page.status.success(), "{page}");
    let cache = sandbox.work().join(".wiki/cache");
    fs::rename(cache.join("search.v2.db"), cache.join("retrieval.v6.db"))?;
    sandbox.assert_refused(
        sandbox.command(&["update", "--rebuild-retrieval"]),
        &["unrecognized"],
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
    fs::hard_link(target, cache.join("retrieval.v6.db"))?;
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
    let journal = cache.join("retrieval.v6.db-journal");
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
    Ok(())
}
