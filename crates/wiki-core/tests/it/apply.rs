//! Changes to a real wiki between planning and writing.

use std::fs;
use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::apply;
use wiki_core::apply::ApplyError;
use wiki_core::apply::WriteOutcome;
use wiki_core::filesystem::WriteAtomicError;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::plan::Kept;
use wiki_core::plan::Listed;
use wiki_core::plan::Plan;
use wiki_core::plan::Source;
use wiki_core::read::ReadError;

use crate::support;
use crate::support::TestResult;
use crate::support::Wiki;

const OLD: &str = "2026-01-02T03:04:05Z";
const NOW: &str = "2026-02-03T04:05:06Z";
const INDEX: &str = "---\nname: root\ndesc: Library.\n---\n\n# root\n\n***\n\nOverview.\n";

/// Makes a wiki whose root index needs a stamp.
fn wiki() -> TestResult<Wiki> {
    let mut wiki = Wiki::new(&[(".wiki/settings.json", "{}\n"), ("_index.md", INDEX)])?;
    wiki.git = support::git_on(wiki.dir.path().as_os_str());
    Ok(wiki)
}

/// Returns a page whose name and heading agree.
fn page(name: &str, updated: &str) -> String {
    format!(
        "---\nname: {name}\ndesc: A page.\ncreated: {OLD}\nupdated: {updated}\n---\n\n# {name}\n\nBody.\n"
    )
}

/// Walks the tree afresh, with no git on the search path.
fn plan(wiki: &Wiki) -> TestResult<Plan> {
    let mut listing = wiki.listing();
    let context = support::running();
    let tree = listing.walk(&RelativePath::root(), context).result?;
    Ok(plan::plan(
        &mut listing,
        &wiki.settings,
        tree,
        NOW.to_owned(),
        false,
        &Listed::default(),
        context,
    )
    .result?)
}

/// Writes the plan and checks both ordered reports.
#[track_caller]
fn write(root: &Path, plan: &Plan, written: &[&str], skipped: &[&str]) -> TestResult {
    let run = apply::apply(root, plan, support::running());
    let paths = run.result?;
    let names: Vec<_> = paths.iter().map(RelativePath::as_str).collect();
    assert_eq!(names, written);
    let expected: Vec<_> = skipped
        .iter()
        .map(|path| Notice::WriteSkip {
            path: (*path).to_owned(),
        })
        .collect();
    assert_eq!(run.notices, expected);
    Ok(())
}

/// Checks that a caller cannot write the root index to the root directory itself.
#[test]
fn the_wiki_root_is_never_a_file_destination() -> TestResult {
    let wiki = wiki()?;
    let root = &wiki.root;
    let pending = plan(&wiki)?;
    let (_, index) = pending.changes().next().expect("the root index");

    let result = apply::write_file(root, &RelativePath::root(), index, NOW, support::running());
    assert!(
        matches!(
            result,
            Err(ApplyError::Read(ReadError::NotFile { ref path })) if path == Path::new("")
        ),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(root.join("_index.md"))?, INDEX);
    assert_eq!(fs::read_dir(root)?.count(), 2);
    Ok(())
}

/// Checks that an edit, a deletion and a competing index survive until the next plan.
#[test]
fn a_retry_keeps_concurrent_edits_and_prunes_deletions() -> TestResult {
    let wiki = wiki()?;
    let root = &wiki.root;
    for name in ["notes", "tasks", "tools"] {
        fs::create_dir(root.join(name))?;
    }
    for name in ["edit.md", "gone.md", "other.md", "tasks/new.md"] {
        fs::write(root.join(name), page("old", OLD))?;
    }
    let pending = plan(&wiki)?;
    let edited = page("old", OLD) + "\nFrom the editor.\n";
    let claimed =
        "---\nname: notes\ndesc: Their notes.\n---\n\n# notes\n\n***\n\nTheir overview.\n";
    fs::write(root.join("edit.md"), &edited)?;
    fs::remove_file(root.join("gone.md"))?;
    fs::write(root.join("notes/_index.md"), claimed)?;

    write(
        root,
        &pending,
        &[
            "other.md",
            "tasks/new.md",
            "tools/_index.md",
            "tasks/_index.md",
            "_index.md",
        ],
        &["edit.md", "gone.md", "notes/_index.md"],
    )?;
    assert_eq!(
        fs::read_to_string(root.join("other.md"))?,
        page("other", NOW)
    );
    assert_eq!(
        fs::read_to_string(root.join("tasks/new.md"))?,
        page("tasks/new", NOW)
    );
    assert_eq!(fs::read_to_string(root.join("edit.md"))?, edited);
    assert_eq!(fs::read_to_string(root.join("notes/_index.md"))?, claimed);
    assert!(
        fs::symlink_metadata(root.join("gone.md"))
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    );

    write(
        root,
        &plan(&wiki)?,
        &["edit.md", "notes/_index.md", "_index.md"],
        &[],
    )?;
    assert_eq!(
        fs::read_to_string(root.join("edit.md"))?,
        page("edit", NOW) + "\nFrom the editor.\n"
    );
    let child = fs::read_to_string(root.join("notes/_index.md"))?;
    assert!(child.ends_with("***\n\nTheir overview.\n"), "{child}");
    let index = fs::read_to_string(root.join("_index.md"))?;
    assert!(
        index.contains("[[notes/_index|notes/]]: Their notes.\n"),
        "{index}"
    );
    assert!(!index.contains("gone"), "{index}");
    write(root, &plan(&wiki)?, &[], &[])
}

