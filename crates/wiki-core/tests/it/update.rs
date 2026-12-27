//! Tests for hand edits, policy changes and files that move during a sweep.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Barrier;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use std::time::UNIX_EPOCH;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::counts;
use wiki_core::edited;
use wiki_core::git::Git;
use wiki_core::new;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::settings::SETTINGS;
use wiki_core::settings::Settings;
use wiki_core::sweep;
use wiki_core::sweep::Asked;
use wiki_core::sweep::SweepError;
use wiki_core::update;
use wiki_core::update::UpdateError;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::Tree;
use wiki_core::walk::WalkError;
use wiki_pytext::json;
use wiki_pytext::json::Value;

use crate::support;
use crate::support::TestResult;
use crate::support::files;

/// A change to the policy invalidates the whole sweep.
const SETTINGS_CHANGED: &str =
    ".wiki/settings.json changed during the run. Check or restore it before rerunning.";

/// A complete tree with one folder and one page.
const ROOT: &str = "---\nname: wiki\ndesc: Library.\ncreated: 2026-01-01T00:00:00Z\n\
    updated: 2026-01-01T00:00:00Z\n---\n\n# wiki\n\n[[notes/_index|notes/]]: Notes.\n\n***\n";
const NOTES: &str = "---\nname: notes\ndesc: Notes.\ncreated: 2026-01-01T00:00:00Z\n\
    updated: 2026-01-01T00:00:00Z\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/p|p]]: A note.\n\n***\n";
const PAGE: &str = "---\nname: notes/p\ndesc: A note.\ncreated: 2026-01-01T00:00:00Z\n\
    updated: 2026-01-01T00:00:00Z\n---\n\n# notes/p\n\nDraft.\n";

/// A clean wiki below a potential repository root.
struct Wiki {
    _guard: TempDir,
    top: PathBuf,
    root: PathBuf,
    git: Git,
}

impl Wiki {
    /// Writes the three files directly so no sweep or cache precedes the test.
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let top = guard.path().canonicalize()?;
        let root = top.join("wiki");
        files(
            &root,
            &[
                (SETTINGS, "{}\n"),
                ("_index.md", ROOT),
                ("notes/_index.md", NOTES),
                ("notes/p.md", PAGE),
            ],
        )?;
        fs::create_dir_all(top.join("home/git"))?;
        let git = Git::new(support::vars(&top.join("home"), support::path()));
        Ok(Self {
            _guard: guard,
            top,
            root,
            git,
        })
    }

    /// Commits the wiki and edits a page without advancing its stamp.
    fn edited() -> TestResult<Self> {
        let wiki = Self::new()?;
        wiki.commit()?;
        edit(
            &wiki.root.join("notes/p.md"),
            &PAGE.replace("Draft.", "Edited."),
            120,
        )?;
        Ok(wiki)
    }

    /// Runs Git above the wiki, as a project would.
    fn git(&self, args: &[&str]) -> TestResult {
        let mut command = vec!["-c", "user.name=Test", "-c", "user.email=test@example.com"];
        command.extend(args);
        let output = self
            .git
            .run(&self.top, &command, None, support::running())?
            .ok_or_else(|| anyhow::anyhow!("Git was not found"))?;
        anyhow::ensure!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    /// Records the initial files in HEAD.
    fn commit(&self) -> TestResult {
        self.git(&["init", "-q"])?;
        self.git(&["add", "wiki"])?;
        self.git(&["commit", "-qm", "First publication"])
    }

    /// Intercepts one Git operation to change the checkout or the answer during a run.
    fn intercept(&mut self, operation: &str, action: &str) -> TestResult {
        self.git = support::intercept_git(&self.top.join("home"), &self.root, operation, action)?;
        Ok(())
    }

    /// Reads policy anew for each independent operation.
    fn settings(&self) -> Settings {
        Settings::new(self.root.clone(), Vec::new())
    }

    /// Lists the checkout under the supplied policy.
    fn listing<'a>(&'a self, settings: &'a Settings) -> Listing<'a> {
        Listing::new(
            self.root.clone(),
            PatternSource::Settings(settings),
            &self.git,
        )
    }

    /// Records a walk before a competing change.
    fn walk(&self) -> TestResult<Tree> {
        Ok(self
            .listing(&self.settings())
            .walk(&RelativePath::root(), support::running())
            .result?)
    }

    /// Previews the whole wiki.
    fn check(&self) -> Run<Vec<RelativePath>, UpdateError> {
        let settings = self.settings();
        update::check(
            &mut self.listing(&settings),
            &settings,
            "",
            Some(support::JAN_2_2026),
            support::running(),
        )
    }

    /// Writes only the requested subtree and refreshes counts.
    fn write(&self, scope: &str) -> Run<Vec<RelativePath>, UpdateError> {
        self.write_with(scope, &self.settings(), support::running())
    }

    /// Runs with a policy already read or an interrupt supplied by the caller.
    fn write_with(
        &self,
        scope: &str,
        settings: &Settings,
        context: Context<'_>,
    ) -> Run<Vec<RelativePath>, UpdateError> {
        update::write(
            &mut self.listing(settings),
            settings,
            scope,
            Some(support::JAN_2_2026),
            context,
        )
    }

    /// Refreshes counts against the walk made before a competing change.
    fn refresh(&self, tree: &Tree) -> Run<counts::Counts, counts::CountsError> {
        update::refresh(
            &mut self.listing(&self.settings()),
            Some(tree),
            support::running(),
        )
    }

    /// Reads the paths that reached the cache without refreshing it.
    fn cached(&self) -> TestResult<Vec<String>> {
        let path = self.root.join(support::COUNTS);
        let Value::Dict(entries) = json::parse(&fs::read_to_string(path)?)? else {
            anyhow::bail!("expected counts by page");
        };
        let mut paths: Vec<_> = entries.into_iter().map(|(path, _)| path).collect();
        paths.sort();
        Ok(paths)
    }
}

/// Writes an edit a fixed number of seconds after the page's original stamp.
fn edit(path: &Path, text: &str, seconds: u64) -> TestResult {
    fs::write(path, text)?;
    fs::File::options().write(true).open(path)?.set_modified(
        UNIX_EPOCH + Duration::from_secs(support::JAN_1_2026.unsigned_abs() + seconds),
    )?;
    Ok(())
}

