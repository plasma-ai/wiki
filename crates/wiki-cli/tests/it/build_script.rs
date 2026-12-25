//! Tests for the build id Cargo embeds in the binary.

use std::fs;
use std::path::Path;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that Cargo follows a linked worktree through a commit and a detached checkout.
#[test]
fn a_linked_worktree_tracks_its_own_head() -> TestResult {
    let sandbox = Sandbox::new()?;
    let main = sandbox.work();
    let linked = main.join("linked");
    sandbox.git(&main, &["init", "-b", "main"])?;
    let original = commit(&sandbox, &main)?;
    sandbox.git(&main, &["worktree", "add", "-b", "session", "linked"])?;
    let commit = commit(&sandbox, &linked)?;

    let script = sandbox.run_build_script(&linked)?;
    assert_eq!(script.build_id, commit);
    let head = main.join(".git/worktrees/linked/HEAD");
    for input in [
        linked.join(".git"),
        head.clone(),
        main.join(".git/worktrees/linked/commondir"),
        main.join(".git/refs/heads/session"),
    ] {
        assert!(script.watched.contains(&input), "unwatched {input:?}");
    }

    sandbox.git(&linked, &["checkout", "--detach", "main"])?;
    let script = sandbox.run_build_script(&linked)?;
    assert_eq!(script.build_id, original);
    assert!(script.watched.contains(&head));
    Ok(())
}

/// Checks that Cargo sees the next commit even when the branch starts packed.
#[test]
fn a_new_commit_shadows_the_packed_branch() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-b", "topic/deep"])?;
    let packed = commit(&sandbox, &root)?;
    sandbox.git(&root, &["pack-refs", "--all"])?;
    let branch = root.join(".git/refs/heads/topic/deep");
    assert!(!branch.exists());

    let head = root.join(".git/HEAD");
    let script = sandbox.run_build_script(&root)?;
    assert!(script.watched.contains(&head));
    assert_eq!(script.build_id, packed);
    assert!(script.watched.contains(&root.join(".git/packed-refs")));
    assert!(script.watched.iter().any(|path| branch.starts_with(path)));

    let later = commit(&sandbox, &root)?;
    let script = sandbox.run_build_script(&root)?;
    assert!(script.watched.contains(&head));
    assert_eq!(script.build_id, later);
    assert!(script.watched.contains(&branch));
    Ok(())
}

/// Checks that a repository with unreadable refs gets no build id.
#[test]
fn a_reftable_repository_has_no_build_id() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "--ref-format=reftable"])?;
    commit(&sandbox, &root)?;

    assert_eq!(sandbox.run_build_script(&root)?.build_id, "");
    Ok(())
}

/// Checks that a workspace with no git folder of its own has no build id, even
/// inside the checkout of another repository.
#[test]
fn a_workspace_outside_a_checkout_has_no_build_id() -> TestResult {
    let sandbox = Sandbox::new()?;
    let outer = sandbox.work();
    sandbox.git(&outer, &["init", "-q"])?;
    commit(&sandbox, &outer)?;
    let root = outer.join("unpacked");
    fs::create_dir(&root)?;

    let script = sandbox.run_build_script(&root)?;
    assert_eq!(script.build_id, "");
    assert!(script.watched.is_empty(), "{script:?}");
    Ok(())
}

/// Adds an empty commit to the repository in `dir` and returns it.
fn commit(sandbox: &Sandbox, dir: &Path) -> TestResult<String> {
    sandbox.git(dir, &["commit", "--allow-empty", "-qm", "fixture"])?;
    sandbox.git(dir, &["rev-parse", "HEAD"])
}