/// Checks that matching text needs no write or notice and only CRLF needs normalization.
#[test]
fn matching_and_unchanged_pages_keep_their_contents_and_stamps() -> TestResult {
    let wiki = wiki()?;
    let root = &wiki.root;
    let clean = root.join("clean.md");
    let matched = root.join("matched.md");
    let crlf = root.join("crlf.md");
    fs::write(&clean, page("clean", OLD))?;
    fs::write(&matched, page("old", OLD))?;
    fs::write(&crlf, page("crlf", OLD).replace('\n', "\r\n"))?;
    let pending = plan(&wiki)?;
    // A second read of the clean page would now fail.
    fs::write(&clean, b"\xff")?;
    fs::write(&matched, page("matched", OLD))?;
    let original = File::open(&matched)?;

    write(root, &pending, &["crlf.md", "_index.md"], &[])?;
    assert_eq!(fs::read(&clean)?, b"\xff");
    assert_eq!(fs::metadata(&matched)?.ino(), original.metadata()?.ino());
    assert_eq!(fs::read_to_string(&matched)?, page("matched", OLD));
    assert_eq!(fs::read_to_string(&crlf)?, page("crlf", OLD));
    Ok(())
}

/// Checks that a deleted folder drops its new index, reports its lost page and stays gone.
#[test]
fn a_retry_prunes_a_deleted_folder() -> TestResult {
    let wiki = wiki()?;
    let root = &wiki.root;
    let folder = root.join("gone");
    fs::create_dir(&folder)?;
    fs::write(folder.join("item.md"), page("old", OLD))?;
    let pending = plan(&wiki)?;
    fs::remove_dir_all(&folder)?;

    write(root, &pending, &["_index.md"], &["gone/item.md"])?;
    assert!(!folder.try_exists()?);
    assert!(fs::read_to_string(root.join("_index.md"))?.contains("[[gone/_index|gone/]]"));
    write(root, &plan(&wiki)?, &["_index.md"], &[])?;
    assert!(!fs::read_to_string(root.join("_index.md"))?.contains("gone"));
    write(root, &plan(&wiki)?, &[], &[])
}

/// Checks that a link can claim a page or an index without exposing its target.
#[test]
fn live_and_dangling_links_survive_a_write() -> TestResult {
    let wiki = wiki()?;
    let root = &wiki.root;
    let outside = root.with_file_name("outside");
    let private = root.with_file_name("private");
    fs::write(&private, b"\xffprivate")?;
    fs::create_dir(root.join("notes"))?;
    fs::create_dir(root.join("draft"))?;
    fs::write(root.join("notes/_index.md"), INDEX)?;
    fs::write(root.join("live.md"), page("old", OLD))?;
    fs::write(root.join("broken.md"), page("old", OLD))?;
    let pending = plan(&wiki)?;

    fs::rename(root.join("live.md"), &outside)?;
    fs::remove_file(root.join("broken.md"))?;
    fs::remove_file(root.join("notes/_index.md"))?;
    let missing = root.with_file_name("missing");
    let links = [
        ("live.md", &outside),
        ("broken.md", &missing),
        ("notes/_index.md", &private),
        ("draft/_index.md", &missing),
    ];
    for (name, target) in links {
        symlink(target, root.join(name))?;
    }

    write(
        root,
        &pending,
        &["_index.md"],
        &["broken.md", "live.md", "notes/_index.md", "draft/_index.md"],
    )?;
    for (name, target) in links {
        assert_eq!(fs::read_link(root.join(name))?, *target);
    }
    assert_eq!(fs::read_to_string(outside)?, page("old", OLD));
    assert_eq!(fs::read(private)?, b"\xffprivate");
    assert!(!missing.try_exists()?);
    Ok(())
}