/// Returns only hand edits, in the order they were reported.
fn restamped(notices: &[Notice]) -> Vec<&str> {
    notices
        .iter()
        .filter_map(|notice| match notice {
            Notice::Restamp { path } => Some(path.as_str()),
            _ => None,
        })
        .collect()
}

/// Checks that an edit saved with carriage returns is settled even within the grace period.
#[test_case("\n", "Draft.", false ; "line endings only")]
#[test_case("\n", "Edited.", true ; "an edit saved with CRLF")]
#[test_case("\r", "Edited.", true ; "a committed stamp between carriage returns")]
fn normalizing_line_endings_restamps_only_content_changes(
    committed_ending: &str,
    body: &str,
    edited: bool,
) -> TestResult {
    let wiki = Wiki::new()?;
    let path = wiki.root.join("notes/p.md");
    fs::write(&path, PAGE.replace('\n', committed_ending))?;
    wiki.commit()?;
    let text = PAGE.replace("Draft.", body);
    edit(&path, &text.replace('\n', "\r\n"), 5)?;
    let Run { result, notices } = wiki.write("");
    assert_eq!(result?, [RelativePath::new("notes/p.md")?]);
    let expected = if edited {
        assert_eq!(restamped(&notices), ["notes/p.md"]);
        text.replace("updated: 2026-01-01", "updated: 2026-01-02")
    } else {
        assert!(restamped(&notices).is_empty());
        text
    };
    assert_eq!(fs::read_to_string(path)?, expected);
    assert!(wiki.write("").result?.is_empty());
    Ok(())
}

/// Checks that even an edited index with an explicit YAML key is left intact.
#[test]
fn a_restamp_never_turns_an_unsafe_block_into_a_repairable_one() -> TestResult {
    let wiki = Wiki::new()?;
    let index = wiki.root.join("_index.md");
    let malformed = "\u{feff}---\nupdated: ~\nname: a/page\n? complex\n: v\ntags: []\n\
        updated: {a: 1,\n  b: 2}\nname: a/page\ncreated:\n...\n\n---\nupdated: 1\n---\n\n\
        - [x](x.md) - gone\n\n***\n\nauthored\n";
    fs::write(&index, malformed)?;
    wiki.commit()?;
    let saved = format!("{malformed}\nEdited by hand.\n");
    edit(&index, &saved, 120)?;
    let Run { result, notices } = wiki.write("");
    assert!(result?.is_empty());
    assert!(
        matches!(notices.first(), Some(Notice::FrontmatterMalformed { path, .. }) if path == "_index.md")
    );
    assert!(restamped(&notices).is_empty());
    assert_eq!(fs::read_to_string(index)?, saved);
    assert!(wiki.check().result?.is_empty());
    Ok(())
}

/// Checks that local drafts, staged additions and deletions, and unstamped pages
/// never inherit an edit from HEAD.
#[test]
fn restamping_needs_a_tracked_page_with_a_committed_stamp() -> TestResult {
    let wiki = Wiki::new()?;
    let plain = wiki.root.join("plain.md");
    fs::write(&plain, "---\nname: plain\ndesc: Plain.\n---\n\nDraft.\n")?;
    wiki.commit()?;
    wiki.git(&["rm", "--cached", "wiki/notes/p.md"])?;
    edit(&plain, "---\nname: plain\ndesc: Plain.\n---\n\nEdit.\n", 90)?;
    let draft = PAGE.replace("Draft.", "Local edit.");
    for name in ["new", "local", "notes/p"] {
        edit(
            &wiki.root.join(format!("{name}.md")),
            &draft.replace("notes/p", name),
            90,
        )?;
    }
    wiki.git(&["add", "wiki/new.md"])?;

    let pending = [
        RelativePath::new("plain.md")?,
        RelativePath::new("_index.md")?,
    ];
    for Run { result, notices } in [wiki.check(), wiki.write("")] {
        assert_eq!(result?, pending);
        assert!(restamped(&notices).is_empty(), "{notices:?}");
    }
    for name in ["new", "local", "notes/p"] {
        assert_eq!(
            fs::read_to_string(wiki.root.join(format!("{name}.md")))?,
            draft.replace("notes/p", name)
        );
    }
    Ok(())
}

/// Checks that decomposed names match the committed page when Git composes arguments.
#[test_case("notes/cafe\u{301}", "notes/café", false ; "page")]
#[test_case("cafe\u{301}/p", "café/p", true ; "folder in HEAD")]
fn composed_git_names_find_the_walked_files(
    path: &str,
    name: &str,
    decomposed: bool,
) -> TestResult {
    let wiki = Wiki::new()?;
    let file = wiki.root.join(format!("{path}.md"));
    fs::create_dir_all(file.parent().expect("in wiki"))?;
    let original = PAGE.replace("notes/p", name);
    fs::write(&file, &original)?;
    if decomposed {
        wiki.git(&["init", "-q"])?;
        wiki.git(&["-c", "core.precomposeUnicode=false", "add", "wiki"])?;
        wiki.git(&["commit", "-qm", "Decomposed folder"])?;
        wiki.git(&["config", "core.precomposeUnicode", "true"])?;
    } else {
        wiki.commit()?;
    }
    edit(&file, &original.replace("Draft.", "Edit."), 120)?;
    let Run { result, notices } = wiki.write("");
    result?;
    assert_eq!(restamped(&notices), [format!("{path}.md")]);
    assert_eq!(
        fs::read_to_string(file)?,
        original
            .replace("Draft.", "Edit.")
            .replace("updated: 2026-01-01", "updated: 2026-01-02")
    );
    Ok(())
}

/// Checks that a tracked edit cannot move to another file with the same normalized name.
#[test]
fn an_excluded_edit_cannot_restamp_a_local_draft() -> TestResult {
    let wiki = Wiki::new()?;
    let tracked = wiki.root.join("café.md");
    let local = wiki.root.join("cafe\u{301}.md");
    let page = PAGE.replace("notes/p", "café");
    fs::write(&tracked, &page)?;
    // A normalizing filesystem cannot hold the two files side by side.
    if local.try_exists()? {
        return Ok(());
    }
    fs::write(
        wiki.root.join(SETTINGS),
        r#"{"exclude":{"patterns":["/café.md"]}}"#,
    )?;
    wiki.commit()?;
    edit(&tracked, &page.replace("Draft.", "Tracked edit."), 120)?;
    let draft = page.replace("Draft.", "Local edit.");
    edit(&local, &draft, 120)?;

    let Run { result, notices } = wiki.write("");
    assert_eq!(result?, [RelativePath::new("_index.md")?]);
    assert!(restamped(&notices).is_empty());
    assert_eq!(fs::read_to_string(local)?, draft);
    Ok(())
}

