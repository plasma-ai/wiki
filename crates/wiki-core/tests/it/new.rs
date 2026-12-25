//! Tests for the file and policy changes that can race section creation.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::path::Path;

use test_case::test_case;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::counts;
use wiki_core::new;
use wiki_core::new::Draft;
use wiki_core::new::NewError;
use wiki_core::notice::Notice;
use wiki_core::settings::CheckSettingsError;
use wiki_core::update;
use wiki_core::update::UpdateError;
use wiki_pytext::json;
use wiki_pytext::json::Value;

use crate::support;
use crate::support::TestResult;
use crate::support::Wiki;

/// A parent with work pending whenever the sweep runs.
const PARENT: &str = "---\nname: notes\ndesc: Notes.\n---\n\n# notes\n\n[[_index|..]]\n\n***\n";

/// The published index before its parent is swept.
const DRAFT: &str = "---\nname: notes/raw\ndesc: Notes.\ntags: []\nsources: []\n\
    created: 2026-01-01T00:00:00Z\nupdated: 2026-01-01T00:00:00Z\n\
    ---\n\n# notes/raw\n\n***\n\nOverview.\n";

/// The start of 2026 in Unix seconds.
const PINNED: Option<i64> = Some(1_767_225_600);

/// Checks that a later sweep dates the new rows and keeps the draft's creation stamp.
#[test]
fn a_draft_retains_its_creation_time_when_the_sweep_adds_rows() -> TestResult {
    let wiki = wiki()?;
    let draft = wiki.prepare()?;
    assert!(!wiki.root.join("notes/raw/_index.md").exists());
    wiki.assert_pending()?;
    new::write_index(&draft, support::running())?;

    update::write_warned(
        &mut wiki.listing(),
        &wiki.settings,
        &draft,
        None,
        Some(1_767_312_000),
        support::running(),
    )
    .result?;
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/raw/_index.md"))?,
        "---\nname: notes/raw\ndesc: Notes.\ntags: []\nsources: []\ncreated: 2026-01-01T00:00:00Z\n\
         updated: 2026-01-02T00:00:00Z\n---\n\n# notes/raw\n\n[[notes/_index|..]]\n\n\
         [[notes/raw/code.py|code.py]]: ...\n\n***\n\nOverview.\n"
    );
    Ok(())
}

/// Checks that moving a new section cannot redirect its parent's sweep to the whole wiki.
#[test]
fn a_replaced_parent_cannot_widen_the_sweep() -> TestResult {
    let wiki = wiki()?;
    let draft = wiki.prepare()?;
    new::write_index(&draft, support::running())?;
    let moved = wiki.dir.path().join("moved");
    fs::rename(wiki.root.join("notes"), &moved)?;
    symlink(".", wiki.root.join("notes"))?;
    let unrelated = wiki.root.join("draft.md");
    fs::write(&unrelated, "Unrelated.\n")?;

    let run = update::write_warned(
        &mut wiki.listing(),
        &wiki.settings,
        &draft,
        None,
        PINNED,
        support::running(),
    );
    assert_eq!(fs::read(unrelated)?, b"Unrelated.\n");
    assert_eq!(
        fs::read_to_string(moved.join("raw/_index.md"))?,
        draft.text()
    );
    assert!(
        matches!(run.result, Err(UpdateError::FolderChanged { .. })),
        "{run:?}"
    );
    assert!(!wiki.root.join(".wiki/cache").exists());
    Ok(())
}

