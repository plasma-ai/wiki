//! Tests for the file and policy changes that can race section creation.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::git::Git;
use wiki_core::new;
use wiki_core::new::Draft;
use wiki_core::new::NewError;
use wiki_core::notice::Notice;
use wiki_core::settings::CheckSettingsError;
use wiki_core::settings::Settings;
use wiki_core::update;
use wiki_core::update::UpdateError;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::json;
use wiki_pytext::json::Value;

use crate::support;
use crate::support::TestResult;
use crate::support::files;

/// A parent with work pending whenever the sweep runs.
const PARENT: &str = "---\nname: notes\ndesc: Notes.\n---\n\n# notes\n\n[[_index|..]]\n\n***\n";

/// The start of 2026 in Unix seconds.
const PINNED: Option<i64> = Some(1_767_225_600);

/// Checks that a later sweep dates the new rows and keeps the draft's creation stamp.
#[test]
fn a_draft_retains_its_creation_time_when_the_sweep_adds_rows() -> TestResult {
    let wiki = Wiki::new()?;
    fs::write(wiki.root.join(".wiki/settings.json"), r#"{"extra":1}"#)?;
    let Run { result, notices } = wiki.prepare("notes/raw");
    let draft = result?;
    assert!(matches!(
        notices.as_slice(),
        [Notice::SettingsWarning { .. }]
    ));
    assert!(!wiki.root.join("notes/raw/_index.md").exists());
    wiki.assert_pending()?;
    new::write_index(&draft, support::running())?;

    let settings = Settings::new(wiki.root.clone(), Vec::new());
    let mut listing = Listing::new(
        wiki.root.clone(),
        PatternSource::Settings(&settings),
        &wiki.git,
    );
    let Run { result, notices } = update::write_warned(
        &mut listing,
        &settings,
        &draft,
        None,
        Some(1_767_312_000),
        support::running(),
    );
    result?;
    assert!(
        matches!(notices.first(), Some(Notice::PageAdopt { path, .. }) if path == "notes/bare.md"),
        "{notices:?}"
    );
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
    let wiki = Wiki::new()?;
    let draft = wiki.prepare("notes/raw").result?;
    new::write_index(&draft, support::running())?;
    let moved = wiki.top.path().join("moved");
    fs::rename(wiki.root.join("notes"), &moved)?;
    symlink(".", wiki.root.join("notes"))?;
    let unrelated = wiki.root.join("draft.md");
    fs::write(&unrelated, "Unrelated.\n")?;

    let settings = Settings::new(wiki.root.clone(), Vec::new());
    let mut listing = Listing::new(
        wiki.root.clone(),
        PatternSource::Settings(&settings),
        &wiki.git,
    );
    let run = update::write_warned(
        &mut listing,
        &settings,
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
    assert!(run.result.is_err(), "{run:?}");
    assert!(!wiki.root.join(".wiki/cache").exists());
    Ok(())
}

/// Checks that an editor can claim the index even with a broken link.
#[test_case(false ; "a regular file")]
#[test_case(true ; "a dangling link")]
fn an_editor_wins_between_preparation_and_creation(link: bool) -> TestResult {
    let wiki = Wiki::new()?;
    let draft = wiki.prepare("notes/raw").result?;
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

/// Checks that even a missing settings file cannot change underneath the draft.
#[test_case(false ; "an editor adds an exclusion")]
#[test_case(true ; "a settings link loses its target")]
fn a_policy_change_stops_creation_before_the_index(lost: bool) -> TestResult {
    let mut wiki = Wiki::new()?;
    let marker = wiki.root.join(".wiki/settings.json");
    let target = wiki.root.join(".wiki/policy");
    fs::remove_file(&marker)?;
    if lost {
        fs::write(&target, r#"{"titles":{"required":true}}"#)?;
        symlink("policy", &marker)?;
        wiki.on_git("check-ignore", r#"rm -f "$wiki/.wiki/policy""#)?;
    } else {
        wiki.on_git(
            "check-ignore",
            r#"echo '{"exclude":{"patterns":["notes/raw"]}}' > "$wiki/.wiki/settings.json""#,
        )?;
    }

    let error = wiki
        .create("notes/raw")
        .result
        .expect_err("an edit should stop creation");
    assert!(
        matches!(error, NewError::Settings(CheckSettingsError::Changed)),
        "{error}"
    );
    if lost {
        assert_eq!(fs::read_link(marker)?, Path::new("policy"));
        assert!(!target.try_exists()?);
    } else {
        assert_eq!(
            fs::read_to_string(marker)?,
            "{\"exclude\":{\"patterns\":[\"notes/raw\"]}}\n"
        );
    }
    assert!(!wiki.root.join("notes/raw/_index.md").exists());
    wiki.assert_pending()
}

/// Checks that swapping a directory for a link cannot redirect a cleared draft.
#[test_case("notes/raw" ; "target")]
#[test_case("notes" ; "parent")]
fn a_link_cannot_redirect_the_write(folder: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let draft = wiki.prepare("notes/raw").result?;
    let folder = wiki.root.join(folder);
    let outside = wiki.top.path().join("outside");
    fs::create_dir(&outside)?;
    fs::rename(&folder, wiki.top.path().join("original"))?;
    symlink(&outside, &folder)?;

    let error = new::write_index(&draft, support::running()).expect_err("a folder was replaced");
    assert!(matches!(error, NewError::Folder(_)), "{error}");
    assert_eq!(fs::read_dir(outside)?.count(), 0);
    Ok(())
}

/// Checks that a prepared section cannot be published in a different directory at the same path.
#[test_case("" ; "another wiki")]
#[test_case("notes" ; "another parent")]
fn a_replacement_directory_cannot_inherit_a_draft(folder: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let draft = wiki.prepare("notes/raw").result?;
    let moved = wiki.top.path().join("moved");
    fs::rename(wiki.root.join(folder), &moved)?;
    fs::create_dir_all(wiki.root.join("notes/raw"))?;
    new::write_index(&draft, support::running()).expect_err("the directory changed");
    assert!(!wiki.root.join("notes/raw/_index.md").try_exists()?);
    Ok(())
}

/// Checks that a new section stays with its parent if another folder takes the parent's name.
#[test]
fn a_replacement_during_the_sweep_gets_no_parent_edits() -> TestResult {
    let mut wiki = Wiki::new()?;
    wiki.on_git(
        "ls-files",
        r#"if test -f "$wiki/notes/raw/_index.md"; then
            mv "$wiki/notes" "$wiki/moved"
            mkdir "$wiki/notes"
            echo 'Unrelated.' > "$wiki/notes/draft.md"
        fi"#,
    )?;
    let run = wiki.create("notes/raw");
    assert_eq!(fs::read(wiki.root.join("notes/draft.md"))?, b"Unrelated.\n");
    assert!(!wiki.root.join("notes/_index.md").try_exists()?);
    assert!(fs::read_to_string(wiki.root.join("moved/raw/_index.md"))?.ends_with("Overview.\n"));
    assert!(run.result.is_err(), "{run:?}");
    Ok(())
}

/// Checks that the sweep never adopts an ignored page that appears after pre-flight.
#[test]
fn the_sweep_checks_ignore_rules_for_new_pages() -> TestResult {
    let mut wiki = Wiki::new()?;
    fs::write(wiki.root.join(".gitignore"), "generated.md\n")?;
    wiki.on_git(
        "ls-files",
        r#"if test -f "$wiki/fresh/_index.md" && test ! -e "$wiki/generated.md"; then echo 'Generated.' > "$wiki/generated.md"; fi"#,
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

/// Checks that even a file holding only defaults cannot be restored after deletion.
#[test]
fn a_removed_marker_stops_creation() -> TestResult {
    let mut wiki = Wiki::new()?;
    wiki.on_git("check-ignore", r#"rm -f "$wiki/.wiki/settings.json""#)?;
    let result = wiki.create("notes/fresh").result;
    assert!(matches!(
        result,
        Err(NewError::Settings(CheckSettingsError::Changed))
    ));
    assert!(!wiki.root.join(".wiki/settings.json").try_exists()?);
    assert!(!wiki.root.join("notes/fresh").try_exists()?);
    wiki.assert_pending()
}

/// Checks that a sweep cannot replace settings twice if they disappear after restoration.
#[test]
fn a_lost_restore_stops_the_parent_sweep() -> TestResult {
    let mut wiki = Wiki::new()?;
    let marker = wiki.root.join(".wiki/settings.json");
    fs::remove_file(&marker)?;
    wiki.on_git("status", r#"rm "$wiki/.wiki/settings.json""#)?;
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
    assert!(fs::read_to_string(wiki.root.join("notes/fresh/_index.md"))?.ends_with("Overview.\n"));
    wiki.assert_pending()
}

/// Checks that a later refusal leaves the complete draft but no parent edits.
#[test_case("status", r#"rm "$wiki/.wiki/policy""#, "settings" ; "the marker loses its target")]
#[test_case("status", r#"echo '<<<<<<< HEAD' > "$wiki/notes/bare.md""#, "conflict" ; "a neighboring page acquires a conflict")]
#[test_case("ls-files", r#"if test -f "$wiki/notes/raw/_index.md"; then mkdir -p "$wiki/notes/raw/.wiki"; echo '{}' > "$wiki/notes/raw/.wiki/settings.json"; fi"#, "nested" ; "a nested wiki appears")]
fn a_refused_sweep_keeps_the_authored_index(command: &str, edit: &str, cause: &str) -> TestResult {
    let mut wiki = Wiki::new()?;
    let marker = wiki.root.join(".wiki/settings.json");
    let target = wiki.root.join(".wiki/policy");
    fs::rename(&marker, &target)?;
    symlink("policy", &marker)?;
    wiki.on_git(command, edit)?;
    let error = wiki
        .create("notes/raw")
        .result
        .expect_err("an edit should stop creation");
    let NewError::Update(error) = error else {
        anyhow::bail!("the sweep should refuse: {error}");
    };
    match cause {
        "settings" => {
            assert!(matches!(error, UpdateError::Settings(_)), "{error}");
            assert_eq!(fs::read_link(marker)?, Path::new("policy"));
            assert!(!target.try_exists()?);
        }
        "conflict" => {
            assert!(matches!(error, UpdateError::Conflicted(_)), "{error}");
            assert_eq!(
                fs::read_to_string(wiki.root.join("notes/bare.md"))?,
                "<<<<<<< HEAD\n"
            );
        }
        "nested" => assert!(matches!(error, UpdateError::Nested(_)), "{error}"),
        _ => anyhow::bail!("unknown refusal {cause}"),
    }
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/_index.md"))?,
        PARENT
    );
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/raw/_index.md"))?,
        "---\nname: notes/raw\ndesc: Notes.\ntags: []\nsources: []\ncreated: 2026-01-01T00:00:00Z\n\
         updated: 2026-01-01T00:00:00Z\n---\n\n# notes/raw\n\n***\n\nOverview.\n"
    );
    Ok(())
}

/// Checks that counts add the new folder to the surveyed wiki without picking up a later page.
#[test]
fn the_count_refresh_includes_the_new_section() -> TestResult {
    let mut wiki = Wiki::new()?;
    wiki.on_git("status", r#"echo 'one two' > "$wiki/late.md""#)?;
    wiki.create("notes/fresh").result?;
    assert!(wiki.root.join("late.md").is_file());
    let cache = fs::read_to_string(wiki.root.join(".wiki/cache/word_counts.v2.json"))?;
    let Value::Dict(entries) = json::loads(&cache)? else {
        anyhow::bail!("expected a count for each surveyed page");
    };
    let paths: Vec<_> = entries.iter().map(|(path, _)| path.as_str()).collect();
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
    let mut wiki = Wiki::new()?;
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
    let mut wiki = Wiki::new()?;
    let bin = wiki.root.join(".wiki");
    fs::write(bin.join("git"), "#!/bin/sh\n")?;
    wiki.git = support::git_on(bin.as_os_str());
    let error = wiki.create("notes/fresh").result.unwrap_err();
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
    let wiki = Wiki::new()?;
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
    let wiki = Wiki::new()?;
    let error = wiki.create(name).result.expect_err("invalid path");
    assert!(matches!(error, NewError::InvalidName { part, .. } if part == "a\0b"));
    wiki.assert_pending()
}

/// Checks that a folder before `..` must exist even where normalization removes it.
#[test]
fn a_missing_parent_cannot_be_cancelled() -> TestResult {
    let wiki = Wiki::new()?;
    let name = "notes/missing/../fresh";
    let error = wiki.create(name).result.expect_err("invalid path");
    assert!(matches!(error, NewError::NoParent { parent } if parent == "notes/missing/.."));
    assert!(!wiki.root.join("notes/fresh").exists());
    wiki.assert_pending()?;

    fs::create_dir(wiki.root.join("notes/missing"))?;
    assert_eq!(wiki.create(name).result?.as_str(), "notes/fresh/_index.md");
    assert!(wiki.root.join("notes/raw/_index.md").is_file());
    Ok(())
}

/// Checks that a link hidden by two dots cannot redirect the typed parent.
#[test]
fn a_symlink_cannot_be_cancelled() -> TestResult {
    let wiki = Wiki::new()?;
    let deep = wiki.top.path().join("outside/deep");
    fs::create_dir_all(&deep)?;
    symlink(deep, wiki.root.join("notes/jump"))?;
    let error = wiki
        .create("notes/jump/../fresh")
        .result
        .expect_err("linked parent");
    assert!(matches!(error, NewError::Symlink { crossed } if crossed == "notes/jump"));
    assert!(!wiki.root.join("notes/fresh").exists());
    assert!(!wiki.top.path().join("outside/fresh").exists());
    wiki.assert_pending()
}

/// Checks that authored conflict markers are judged as the sweep will read them.
#[test_case("Notes.", "Intro\r<<<<<<< HEAD\rTail" ; "carriage return in content")]
#[test_case("Notes.\r\n>>>>>>>\r\nTail", "Overview." ; "CRLF in description")]
fn conflict_markers_stop_creation_on_any_line_ending(desc: &str, content: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let settings = Settings::new(wiki.root.clone(), Vec::new());
    let mut listing = Listing::new(
        wiki.root.clone(),
        PatternSource::Settings(&settings),
        &wiki.git,
    );
    let run = new::new(
        &mut listing,
        &settings,
        "notes/fresh",
        desc,
        content,
        PINNED,
        support::running(),
    );
    assert!(matches!(run.result, Err(NewError::AuthoredConflict)));
    assert!(!wiki.root.join("notes/fresh").exists());
    wiki.assert_pending()
}

/// Checks that a directory above the indexed parent is never opened as an index.
#[test]
fn a_directory_at_an_ancestor_index_is_left_alone() -> TestResult {
    let wiki = Wiki::new()?;
    fs::remove_file(wiki.root.join("_index.md"))?;
    fs::create_dir(wiki.root.join("_index.md"))?;
    wiki.create("notes/fresh").result?;
    assert!(wiki.root.join("notes/fresh/_index.md").is_file());
    assert!(wiki.root.join("_index.md").is_dir());
    Ok(())
}

/// Checks that the on-disk spelling governs exclusions and the written name.
#[test]
fn a_case_folding_volume_uses_the_parent_spelling_on_disk() -> TestResult {
    let wiki = Wiki::new()?;
    if !wiki.root.join("NOTES").try_exists()? {
        eprintln!("skipped: the temporary volume does not fold case");
        return Ok(());
    }
    let marker = wiki.root.join(".wiki/settings.json");
    fs::write(&marker, r#"{"exclude":{"patterns":["notes"]}}"#)?;
    let error = wiki.create("NOTES/fresh").result.unwrap_err();
    assert!(matches!(error, NewError::Excluded { pattern } if pattern == "notes"));
    assert!(!wiki.root.join("notes/fresh").exists());
    fs::write(marker, "{}\n")?;
    let created = wiki.create("NOTES/fresh").result?;
    assert_eq!(created.as_str(), "notes/fresh/_index.md");
    assert!(
        fs::read_to_string(wiki.root.join(created.as_str()))?
            .starts_with("---\nname: notes/fresh\n")
    );
    Ok(())
}

/// Checks that a cancelled run writes neither the section nor its parent's pending changes.
#[test]
fn an_interrupted_run_does_not_create_the_folder() -> TestResult {
    let wiki = Wiki::new()?;
    let stopped = AtomicBool::new(true);
    let error = wiki
        .create_with("notes/fresh", Context::new(&stopped))
        .result
        .unwrap_err();
    assert!(matches!(error, NewError::Interrupted(_)), "{error}");
    assert!(!wiki.root.join("notes/fresh").exists());
    wiki.assert_pending()
}

/// A wiki with an indexed parent, a bare page and a folder of raw files.
struct Wiki {
    top: TempDir,
    root: PathBuf,
    git: Git,
}

impl Wiki {
    /// Sets up the pending work beside each prospective section.
    fn new() -> TestResult<Self> {
        let top = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = top.path().canonicalize()?.join("wiki");
        files(
            &root,
            &[
                (".wiki/settings.json", "{}\n"),
                (
                    "_index.md",
                    "---\nname: wiki\ndesc: Wiki.\n---\n\n# wiki\n\n***\n",
                ),
                ("notes/_index.md", PARENT),
                ("notes/bare.md", "Bare.\n"),
                ("notes/raw/code.py", "print(1)\n"),
            ],
        )?;
        Ok(Self {
            top,
            root,
            git: support::git(),
        })
    }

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
    fn prepare(&self, name: &str) -> Run<Draft, NewError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        new::prepare(
            &mut listing,
            &settings,
            name,
            "Notes.",
            "Overview.",
            PINNED,
            support::running(),
        )
    }

    /// Runs `new` at a fixed instant.
    fn create(&self, name: &str) -> Run<RelativePath, NewError> {
        self.create_with(name, support::running())
    }

    /// Runs `new` under the supplied cancellation flag.
    fn create_with(&self, name: &str, context: Context<'_>) -> Run<RelativePath, NewError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        new::new(
            &mut listing,
            &settings,
            name,
            "Notes.",
            "Overview.",
            PINNED,
            context,
        )
    }

    /// Runs a competing edit at a git command, then delegates to real git.
    fn on_git(&mut self, command: &str, edit: &str) -> TestResult {
        let initialized = self
            .git
            .run(&self.root, &["init", "-q"], None, support::running())?
            .ok_or_else(|| anyhow::anyhow!("git is required"))?;
        anyhow::ensure!(initialized.status.success(), "git init failed");
        let bin = self.top.path().join("bin");
        fs::create_dir(&bin)?;
        let program = bin.join("git");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nset -e\nfor arg; do if test \"$arg\" = {command}; then {edit}; fi; done\n\
                 PATH=\"${{PATH#*:}}\" exec git \"$@\"\n"
            ),
        )?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let search = env::join_paths([bin].into_iter().chain(env::split_paths(&support::path())))?;
        let mut vars = support::vars(self.top.path(), search);
        vars.push(("wiki".into(), self.root.clone().into()));
        self.git = Git::new(vars);
        Ok(())
    }
}