/// Checks that uncertainty about the committed contents never triggers a speculative stamp.
#[test_case("status", "exit 128" ; "status unavailable")]
#[test_case("--show-prefix", "exit 128" ; "prefix unavailable")]
#[test_case("ls-tree", "exit 128" ; "tree unavailable")]
#[test_case("cat-file", "exit 128" ; "objects unavailable")]
#[test_case("status", r"printf ' M %s\0' wiki/.wiki/settings.json; exit 0" ; "only settings changed")]
#[test_case("ls-tree", r"printf '160000 commit oid\tnotes/p.md\0'; exit 0" ; "submodule")]
#[test_case("cat-file", r"printf 'oid tree 0\n\n'; exit 0" ; "directory")]
#[test_case("cat-file", r"printf 'oid missing\n'; exit 0" ; "missing object")]
#[test_case("cat-file", r#"rm "$root/notes/p.md""# ; "page removed during lookup")]
fn an_unconfirmed_edit_keeps_its_stamp(operation: &str, action: &str) -> TestResult {
    let mut wiki = Wiki::edited()?;
    wiki.intercept(operation, action)?;
    let Run { result, notices } = wiki.check();
    assert!(result?.is_empty());
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that an unusual parent path does not hide an edit inside the wiki.
#[test]
fn restamping_keeps_the_wiki_relative_path() -> TestResult {
    let mut wiki = Wiki::new()?;
    let parent = wiki.top.join("records\narchive");
    fs::create_dir(&parent)?;
    let root = parent.join("wiki");
    fs::rename(&wiki.root, &root)?;
    wiki.root = root;
    wiki.git(&["init", "-q"])?;
    wiki.git(&["add", "records\narchive"])?;
    wiki.git(&["commit", "-qm", "Publish nested wiki"])?;
    edit(
        &wiki.root.join("notes/p.md"),
        &PAGE.replace("Draft.", "Edited."),
        120,
    )?;
    let Run { result, notices } = wiki.check();
    assert_eq!(result?, [RelativePath::new("notes/p.md")?]);
    assert_eq!(restamped(&notices), ["notes/p.md"]);
    Ok(())
}

/// Checks that duplicate status records produce one change and one explanation.
#[test]
fn duplicate_git_records_get_one_restamp() -> TestResult {
    let mut wiki = Wiki::edited()?;
    wiki.intercept(
        "status",
        r"printf ' M %s\0' wiki/notes/p.md wiki/notes/p.md; exit 0",
    )?;
    let Run { result, notices } = wiki.check();
    assert_eq!(result?, [RelativePath::new("notes/p.md")?]);
    assert_eq!(restamped(&notices), ["notes/p.md"]);
    Ok(())
}

/// Checks that batched edits do not reread every enclosing Git tree per page.
#[test]
fn history_reads_scale_with_the_number_of_edits() -> TestResult {
    let mut wiki = Wiki::new()?;
    let mut pages: Vec<_> = (0..200).map(|n| format!("notes/p{n}")).collect();
    fs::create_dir(wiki.root.join("sibling"))?;
    pages.push("sibling/p".to_owned());
    pages.push("overview".to_owned());
    for name in &pages {
        fs::write(
            wiki.root.join(format!("{name}.md")),
            PAGE.replace("notes/p", name),
        )?;
    }
    wiki.commit()?;
    wiki.git(&["repack", "-adq"])?;
    let edited = PAGE.replace("Draft.", "Edited.");
    for name in &pages {
        edit(
            &wiki.root.join(format!("{name}.md")),
            &edited.replace("notes/p", name),
            120,
        )?;
    }
    wiki.intercept(
        "cat-file",
        r#"export GIT_TRACE_PACK_ACCESS="$root/../reads""#,
    )?;
    let Run { result, notices } = wiki.check();
    result?;
    assert_eq!(restamped(&notices).len(), pages.len());
    let reads = fs::read_to_string(wiki.top.join("reads"))?.lines().count();
    assert!(reads < 2 * pages.len(), "{reads} object reads");
    Ok(())
}

/// Checks that a local Git ignore warns only about the untracked page, preserving raw bytes.
#[test]
fn personal_ignores_warn_without_hiding_pages() -> TestResult {
    let wiki = Wiki::new()?;
    wiki.commit()?;
    let ignores = wiki.top.join("home/git/ignore");
    fs::write(&ignores, b"p.md\nsecret[.\xff]md\n")?;
    fs::write(wiki.root.join("notes/secret.md"), "Local.\n")?;
    let Run { result, notices } = wiki.write("");
    result?;
    let expected = Notice::PathUntrackable {
        path: b"notes/secret.md".to_vec(),
        source: ignores.as_os_str().as_encoded_bytes().to_vec(),
        line: 2,
        pattern: b"secret[.\xff]md".to_vec(),
    };
    let warnings: Vec<_> = notices
        .iter()
        .filter(|notice| matches!(notice, Notice::PathUntrackable { .. }))
        .collect();
    assert_eq!(warnings, [&expected]);
    let index = fs::read_to_string(wiki.root.join("notes/_index.md"))?;
    assert!(index.contains("[[notes/p|p]]: A note.\n"), "{index}");
    assert!(index.contains("[[notes/secret|secret]]: ...\n"), "{index}");
    Ok(())
}

/// Checks that incomplete Git data fails before a write, retaining already discovered warnings.
#[test_case("-v", r"printf '%s\0' src 1 kept.md ./notes/kept.md src x secret.md ./notes/secret.md; exit 0",
    "git check-ignore returned an invalid line number: 'x'" ; "invalid ignore line")]
#[test_case("cat-file", "printf 'cut blob 5'; exit 0", "invalid or incomplete response from git cat-file --batch" ; "truncated object header")]
#[test_case("cat-file", r"printf 'oid blob 10\nshort\n'; exit 0",
    "invalid or incomplete response from git cat-file --batch" ; "short object body")]