/// Checks that replacing an ancestor cannot redirect a page edit or new indexes.
#[test]
fn a_redirected_folder_receives_no_writes() -> TestResult {
    let wiki = wiki()?;
    let root = &wiki.root;
    let notes = root.join("notes");
    let outside = root.with_file_name("outside");
    fs::create_dir_all(notes.join("nested"))?;
    fs::write(notes.join("nested/item.md"), page("before", OLD))?;
    let pending = plan(&wiki)?;
    fs::rename(&notes, &outside)?;
    symlink(&outside, &notes)?;

    write(
        root,
        &pending,
        &["_index.md"],
        &[
            "notes/nested/item.md",
            "notes/nested/_index.md",
            "notes/_index.md",
        ],
    )?;
    assert!(!outside.join("_index.md").try_exists()?);
    assert!(!outside.join("nested/_index.md").try_exists()?);
    assert_eq!(
        fs::read_to_string(outside.join("nested/item.md"))?,
        page("before", OLD)
    );
    Ok(())
}

/// Checks that the writer preserves a page's access bits and creates an index under the umask.
#[test]
fn managed_writes_respect_permissions() -> TestResult {
    let wiki = wiki()?;
    let root = &wiki.root;
    let note = root.join("note.md");
    fs::write(&note, page("old", OLD))?;
    fs::set_permissions(&note, fs::Permissions::from_mode(0o4600))?;
    fs::create_dir(root.join("notes"))?;
    let reference = File::create(wiki.dir.path().join("plain"))?;
    write(
        root,
        &plan(&wiki)?,
        &["note.md", "notes/_index.md", "_index.md"],
        &[],
    )?;
    assert_eq!(fs::metadata(&note)?.mode() & 0o7777, 0o600);
    assert_eq!(
        fs::metadata(root.join("notes/_index.md"))?.mode() & 0o777,
        reference.metadata()?.mode() & 0o777
    );
    Ok(())
}

/// Checks that a late failure keeps earlier writes and skips, then a retry finishes the indexes.
#[test_case(false; "a directory blocks the reread")]
#[test_case(true; "a read-only folder blocks the write")]
fn a_failed_child_index_stops_before_the_parent(read_only: bool) -> TestResult {
    if read_only && rustix::process::geteuid().is_root() {
        return Ok(());
    }
    let wiki = wiki()?;
    let root = &wiki.root;
    let folder = root.join("notes");
    let child = folder.join("_index.md");
    fs::create_dir(&folder)?;
    fs::write(root.join("gone.md"), page("old", OLD))?;
    fs::write(root.join("kept.md"), page("old", OLD))?;
    let pending = plan(&wiki)?;
    fs::remove_file(root.join("gone.md"))?;
    let permissions = fs::metadata(&folder)?.permissions();
    if read_only {
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555))?;
    } else {
        fs::create_dir(&child)?;
    }

    let run = apply::apply(root, &pending, support::running());
    if read_only {
        fs::set_permissions(&folder, permissions)?;
        assert!(
            matches!(
                run.result,
                Err(ApplyError::Write(WriteAtomicError::Os { ref path, ref error }))
                    if path.parent() == Some(folder.as_path()) && error.kind() == io::ErrorKind::PermissionDenied
            ),
            "{:?}",
            run.result
        );
    } else {
        assert!(
            matches!(
                run.result,
                Err(ApplyError::Read(ReadError::NotFile { ref path })) if path == Path::new("notes/_index.md")
            ),
            "{:?}",
            run.result
        );
        fs::remove_dir(&child)?;
    }
    assert_eq!(
        run.notices,
        [Notice::WriteSkip {
            path: "gone.md".to_owned()
        }]
    );
    assert_eq!(fs::read_to_string(root.join("kept.md"))?, page("kept", NOW));
    assert_eq!(fs::read_to_string(root.join("_index.md"))?, INDEX);
    assert_eq!(fs::read_dir(&folder)?.count(), 0);

    write(root, &plan(&wiki)?, &["notes/_index.md", "_index.md"], &[])?;
    let index = fs::read_to_string(root.join("_index.md"))?;
    assert!(index.contains("[[notes/_index|notes/]]: ...\n"), "{index}");
    assert!(index.contains("[[kept|kept]]: A page.\n"), "{index}");
    assert!(index.ends_with("***\n\nOverview.\n"), "{index}");
    write(root, &plan(&wiki)?, &[], &[])
}