/// Checks that an editor can claim the index even with a broken link.
#[test_case(false ; "a regular file")]
#[test_case(true ; "a dangling link")]
fn an_editor_wins_between_preparation_and_creation(link: bool) -> TestResult {
    let wiki = wiki()?;
    let draft = wiki.prepare()?;
    let folder = wiki.root.join("notes/raw");
    let index = folder.join("_index.md");
    if link {
        symlink("unwritten", &index)?;
    } else {
        fs::write(&index, "My index.")?;
    }

    let error =
        new::write_index(&draft, support::running()).expect_err("the editor owns the index");
    assert!(
        matches!(error, NewError::IndexExists { index } if index.as_str() == "notes/raw/_index.md")
    );
    if link {
        assert_eq!(fs::read_link(index)?, Path::new("unwritten"));
    } else {
        assert_eq!(fs::read_to_string(index)?, "My index.");
    }
    assert_eq!(fs::read_dir(folder)?.count(), 2);
    wiki.assert_pending()
}

/// Checks that policy changes during preflight survive and block the section.
#[test_case(true ; "an editor adds an exclusion")]
#[test_case(false ; "an editor deletes the defaults")]
fn a_policy_change_stops_creation_before_the_index(added: bool) -> TestResult {
    let mut wiki = wiki()?;
    let marker = wiki.root.join(".wiki/settings.json");
    if added {
        fs::remove_file(&marker)?;
        wiki.on_git(
            "check-ignore",
            r#"echo '{"exclude":{"patterns":["notes/fresh"]}}' > "$root/.wiki/settings.json""#,
        )?;
    } else {
        wiki.on_git("check-ignore", r#"rm -f "$root/.wiki/settings.json""#)?;
    }

    let error = wiki
        .create("notes/fresh")
        .result
        .expect_err("changed policy");
    assert!(
        matches!(error, NewError::Settings(CheckSettingsError::Changed)),
        "{error}"
    );
    if added {
        assert_eq!(
            fs::read_to_string(marker)?,
            "{\"exclude\":{\"patterns\":[\"notes/fresh\"]}}\n"
        );
    } else {
        assert!(!marker.try_exists()?);
    }
    assert!(!wiki.root.join("notes/fresh").try_exists()?);
    wiki.assert_pending()
}

/// Checks that a broken settings link stops the run at the last completed write.
#[test_case("check-ignore", false ; "before creation")]
#[test_case("status", true ; "during the parent sweep")]
fn losing_the_settings_target_stops_the_run(command: &str, published: bool) -> TestResult {
    let mut wiki = wiki()?;
    let marker = wiki.root.join(".wiki/settings.json");
    let target = wiki.root.join(".wiki/policy");
    fs::remove_file(&marker)?;
    fs::write(&target, r#"{"titles":{"required":true}}"#)?;
    symlink("policy", &marker)?;
    wiki.on_git(command, r#"rm -f "$root/.wiki/policy""#)?;

    let error = wiki.create("notes/raw").result.expect_err("lost policy");
    let index = wiki.root.join("notes/raw/_index.md");
    if published {
        assert!(
            matches!(error, NewError::Update(UpdateError::Settings(_))),
            "{error}"
        );
        assert_eq!(fs::read_to_string(index)?, DRAFT);
    } else {
        assert!(
            matches!(error, NewError::Settings(CheckSettingsError::Changed)),
            "{error}"
        );
        assert!(!index.try_exists()?);
    }
    assert_eq!(fs::read_link(marker)?, Path::new("policy"));
    assert!(!target.try_exists()?);
    wiki.assert_pending()
}

/// Checks that a link or replacement directory cannot inherit a prepared section.
#[test_case("notes/raw", true ; "a linked target")]
#[test_case("notes", true ; "a linked parent")]
#[test_case("notes", false ; "another parent")]
#[test_case("", false ; "another wiki")]
fn a_replaced_directory_cannot_redirect_the_write(folder: &str, linked: bool) -> TestResult {
    let wiki = wiki()?;
    let draft = wiki.prepare()?;
    let folder = wiki.root.join(folder);
    fs::rename(&folder, wiki.dir.path().join("moved"))?;
    if linked {
        let outside = wiki.dir.path().join("outside");
        fs::create_dir(&outside)?;
        symlink(outside, &folder)?;
    } else {
        fs::create_dir_all(wiki.root.join("notes/raw"))?;
    }

    let error = new::write_index(&draft, support::running()).expect_err("a folder was replaced");
    assert!(matches!(error, NewError::Folder(_)), "{error}");
    assert!(!wiki.root.join("notes/raw/_index.md").try_exists()?);
    if linked {
        assert_eq!(fs::read_dir(folder)?.count(), 0);
    }
    Ok(())
}

/// Checks that a new section stays with its parent if another folder takes the parent's name.
#[test]
fn a_replacement_during_the_sweep_gets_no_parent_edits() -> TestResult {
    let mut wiki = wiki()?;
    wiki.on_git(
        "ls-files",
        r#"if test -f "$root/notes/raw/_index.md"; then
            mv "$root/notes" "$root/moved"
            mkdir "$root/notes"
            echo 'Unrelated.' > "$root/notes/draft.md"
        fi"#,
    )?;
    let run = wiki.create("notes/raw");
    assert_eq!(fs::read(wiki.root.join("notes/draft.md"))?, b"Unrelated.\n");
    assert!(!wiki.root.join("notes/_index.md").try_exists()?);
    assert_eq!(
        fs::read_to_string(wiki.root.join("moved/raw/_index.md"))?,
        DRAFT
    );
    assert!(matches!(run.result, Err(NewError::Update(_))), "{run:?}");
    Ok(())
}

/// Checks that the sweep never adopts an ignored page that appears after pre-flight.
#[test]
fn the_sweep_checks_ignore_rules_for_new_pages() -> TestResult {
    let mut wiki = wiki()?;
    fs::write(wiki.root.join(".gitignore"), "generated.md\n")?;
    wiki.on_git(
        "ls-files",
        r#"if test -f "$root/fresh/_index.md" && test ! -e "$root/generated.md"; then
            echo 'Generated.' > "$root/generated.md"
        fi"#,
    )?;
    wiki.create("fresh").result?;
    assert_eq!(
        fs::read_to_string(wiki.root.join("generated.md"))?,
        "Generated.\n"
    );
    let index = fs::read_to_string(wiki.root.join("_index.md"))?;
    assert!(index.contains("[[fresh/_index|fresh/]]"), "{index}");
    assert!(!index.contains("generated"), "{index}");
    Ok(())
}

/// Checks that a sweep cannot replace settings twice if they disappear after restoration.
#[test]
fn a_lost_restore_stops_the_parent_sweep() -> TestResult {
    let mut wiki = wiki()?;
    let marker = wiki.root.join(".wiki/settings.json");
    fs::remove_file(&marker)?;
    wiki.on_git("status", r#"rm "$root/.wiki/settings.json""#)?;
    let Run { result, notices } = wiki.create("notes/fresh");
    assert!(
        matches!(
            result,
            Err(NewError::Update(UpdateError::Settings(
                CheckSettingsError::Changed
            )))
        ),
        "{result:?}"
    );
    assert!(
        notices
            .iter()
            .any(|notice| matches!(notice, Notice::SettingsRestore { .. }))
    );
    assert!(!marker.try_exists()?);
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/fresh/_index.md"))?,
        DRAFT.replace("notes/raw", "notes/fresh")
    );
    wiki.assert_pending()
}

/// Checks that a conflict saved after publication survives alongside the new index.
#[test]
fn a_late_conflict_preserves_both_edits() -> TestResult {
    let mut wiki = wiki()?;
    wiki.on_git("status", r#"echo '<<<<<<< HEAD' > "$root/notes/bare.md""#)?;
    let error = wiki.create("notes/raw").result.expect_err("a conflict");
    assert!(
        matches!(error, NewError::Update(UpdateError::Conflicted(_))),
        "{error}"
    );
    assert_eq!(
        fs::read(wiki.root.join("notes/bare.md"))?,
        b"<<<<<<< HEAD\n"
    );
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/_index.md"))?,
        PARENT
    );
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/raw/_index.md"))?,
        DRAFT
    );
    Ok(())
}

/// Checks that the sweep stops if the new section becomes a wiki itself.
#[test]
fn a_nested_wiki_keeps_its_index_and_settings() -> TestResult {
    let mut wiki = wiki()?;
    wiki.on_git(
        "ls-files",
        r#"if test -f "$root/notes/raw/_index.md"; then
            mkdir -p "$root/notes/raw/.wiki"
            echo '{}' > "$root/notes/raw/.wiki/settings.json"
        fi"#,
    )?;
    let error = wiki.create("notes/raw").result.expect_err("a nested wiki");
    assert!(
        matches!(error, NewError::Update(UpdateError::Nested(_))),
        "{error}"
    );
    let folder = wiki.root.join("notes/raw");
    assert_eq!(fs::read(folder.join(".wiki/settings.json"))?, b"{}\n");
    assert_eq!(fs::read_to_string(folder.join("_index.md"))?, DRAFT);
    wiki.assert_pending()
}

/// Checks that counts add the new folder to the surveyed wiki without picking up a later page.
#[test]
fn the_count_refresh_includes_the_new_section() -> TestResult {
    let mut wiki = wiki()?;
    wiki.on_git("status", r#"echo 'one two' > "$root/late.md""#)?;
    wiki.create("notes/fresh").result?;
    assert!(wiki.root.join("late.md").is_file());
    let cache = fs::read_to_string(wiki.root.join(counts::CACHE).join(counts::COUNTS))?;
    let Value::Dict(entries) = json::loads(&cache)? else {
        anyhow::bail!("expected a count for each surveyed page");
    };
    let mut paths: Vec<_> = entries.iter().map(|(path, _)| path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        [
            "_index.md",
            "notes/_index.md",
            "notes/bare.md",
            "notes/fresh/_index.md",
            "notes/raw/_index.md"
        ]
    );
    Ok(())
}

/// Checks that unavailable ignore rules are reported for the target and the sweep.
#[test]
fn failed_ignore_probes_warn_and_continue() -> TestResult {
    let mut wiki = wiki()?;
    wiki.on_git("check-ignore", "exit 128")?;
    let Run { result, notices } = wiki.create("notes/fresh");
    result?;
    let warned = notices
        .iter()
        .take_while(|notice| matches!(notice, Notice::GitFenceUnavailable))
        .count();
    assert_eq!(warned, 2, "{notices:?}");
    assert!(!notices[warned..].contains(&Notice::GitFenceUnavailable));
    assert!(wiki.root.join("notes/fresh/_index.md").is_file());
    Ok(())
}

/// Checks that an installed git that cannot start stops the target check.
#[test]
fn a_git_spawn_error_aborts_creation() -> TestResult {
    let mut wiki = wiki()?;
    let bin = wiki.root.join(".wiki");
    fs::write(bin.join("git"), "#!/bin/sh\n")?;
    wiki.git = support::git_on(bin.as_os_str());
    let error = wiki
        .create("notes/fresh")
        .result
        .expect_err("Git cannot start");
    assert!(matches!(error, NewError::Fence(_)), "{error}");
    assert!(!wiki.root.join("notes/fresh").exists());
    wiki.assert_pending()
}

/// Checks that a permission error identifies the obstacle before a partial index appears.
#[test_case("notes/raw", 0o000, "notes/fresh" ; "unreadable sibling folder")]
#[test_case("notes/bare.md", 0o000, "notes/fresh" ; "unreadable sibling page")]
#[test_case("notes", 0o555, "notes/fresh" ; "unwritable parent")]
#[test_case("notes/raw", 0o555, "notes/raw" ; "unwritable target")]
#[test_case(".wiki", 0o555, "notes/fresh" ; "unwritable marker directory")]
fn a_permission_error_leaves_the_sweep_pending(path: &str, mode: u32, name: &str) -> TestResult {
    let wiki = wiki()?;
    if path == ".wiki" {
        fs::remove_file(wiki.root.join(".wiki/settings.json"))?;
    }
    let locked = wiki.root.join(path);
    let original = fs::metadata(&locked)?.permissions();
    fs::set_permissions(&locked, fs::Permissions::from_mode(mode))?;
    let run = wiki.create(name);
    fs::set_permissions(&locked, original)?;
    let error = run.result.expect_err("the path is locked").to_string();
    assert!(
        error.contains("Permission denied") && error.contains(path),
        "{error}"
    );
    assert!(!wiki.root.join("notes/fresh").exists());
    assert!(!wiki.root.join("notes/raw/_index.md").exists());
    wiki.assert_pending()
}

/// Checks that an embedded NUL from a library caller is refused at the offending segment.
#[test_case("notes/a\0b" ; "the folder")]
#[test_case("a\0b/c" ; "a parent")]
fn the_name_may_not_hold_a_nul(name: &str) -> TestResult {
    let wiki = wiki()?;
    let error = wiki.create(name).result.expect_err("invalid path");
    assert!(matches!(error, NewError::InvalidName { part, .. } if part == "a\0b"));
    wiki.assert_pending()
}

/// Checks that a directory above the indexed parent is never opened as an index.
#[test]
fn a_directory_at_an_ancestor_index_is_left_alone() -> TestResult {
    let wiki = wiki()?;
    fs::remove_file(wiki.root.join("_index.md"))?;
    fs::create_dir(wiki.root.join("_index.md"))?;
    wiki.create("notes/fresh").result?;
    assert!(wiki.root.join("notes/fresh/_index.md").is_file());
    assert!(wiki.root.join("_index.md").is_dir());
    Ok(())
}

/// Makes an indexed parent with a bare page and a folder of raw files.
fn wiki() -> TestResult<Wiki> {
    Wiki::new(&[
        (".wiki/settings.json", "{}\n"),
        (
            "_index.md",
            "---\nname: wiki\ndesc: Wiki.\n---\n\n# wiki\n\n***\n",
        ),
        ("notes/_index.md", PARENT),
        ("notes/bare.md", "Bare.\n"),
        ("notes/raw/code.py", "print(1)\n"),
    ])
}

impl Wiki {
    /// Checks that a refusal did not adopt the page or regenerate the parent.
    fn assert_pending(&self) -> TestResult {
        assert_eq!(
            fs::read_to_string(self.root.join("notes/_index.md"))?,
            PARENT
        );
        assert_eq!(
            fs::read_to_string(self.root.join("notes/bare.md"))?,
            "Bare.\n"
        );
        assert!(!self.root.join(".wiki/cache").exists());
        Ok(())
    }

    /// Prepares the section without creating its index.
    fn prepare(&self) -> Result<Draft, NewError> {
        new::prepare(
            &mut self.listing(),
            &self.settings,
            "notes/raw",
            "Notes.",
            "Overview.",
            PINNED,
            support::running(),
        )
        .result
    }

    /// Runs `new` at a fixed instant.
    fn create(&self, name: &str) -> Run<RelativePath, NewError> {
        new::new(
            &mut self.listing(),
            &self.settings,
            name,
            "Notes.",
            "Overview.",
            PINNED,
            support::running(),
        )
    }

    /// Runs a competing edit at a git command, then delegates to real git.
    fn on_git(&mut self, command: &str, edit: &str) -> TestResult {
        let initialized = self
            .git
            .run(&self.root, &["init", "-q"], None, support::running())?
            .ok_or_else(|| anyhow::anyhow!("git is required"))?;
        anyhow::ensure!(initialized.status.success(), "git init failed");
        self.git = support::intercept_git(self.dir.path(), &self.root, command, edit)?;
        Ok(())
    }
}