#[test_case("cat-file", r"printf 'oid blob 5\nshort'; exit 0",
    "invalid or incomplete response from git cat-file --batch" ; "missing object terminator")]
fn malformed_git_answers_preserve_earlier_notices(
    operation: &str,
    action: &str,
    reason: &str,
) -> TestResult {
    let mut wiki = Wiki::edited()?;
    fs::write(wiki.top.join("home/git/ignore"), "secret.md\n")?;
    fs::write(wiki.root.join("notes/secret.md"), "Private.\n")?;
    wiki.intercept(operation, action)?;
    let Run { result, notices } = wiki.write("");
    assert_eq!(result.expect_err("invalid Git data").to_string(), reason);
    assert!(
        matches!(&notices[..], [Notice::PathUntrackable { .. }]),
        "{notices:?}"
    );
    assert_eq!(fs::read(wiki.root.join("notes/secret.md"))?, b"Private.\n");
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/_index.md"))?,
        NOTES
    );
    Ok(())
}

/// Checks that failed or negated matches do not claim a user cannot commit a page.
#[test_case("exit 128" ; "ignore query failed")]
#[test_case(r"printf '%s\0' src 1 '!secret.md' ./notes/secret.md; exit 0" ; "negated match")]
fn an_unconfirmed_ignore_does_not_warn(action: &str) -> TestResult {
    let mut wiki = Wiki::new()?;
    wiki.commit()?;
    fs::write(wiki.top.join("home/git/ignore"), "secret.md\n")?;
    fs::write(wiki.root.join("notes/secret.md"), "Bare.\n")?;
    wiki.intercept("-v", action)?;
    let Run { result, notices } = wiki.check();
    result?;
    assert!(
        !notices
            .iter()
            .any(|notice| matches!(notice, Notice::PathUntrackable { .. }))
    );
    Ok(())
}

/// Checks that a Git executable without permission fails a repository walk.
#[test]
fn an_unstartable_git_is_an_error() -> TestResult {
    let mut wiki = Wiki::new()?;
    wiki.commit()?;
    fs::write(wiki.top.join("git"), "denied")?;
    wiki.git = support::git_on(wiki.top.as_os_str());
    let result = wiki.check().result;
    assert!(
        matches!(result, Err(UpdateError::Walk(WalkError::Git(_)))),
        "{result:?}"
    );
    Ok(())
}

/// Checks that an interruption while reading committed data stops the child and the sweep.
#[test_case("ls-tree" ; "object names")]
#[test_case("cat-file" ; "object contents")]
fn an_interrupted_history_read_leaves_the_edit_untouched(operation: &str) -> TestResult {
    let mut wiki = Wiki::edited()?;
    wiki.intercept(operation, r#": > "$root/../ready"; exec sleep 60"#)?;
    let stop = AtomicBool::new(false);
    let start = Instant::now();
    let deadline = Duration::from_secs(10);
    let settings = wiki.settings();
    let ready = wiki.top.join("ready");
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            while !ready.exists() && start.elapsed() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            stop.store(true, Ordering::Release);
        });
        wiki.write_with("", &settings, Context::new(&stop)).result
    });
    assert!(ready.exists() && start.elapsed() < deadline);
    assert!(
        matches!(result, Err(UpdateError::Interrupted(_))),
        "{result:?}"
    );
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/p.md"))?,
        PAGE.replace("Draft.", "Edited.")
    );
    Ok(())
}

/// Checks that a refused walk stops waiting for an unnecessary Git status.
#[test]
fn a_nested_root_cancels_a_pending_status() -> TestResult {
    let mut wiki = Wiki::new()?;
    files(&wiki.root, &[("notes/inner/.wiki/settings.json", "{}")])?;
    wiki.commit()?;
    wiki.intercept("status", "exec sleep 60")?;
    let start = Instant::now();
    let result = wiki.check().result;
    assert!(matches!(result, Err(UpdateError::Nested(_))), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(10));
    Ok(())
}

/// Checks that nonregular Git inputs at any depth stop a scoped sweep before its first write.
#[test_case(".gitattributes", "../.gitattributes" ; "repository root")]
#[test_case("wiki/.gitattributes", ".gitattributes" ; "wiki root")]
#[test_case("wiki/notes/.gitattributes", "notes/.gitattributes" ; "scope")]
#[test_case("wiki/notes/deep/.gitattributes", "notes/deep/.gitattributes" ; "below scope")]
#[test_case("wiki/notes/.hidden/.gitattributes", "notes/.hidden/.gitattributes" ; "hidden directory")]
#[test_case("wiki/notes/.cache/kept/.gitattributes", "notes/.cache/kept/.gitattributes" ; "tracked grandchild")]
#[test_case(".git/info/attributes", "../.git/info/attributes" ; "private attributes")]
#[test_case("home/git/attributes", "{top}/home/git/attributes" ; "personal attributes")]
#[test_case("wiki/notes/.gitignore", "notes/.gitignore" ; "scope ignores")]
#[test_case(".git/info/exclude", "../.git/info/exclude" ; "private ignores")]
#[test_case("home/git/ignore", "{top}/home/git/ignore" ; "personal ignores")]
fn a_fifo_in_git_rules_protects_pending_files(name: &str, shown: &str) -> TestResult {
    let wiki = Wiki::new()?;
    files(
        &wiki.root,
        &[
            ("notes/deep/q.md", "Deep.\n"),
            ("notes/.hidden/h.md", "Hidden.\n"),
            ("notes/.cache/kept/z/f.md", "Cached.\n"),
        ],
    )?;
    wiki.commit()?;
    let fifo = wiki.top.join(name);
    if fifo.is_file() {
        fs::remove_file(&fifo)?;
    }
    support::fifo(&fifo)?;
    let error = wiki
        .write("notes")
        .result
        .expect_err("a Git read could block");
    let shown = shown.replace("{top}", &wiki.top.display().to_string());
    assert_eq!(
        error.to_string(),
        format!("Cannot read {shown} (not a regular file).")
    );
    assert_eq!(fs::read(wiki.root.join("notes/deep/q.md"))?, b"Deep.\n");
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/_index.md"))?,
        NOTES
    );
    assert!(!wiki.root.join(support::CACHE).exists());
    Ok(())
}