/// Checks that cancellation takes precedence over rereading a corrupt page.
#[test]
fn an_interrupted_writer_stops_before_the_first_read() -> TestResult {
    let wiki = wiki()?;
    let root = &wiki.root;
    let path = root.join("first.md");
    fs::write(&path, page("old", OLD))?;
    let pending = plan(&wiki)?;
    let stopped = AtomicBool::new(true);
    let (relative, kept) = pending.changes().next().expect("a changed page");
    let result = apply::write_file(root, relative, kept, NOW, Context::new(&stopped));
    assert!(matches!(result, Err(ApplyError::Interrupted(_))));
    assert_eq!(fs::read_to_string(&path)?, page("old", OLD));

    fs::write(&path, b"page \xff")?;
    let run = apply::apply(root, &pending, Context::new(&stopped));
    assert!(matches!(run.result, Err(ApplyError::Interrupted(_))));
    let run = apply::apply(root, &pending, support::running());
    assert!(
        matches!(
            run.result,
            Err(ApplyError::Read(ReadError::Decode { ref path, start: 5 })) if path.as_str() == "first.md"
        ),
        "{:?}",
        run.result
    );
    assert_eq!(fs::read(&path)?, b"page \xff");
    assert_eq!(fs::read_to_string(root.join("_index.md"))?, INDEX);
    Ok(())
}

/// Checks that the writer refuses a FIFO without waiting for another process to open it.
#[test]
fn a_fifo_in_place_of_a_page_cannot_block_the_writer() -> TestResult {
    let wiki = wiki()?;
    let root = &wiki.root;
    let path = root.join("page.md");
    fs::write(&path, page("old", OLD))?;
    let pending = plan(&wiki)?;
    fs::remove_file(&path)?;
    support::fifo(&path)?;

    let (send, receive) = mpsc::channel();
    let folder = root.clone();
    thread::spawn(move || {
        let _ = send.send(apply::apply(&folder, &pending, support::running()).result);
    });
    let result = receive.recv_timeout(Duration::from_secs(5))?;
    assert!(
        matches!(
            result,
            Err(ApplyError::Read(ReadError::NotFile { ref path })) if path == Path::new("page.md")
        ),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(root.join("_index.md"))?, INDEX);
    Ok(())
}

/// Checks that an inaccessible file aborts the write even when its folder has become a file.
#[test_case(true, io::ErrorKind::NotADirectory; "the parent is a file")]
#[test_case(false, io::ErrorKind::PermissionDenied; "the page cannot be read")]
fn a_read_failure_is_never_dropped(parent: bool, kind: io::ErrorKind) -> TestResult {
    if !parent && rustix::process::geteuid().is_root() {
        return Ok(());
    }
    let wiki = wiki()?;
    let root = &wiki.root;
    let folder = root.join("notes");
    let path = folder.join("page.md");
    fs::create_dir(&folder)?;
    fs::write(&path, page("old", OLD))?;
    let pending = plan(&wiki)?;
    if parent {
        fs::rename(&folder, root.with_file_name("moved"))?;
        fs::write(&folder, "occupied")?;
    } else {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000))?;
    }

    let result = apply::apply(root, &pending, support::running()).result;
    assert!(
        matches!(
            result,
            Err(ApplyError::Read(ReadError::Os { path: ref file, ref error })) if *file == path && error.kind() == kind
        ),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(root.join("_index.md"))?, INDEX);
    Ok(())
}

/// Checks that the writer reorders fields after stamping and preserves all text outside the block.
#[test_case(
    "---\nname: page\ncreated: &when 2025-01-01T00:00:00Z\nupdated: *when\ndesc: A page.\n---",
    "---\nname: page\ndesc: A page.\ncreated: &when 2025-01-01T00:00:00Z\nupdated: 2026-02-03T04:05:06Z\n---";
    "the update removes an alias"
)]
#[test_case(
    "---\nname: page\nupdated: \"2025\ndesc: A page.\n\nextra: 1\n---",
    "---\nname: page\ndesc: A page.\nextra: 1\nupdated: 2026-02-03T04:05:06Z\n---";
    "the update removes an open quote"
)]
#[test_case(
    "---\n\u{feff}\u{feff}\u{feff}\nupdated: 2025-01-01T00:00:00Z\n---",
    "---\n\u{feff}\u{feff}\u{feff}\nupdated: 2026-02-03T04:05:06Z\n---";
    "repeated byte order marks stay in place"
)]
#[test_case("---\nname: page", "---\nname: page"; "unclosed block")]
#[test_case("", ""; "bare text")]
fn only_a_closed_block_gets_a_stamp(planned: &str, expected: &str) -> TestResult {
    let top = TempDir::new()?;
    let path = RelativePath::new("page.md")?;
    let file = top.path().join(path.as_str());
    let body = "\n\n# page\n\nupdated: leave this alone";
    fs::write(&file, "before")?;
    let source = Source {
        text: Some("before".to_owned()),
        crlf: false,
    };
    let kept = Kept::admit(source, format!("{planned}{body}"), false).expect("a changed page");

    let written = apply::write_file(top.path(), &path, &kept, NOW, support::running())?;
    assert_eq!(written, WriteOutcome::Written);
    assert_eq!(fs::read_to_string(file)?, format!("{expected}{body}"));
    Ok(())
}