/// Checks that a question mark in the scope never matches the slash in another page's path.
#[test]
fn a_scope_with_a_question_mark_ignores_unrelated_git_rules() -> TestResult {
    let wiki = Wiki::edited()?;
    let scope = RelativePath::new("notes?p.md")?;
    fs::create_dir(wiki.root.join(scope.as_str()))?;
    let status = edited::status(&wiki.git, &wiki.root, &scope, support::running())?;
    assert!(!status.listed().holds(&RelativePath::new("notes/p.md")?));

    support::fifo(&wiki.root.join("notes/.gitattributes"))?;
    assert_eq!(
        wiki.write(scope.as_str()).result?,
        [RelativePath::new("notes?p.md/_index.md")?]
    );
    Ok(())
}

/// Checks that the walk's warnings and refusals precede the Git status input error.
#[test_case(false ; "personal ignore")]
#[test_case(true ; "nested root")]
fn walk_diagnostics_precede_an_unreadable_attributes_file(nested: bool) -> TestResult {
    let wiki = Wiki::new()?;
    wiki.commit()?;
    fs::write(wiki.root.join("notes/secret.md"), "Hidden.\n")?;
    fs::write(wiki.top.join("home/git/ignore"), "secret.md\n")?;
    if nested {
        files(&wiki.root, &[("notes/inner/.wiki/settings.json", "{}")])?;
    }
    support::fifo(&wiki.root.join(".gitattributes"))?;
    let Run { result, notices } = wiki.check();
    if nested {
        assert!(matches!(result, Err(UpdateError::Nested(_))), "{result:?}");
    } else {
        assert_eq!(
            result.expect_err("fifo").to_string(),
            "Cannot read .gitattributes (not a regular file)."
        );
    }
    assert!(
        matches!(&notices[..], [Notice::PathUntrackable { .. }]),
        "{notices:?}"
    );
    Ok(())
}

/// Checks that Git can protect exclusions even before the first commit or after a staged deletion.
#[test_case(false ; "only in the index")]
#[test_case(true ; "only in HEAD")]
fn lost_settings_stop_default_adoption(committed: bool) -> TestResult {
    let wiki = Wiki::new()?;
    let marker = wiki.root.join(SETTINGS);
    fs::write(&marker, r#"{"exclude":{"patterns":["private"]}}"#)?;
    if committed {
        wiki.commit()?;
        wiki.git(&["rm", "-q", "--cached", "wiki/.wiki/settings.json"])?;
    } else {
        wiki.git(&["init", "-q"])?;
        wiki.git(&["add", "wiki/.wiki/settings.json"])?;
    }
    fs::remove_file(&marker)?;
    files(&wiki.root, &[("private/p.md", "Personal.\n")])?;
    for run in [wiki.check(), wiki.write("")] {
        assert!(matches!(
            run.result,
            Err(UpdateError::Sweep(SweepError::LostSettings))
        ));
        assert!(run.notices.is_empty());
    }
    assert!(!marker.try_exists()?);
    assert_eq!(fs::read(wiki.root.join("private/p.md"))?, b"Personal.\n");
    assert!(!wiki.root.join("private/_index.md").try_exists()?);
    assert!(!wiki.root.join(support::CACHE).exists());

    // Even a missing root must not hide the copy above it in the repository.
    fs::remove_dir_all(&wiki.root)?;
    assert!(matches!(
        wiki.write("").result,
        Err(UpdateError::Sweep(SweepError::LostSettings))
    ));
    assert!(!wiki.root.try_exists()?);
    Ok(())
}

/// Checks that only the writer that creates the missing settings reports the restore.
#[test]
fn simultaneous_restores_report_one_winner() -> TestResult {
    let wiki = Wiki::new()?;
    let marker = wiki.root.join(SETTINGS);
    fs::remove_file(&marker)?;
    let start = Barrier::new(2);
    let restore = || {
        start.wait();
        sweep::ensure_settings(&wiki.git, &wiki.root, Asked::NotHeld, support::running())
    };
    let (first, second) = thread::scope(|threads| {
        let other = threads.spawn(restore);
        (restore(), other.join().expect("restore thread"))
    });
    assert_ne!(first?.is_some(), second?.is_some());
    assert_eq!(fs::read(marker)?, b"{}\n");
    Ok(())
}

/// Checks that a competing save invalidates the loaded defaults only when it changes policy.
#[test_case(r#"{"exclude":{"patterns":["private"]}}"#, false ; "new exclusions")]
#[test_case("{ }\n", true ; "same defaults")]
#[test_case(r#"{"naming":{"reserved":[],"leading_digits":true,"max_length":null,"min_length":null,"pattern":null,"deny":"","allow":"","validate":[]}}"#, true ; "reordered seed")]
fn a_competing_save_controls_which_pages_can_be_adopted(
    saved: &str,
    compatible: bool,
) -> TestResult {
    let wiki = Wiki::new()?;
    let marker = wiki.root.join(SETTINGS);
    fs::remove_file(&marker)?;
    files(&wiki.root, &[("private/p.md", "Private.\n")])?;
    let settings = wiki.settings();
    settings.validate()?;
    fs::write(&marker, saved)?;
    let Run { result, notices } = wiki.write_with("", &settings, support::running());
    assert_eq!(fs::read_to_string(marker)?, saved);
    assert!(
        !notices
            .iter()
            .any(|notice| matches!(notice, Notice::SettingsRestore { .. }))
    );
    let page = fs::read_to_string(wiki.root.join("private/p.md"))?;
    if compatible {
        result?;
        assert!(page.starts_with("---\nname: private/p\n"), "{page}");
        assert!(
            fs::read_to_string(wiki.root.join("_index.md"))?
                .contains("[[private/_index|private/]]")
        );
    } else {
        assert_eq!(
            result.expect_err("stale policy").to_string(),
            SETTINGS_CHANGED
        );
        assert_eq!(page, "Private.\n");
        assert_eq!(fs::read_to_string(wiki.root.join("_index.md"))?, ROOT);
        assert!(!wiki.root.join("private/_index.md").exists());
        assert!(!wiki.root.join(support::CACHE).exists());
    }
    Ok(())
}

/// Checks that losing a file during the walk never authorizes a default restore.
#[test_case(false ; "the marker is removed")]
#[test_case(true ; "the marker loses its target")]
fn a_policy_removed_during_the_walk_is_not_replaced(link: bool) -> TestResult {
    let mut wiki = Wiki::new()?;
    let target = wiki.top.join("policy");
    let marker = wiki.root.join(SETTINGS);
    fs::write(&marker, r#"{"exclude":{"patterns":["private"]}}"#)?;
    fs::write(wiki.root.join("draft.md"), "Draft.\n")?;
    wiki.git(&["init", "-q"])?;
    if link {
        fs::rename(&marker, &target)?;
        symlink(&target, &marker)?;
        wiki.intercept("check-ignore", r#"rm -f "$root/../policy""#)?;
    } else {
        wiki.intercept("check-ignore", r#"rm -f "$root/.wiki/settings.json""#)?;
    }
    let result = wiki.write("").result;
    assert_eq!(
        result.expect_err("missing settings").to_string(),
        SETTINGS_CHANGED
    );
    if link {
        assert_eq!(fs::read_link(&marker)?, target);
        assert!(!target.try_exists()?);
    }
    assert!(!marker.try_exists()?);
    assert_eq!(fs::read(wiki.root.join("draft.md"))?, b"Draft.\n");
    Ok(())
}

/// Checks that an exclusion saved after planning still stops adoption and restamping.
#[test]
fn a_late_policy_change_stops_both_writes() -> TestResult {
    let mut wiki = Wiki::edited()?;
    fs::write(wiki.root.join("notes/bare.md"), "Draft.\n")?;
    let saved = r#"{"exclude":{"patterns":["notes"]}}"#;
    wiki.intercept(
        "cat-file",
        &format!(r#"printf '%s' '{saved}' > "$root/.wiki/settings.json""#),
    )?;
    let result = wiki.write("").result;
    assert_eq!(
        result.expect_err("new policy").to_string(),
        SETTINGS_CHANGED
    );
    assert_eq!(fs::read_to_string(wiki.root.join(SETTINGS))?, saved);
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/p.md"))?,
        PAGE.replace("Draft.", "Edited.")
    );
    assert_eq!(fs::read(wiki.root.join("notes/bare.md"))?, b"Draft.\n");
    assert_eq!(
        fs::read_to_string(wiki.root.join("notes/_index.md"))?,
        NOTES
    );
    assert!(!wiki.root.join(support::CACHE).exists());
    Ok(())
}

/// Checks that a second checkout with identical settings and pages cannot inherit a plan.
#[test]
fn a_replacement_wiki_receives_neither_writes_nor_counts() -> TestResult {
    let mut wiki = Wiki::edited()?;
    fs::write(wiki.root.join("draft.md"), "Draft.\n")?;
    fs::create_dir(wiki.root.join("fresh"))?;
    wiki.intercept(
        "cat-file",
        r#"mv "$root" "$root.moved" && cp -R "$root.moved" "$root""#,
    )?;

    let Run { result, notices } = wiki.write("");
    for root in [&wiki.root, &wiki.top.join("wiki.moved")] {
        assert_eq!(fs::read(root.join("draft.md"))?, b"Draft.\n");
        assert_eq!(fs::read_to_string(root.join("_index.md"))?, ROOT);
        assert!(!root.join("fresh/_index.md").try_exists()?);
        assert!(!root.join(support::CACHE).try_exists()?);
    }
    assert!(result.is_err(), "{result:?}");
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that only a successful plan authorizes restoration, including over a broken link.
#[test_case(false ; "missing settings folder")]
#[test_case(true ; "a link already broken at startup")]
fn a_conflict_defers_settings_restoration_until_retry(dangling: bool) -> TestResult {
    let wiki = Wiki::new()?;
    let marker = wiki.root.join(SETTINGS);
    fs::remove_file(&marker)?;
    if dangling {
        symlink("gone", &marker)?;
    } else {
        fs::remove_dir(wiki.root.join(".wiki"))?;
    }
    let bare = wiki.root.join("draft.md");
    fs::write(&bare, "Draft.\n")?;
    let preview = wiki.check().result?;
    assert_eq!(
        preview,
        [
            RelativePath::new("draft.md")?,
            RelativePath::new("_index.md")?
        ]
    );
    assert_eq!(marker.is_symlink(), dangling);
    assert!(!marker.exists() && !wiki.root.join(support::CACHE).exists());

    let conflict = wiki.root.join("notes/p.md");
    fs::write(&conflict, "<<<<<<< HEAD\n")?;
    let Run { result, notices } = wiki.write("");
    assert!(matches!(result, Err(UpdateError::Conflicted(_))));
    assert!(notices.is_empty());
    if dangling {
        assert_eq!(fs::read_link(&marker)?, Path::new("gone"));
    } else {
        assert!(!wiki.root.join(".wiki").try_exists()?);
    }
    assert_eq!(fs::read(&bare)?, b"Draft.\n");
    assert!(!wiki.root.join(support::CACHE).exists());

    fs::write(conflict, PAGE)?;
    let Run { result, notices } = wiki.write("");
    assert_eq!(result?, preview);
    assert!(matches!(notices.first(), Some(Notice::SettingsRestore { path }) if path == SETTINGS));
    assert_eq!(fs::read(&marker)?, b"{}\n");
    assert!(!marker.is_symlink() && !wiki.root.join(".wiki/gone").exists());
    assert!(wiki.cached()?.iter().any(|name| name == "draft.md"));
    let Run { result, notices } = wiki.write("");
    assert!(result?.is_empty());
    assert!(notices.is_empty());
    Ok(())
}

/// Checks that an unreadable or unwritable settings directory never yields partial defaults.
#[test_case(0o000 ; "cannot inspect the marker")]
#[test_case(0o500 ; "cannot create the marker")]
fn a_failed_restore_does_not_leave_a_file(mode: u32) -> TestResult {
    let wiki = Wiki::new()?;
    let folder = wiki.root.join(".wiki");
    fs::remove_file(wiki.root.join(SETTINGS))?;
    fs::set_permissions(&folder, fs::Permissions::from_mode(mode))?;
    let result = sweep::ensure_settings(&wiki.git, &wiki.root, Asked::NotYet, support::running());
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    match mode {
        0 => {
            let error = result.expect_err("unreadable marker");
            let reason = io::Error::from_raw_os_error(libc::EACCES);
            let expected = format!("Cannot read .wiki/settings.json: {reason}");
            assert!(error.to_string().starts_with(&expected), "{error}");
        }
        _ => assert!(
            matches!(result, Err(SweepError::SettingsWrite(_))),
            "{result:?}"
        ),
    }
    assert_eq!(fs::read_dir(folder)?.count(), 0);
    Ok(())
}

/// Checks that a broken link in place of the settings directory is not treated as missing.
#[test]
fn restoration_never_replaces_the_settings_directory_link() -> TestResult {
    let wiki = Wiki::new()?;
    let folder = wiki.root.join(".wiki");
    fs::remove_dir_all(&folder)?;
    let target = wiki.top.join("absent");
    symlink(&target, &folder)?;
    let result = wiki.write("").result;
    assert!(
        matches!(
            result,
            Err(UpdateError::Sweep(SweepError::SettingsFolder(_)))
        ),
        "{result:?}"
    );
    assert_eq!(fs::read_link(folder)?, target);
    assert!(!target.try_exists()?);
    Ok(())
}

/// Checks that a stopped sweep never repairs the tree, even when settings are absent.
#[test_case("notes", false ; "resolving a scope")]
#[test_case("", true ; "checking for lost settings")]
#[test_case("", false ; "walking the root")]
fn an_interrupted_sweep_leaves_the_tree_alone(scope: &str, missing: bool) -> TestResult {
    let wiki = Wiki::new()?;
    let marker = wiki.root.join(SETTINGS);
    if missing {
        wiki.commit()?;
        fs::remove_file(&marker)?;
    }
    fs::write(wiki.root.join("notes/q.md"), "Draft.\n")?;
    let stop = AtomicBool::new(true);
    let run = wiki.write_with(scope, &wiki.settings(), Context::new(&stop));
    assert!(
        matches!(run.result, Err(UpdateError::Interrupted(_))),
        "{:?}",
        run.result
    );
    assert_eq!(fs::read(wiki.root.join("notes/q.md"))?, b"Draft.\n");
    assert_eq!(marker.exists(), !missing);
    assert!(!wiki.root.join(support::CACHE).exists());
    Ok(())
}

/// Checks that a root already absent at startup is recreated and indexed.
#[test]
fn an_absent_root_is_walked_after_restoring_its_settings() -> TestResult {
    let wiki = Wiki::new()?;
    fs::remove_dir_all(&wiki.root)?;
    let Run { result, notices } = wiki.write("");
    assert_eq!(result?, [RelativePath::new("_index.md")?]);
    assert!(
        matches!(
            &notices[..],
            [
                Notice::SettingsRestore { .. },
                Notice::IndexCreate { .. },
                Notice::CacheRestore { .. }
            ]
        ),
        "{notices:?}"
    );
    assert_eq!(fs::read(wiki.root.join(SETTINGS))?, b"{}\n");
    assert!(fs::read_to_string(wiki.root.join("_index.md"))?.starts_with("---\nname: wiki\n"));
    assert_eq!(wiki.cached()?, ["_index.md"]);
    Ok(())
}

/// Checks that a root sweep counts the new section even with a walk from before publication.
#[test]
fn a_root_sweep_counts_the_section_missing_from_an_earlier_walk() -> TestResult {
    let wiki = Wiki::new()?;
    let settings = wiki.settings();
    let before = wiki.walk()?;
    let draft = new::prepare(
        &mut wiki.listing(&settings),
        &settings,
        "fresh",
        "Fresh.",
        "Overview.",
        Some(support::JAN_1_2026),
        support::running(),
    )
    .result?;
    new::write_index(&draft, support::running())?;
    update::write_warned(
        &mut wiki.listing(&settings),
        &settings,
        &draft,
        Some(before),
        Some(support::JAN_2_2026),
        support::running(),
    )
    .result?;
    assert_eq!(
        wiki.cached()?,
        [
            "_index.md",
            "fresh/_index.md",
            "notes/_index.md",
            "notes/p.md"
        ]
    );
    Ok(())
}

/// Checks that neither the plan nor the counts refresh follows a root replaced after the walk.
#[test_case("file" ; "a regular file")]
#[test_case("link" ; "another wiki")]
#[test_case("cached" ; "another wiki with counts")]
fn a_replaced_root_is_never_written_through(replacement: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let tree = wiki.walk()?;
    let other = wiki.top.join("other");
    fs::rename(&wiki.root, &other)?;
    fs::write(other.join("notes/p.md"), "Private.\n")?;
    let cache = other.join(support::COUNTS);
    if replacement == "cached" {
        fs::create_dir(other.join(support::CACHE))?;
        fs::write(&cache, "Private cache.\n")?;
    }
    if replacement == "file" {
        fs::write(&wiki.root, "Replacement.\n")?;
    } else {
        symlink(&other, &wiki.root)?;
    }

    let settings = wiki.settings();
    let pending = plan::plan(
        &mut wiki.listing(&settings),
        &settings,
        tree.clone(),
        "2026-01-02T00:00:00Z".to_owned(),
        false,
        &Listed::default(),
        support::running(),
    )
    .result?;
    assert!(pending.changes().next().is_none());
    assert!(pending.notices().is_empty());
    let Run { result, notices } = wiki.refresh(&tree);
    assert!(result?.is_empty() && notices.is_empty());

    if replacement == "file" {
        assert_eq!(fs::read(&wiki.root)?, b"Replacement.\n");
    } else {
        assert!(wiki.write("").result?.is_empty());
        assert_eq!(fs::read_link(&wiki.root)?, other);
    }
    assert_eq!(fs::read(other.join("notes/p.md"))?, b"Private.\n");
    assert_eq!(fs::read_to_string(other.join("_index.md"))?, ROOT);
    assert_eq!(fs::read_to_string(other.join("notes/_index.md"))?, NOTES);
    if replacement == "cached" {
        assert_eq!(fs::read(cache)?, b"Private cache.\n");
    } else {
        assert!(!other.join(support::CACHE).exists());
    }
    Ok(())
}

/// Checks that the refresh never counts a new index claimed by a link during publication.
#[test_case(false ; "dangling")]
#[test_case(true ; "unreadable target")]
fn a_link_claiming_a_new_index_stays_out_of_the_cache(live: bool) -> TestResult {
    let wiki = Wiki::new()?;
    fs::create_dir(wiki.root.join("fresh"))?;
    let tree = wiki.walk()?;
    let index = wiki.root.join("fresh/_index.md");
    let target = wiki.top.join("private");
    if live {
        fs::write(&target, [0xff])?;
    }
    symlink(&target, &index)?;
    let counts = wiki.refresh(&tree).result?;
    assert_eq!(counts.get("notes/p.md"), Some(&3));
    assert!(!counts.contains_key("fresh/_index.md"));
    assert_eq!(
        wiki.cached()?,
        ["_index.md", "notes/_index.md", "notes/p.md"]
    );
    assert_eq!(fs::read_link(index)?, target);
    assert_eq!(target.exists(), live);
    Ok(())
}

/// Checks that a directory that becomes unreadable after the walk loses all cached descendants.
#[test]
fn a_lost_subtree_drops_out_of_counts_until_the_next_update() -> TestResult {
    let wiki = Wiki::new()?;
    files(
        &wiki.root,
        &[("notes/sub/q.md", "Child.\n"), ("other/p.md", "Other.\n")],
    )?;
    wiki.write("").result?;
    let published = wiki.cached()?;
    assert!(published.iter().any(|path| path == "notes/sub/q.md"));
    let tree = wiki.walk()?;
    let notes = wiki.root.join("notes");
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o000))?;
    let run = wiki.refresh(&tree);
    fs::set_permissions(notes, fs::Permissions::from_mode(0o700))?;
    let counts = run.result?;
    assert_eq!(counts.get("other/p.md"), Some(&3));
    assert!(run.notices.is_empty());
    assert_eq!(
        wiki.cached()?,
        ["_index.md", "other/_index.md", "other/p.md"]
    );
    assert!(wiki.write("").result?.is_empty());
    assert_eq!(wiki.cached()?, published);
    Ok(())
}

/// Checks that the counts cover the original walk but use the newly written page text.
#[test_case("" ; "whole wiki")]
#[test_case("notes" ; "scoped")]
fn a_page_created_after_the_walk_joins_counts_on_retry(scope: &str) -> TestResult {
    let mut wiki = Wiki::edited()?;
    fs::write(wiki.root.join("notes/new.md"), "one two three\n")?;
    fs::write(wiki.root.join("other.md"), PAGE.replace("notes/p", "other"))?;
    wiki.intercept("cat-file", r#"printf 'late\n' > "$root/late.md""#)?;
    let Run { result, notices } = wiki.write(scope);
    let written = result?;
    assert!(written.contains(&RelativePath::new("notes/new.md")?));
    assert_eq!(restamped(&notices), ["notes/p.md"]);
    assert_eq!(fs::read(wiki.root.join("late.md"))?, b"late\n");
    assert_eq!(
        wiki.cached()?,
        [
            "_index.md",
            "notes/_index.md",
            "notes/new.md",
            "notes/p.md",
            "other.md"
        ]
    );
    let counted = counts::load_counts(
        &mut wiki.listing(&wiki.settings()),
        None,
        support::running(),
    )
    .result?;
    assert_eq!(counted.get("notes/new.md"), Some(&5));
    assert_eq!(counted.get("other.md"), Some(&3));
    assert_eq!(counted.get("late.md"), Some(&1));
    Ok(())
}

/// Checks that an inaccessible sibling can fail counts after scoped content is written.
#[test]
fn a_failed_refresh_keeps_the_published_subtree() -> TestResult {
    let wiki = Wiki::new()?;
    files(
        &wiki.root,
        &[("notes/new.md", "Draft.\n"), ("other/p.md", "Sibling.\n")],
    )?;
    let other = wiki.root.join("other");
    fs::set_permissions(&other, fs::Permissions::from_mode(0o000))?;
    let run = wiki.write("notes");
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700))?;
    assert_eq!(
        run.result.expect_err("unreadable sibling").to_string(),
        format!(
            "'{}': {}",
            other.display(),
            io::Error::from_raw_os_error(libc::EACCES)
        )
    );
    assert!(
        fs::read_to_string(wiki.root.join("notes/new.md"))?.starts_with("---\nname: notes/new\n")
    );
    assert_eq!(fs::read(other.join("p.md"))?, b"Sibling.\n");
    assert!(wiki.write("notes").result?.is_empty());
    assert!(wiki.cached()?.iter().any(|name| name == "other/p.md"));
    Ok(())
}

/// A cache write is optional, so its failure must not announce a repair.
#[test]
fn a_read_only_cache_parent_is_not_reported_as_restored() -> TestResult {
    let wiki = Wiki::new()?;
    let parent = wiki.root.join(".wiki");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o555))?;
    let run = wiki.write("");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755))?;
    assert!(run.result?.is_empty());
    assert!(!wiki.root.join(support::CACHE).exists());
    assert!(
        !run.notices
            .iter()
            .any(|notice| matches!(notice, Notice::CacheRestore { .. }))
    );
    Ok(())
}

/// Checks that an unreadable counts pipe is replaced by a usable cache without a writer.
#[test]
fn a_fifo_in_place_of_the_cache_is_replaced() -> TestResult {
    let wiki = Wiki::new()?;
    let counts = wiki.root.join(support::COUNTS);
    fs::create_dir(wiki.root.join(support::CACHE))?;
    support::fifo(&counts)?;
    assert!(wiki.write("").result?.is_empty());
    assert!(counts.is_file());
    assert_eq!(
        wiki.cached()?,
        ["_index.md", "notes/_index.md", "notes/p.md"]
    );
    Ok(())
}

/// Checks that the directory's default ACL sets the permissions on a new index.
#[cfg(target_os = "linux")]
#[test]
fn a_new_index_inherits_the_directory_acl() -> TestResult {
    let wiki = Wiki::new()?;
    let fresh = wiki.root.join("fresh");
    fs::create_dir(&fresh)?;
    support::default_acl(&fresh, "u::rwx,g::rwx,o::---")?;
    fs::write(fresh.join("bare.md"), "Draft.\n")?;
    wiki.write("").result?;
    let mode = fs::metadata(fresh.join("_index.md"))?.permissions().mode() & 0o777;
    assert_eq!(mode, 0o660, "{mode:o}");
    Ok(())
}
