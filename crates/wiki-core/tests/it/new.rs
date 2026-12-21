//! Tests for `new`: the order of its refusals, the clock's two reads, the
//! notices it says once, and a cause or an interrupt that lands between its
//! steps.
//!
//! What a run does to a tree is held to v1's by the CLI suite, the replay
//! and the matrix. These tests pin what those cannot show: a tree that
//! trips two refusals, a clock that moves during a run, and a tree changed
//! at the seam between two steps of a run.

use std::env;
use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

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
use wiki_core::settings::Settings;
use wiki_core::update;
use wiki_core::update::UpdateError;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;

/// The flag of a run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The instant a pinned run stamps its files with.
const PINNED: i64 = 1_767_323_045;

/// The stamp of [`PINNED`].
const PINNED_STAMP: &str = "2026-01-02T03:04:05Z";

/// The authored input that holds a merge conflict marker.
const MARKED: &str = "Ours.\n<<<<<<< HEAD\nTheirs.";

/// The text of a page whose content holds a merge conflict.
const CONFLICTED: &str = "---\nname: notes/alpha\ndesc: The alpha page.\n---\n\n# alpha\n\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> branch\n";

/// A temporary folder that holds a test's wiki, below the top of the
/// repository a test may make there, and the home directory its git reads.
///
/// The wiki holds the folder `notes`, indexed, with the page `alpha`, and
/// the folder `notes/raw`, which holds a file and no index.
struct Sandbox {
    _guard: TempDir,
    /// The folder, resolved.
    top: PathBuf,
    /// The wiki's root, `wiki` below the folder.
    root: PathBuf,
    /// How a run runs git.
    git: Git,
}

impl Sandbox {
    /// Makes the sandbox and its wiki.
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let top = guard.path().canonicalize()?;
        let root = top.join("wiki");
        fs::create_dir_all(top.join("home"))?;
        fs::create_dir_all(root.join(".wiki"))?;
        fs::create_dir_all(root.join("notes/raw"))?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        fs::write(
            root.join("_index.md"),
            "---\nname: wiki\ndesc: The wiki.\n---\n\n# wiki\n\n[[notes/_index|notes/]]: The notes.\n\n***\n",
        )?;
        fs::write(
            root.join("notes/_index.md"),
            "---\nname: notes\ndesc: The notes.\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/alpha|alpha]]: The alpha page.\n\n***\n",
        )?;
        fs::write(
            root.join("notes/alpha.md"),
            "---\nname: notes/alpha\ndesc: The alpha page.\n---\n\n# alpha\n\nText.\n",
        )?;
        fs::write(root.join("notes/raw/main.py"), "print(0)\n")?;
        let git = Git::new(support::vars(&top.join("home"), support::path()));
        Ok(Self {
            _guard: guard,
            top,
            root,
            git,
        })
    }

    /// Returns the path of `relative` below the root.
    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Returns the settings of the wiki.
    fn settings(&self) -> Settings {
        Settings::new(self.root.clone(), Vec::new())
    }

    /// Runs `new` on the folder `name` with the inputs `desc` and `content`,
    /// running git as `git` does, at the instant `pinned` names, where it
    /// names one.
    fn create_with(
        &self,
        name: &str,
        desc: &str,
        content: &str,
        git: &Git,
        pinned: Option<i64>,
    ) -> Run<RelativePath, NewError> {
        let settings = self.settings();
        let mut listing = Listing::new(self.root.clone(), PatternSource::Settings(&settings), git);
        new::new(
            &mut listing,
            &settings,
            name,
            desc,
            content,
            pinned,
            support::running(),
        )
    }

    /// Runs `new` on the folder `name` with the inputs `desc` and `content`,
    /// at [`PINNED`].
    fn create(&self, name: &str, desc: &str, content: &str) -> Run<RelativePath, NewError> {
        self.create_with(name, desc, content, &self.git, Some(PINNED))
    }

    /// Prepares the index of the folder `name`, at [`PINNED`], as `new` does
    /// before it writes.
    fn prepare(&self, name: &str) -> Run<Draft, NewError> {
        let settings = self.settings();
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        new::prepare(
            &mut listing,
            &settings,
            name,
            "The new folder.",
            "Its content.",
            Some(PINNED),
            support::running(),
        )
    }

    /// Sweeps the scope of `draft`, at [`PINNED`] and under `context`, as
    /// `new` does once it has written the index, with no walk handed to the
    /// refresh of the counts.
    fn sweep(&self, draft: &Draft, context: Context<'_>) -> Run<Vec<RelativePath>, UpdateError> {
        let settings = self.settings();
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        update::write_warned(
            &mut listing,
            &settings,
            draft.scope().as_str(),
            draft.asked(),
            None,
            Some(PINNED),
            context,
        )
    }

    /// Runs git with `args` at the top of the sandbox, and fails unless it
    /// ends with status 0.
    fn git(&self, args: &[&str]) -> TestResult {
        let mut all = vec!["-c", "user.name=Test", "-c", "user.email=test@example.com"];
        all.extend(args);
        let finished = self
            .git
            .run(&self.top, &all, None, support::running())?
            .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
        anyhow::ensure!(
            finished.status.success(),
            "git {args:?} should succeed: {}",
            String::from_utf8_lossy(&finished.stderr)
        );
        Ok(())
    }

    /// Writes a stand-in `git` that runs the shell `script` for a call of
    /// its `command`, such as `status`, and hands every call to the real git
    /// after it, and returns the helper of a run that finds it first on its
    /// `PATH`.
    fn stand_in(&self, command: &str, script: &str) -> TestResult<Git> {
        let real = env::split_paths(&support::path())
            .map(|folder| folder.join("git"))
            .find(|program| program.is_file())
            .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
        let bin = self.top.join("bin");
        fs::create_dir_all(&bin)?;
        let program = bin.join("git");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nfor arg; do if [ \"$arg\" = {command} ]; then {script}; fi; done\nexec '{}' \"$@\"\n",
                real.display()
            ),
        )?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let mut path = bin.into_os_string();
        path.push(":/usr/bin:/bin");
        Ok(Git::new(support::vars(&self.top.join("home"), path)))
    }

    /// Returns the text of the file `relative` below the root.
    fn read(&self, relative: &str) -> TestResult<String> {
        Ok(fs::read_to_string(self.path(relative))?)
    }
}

/// Returns the value of the field `key` of the block of `text`, as written.
fn field<'t>(text: &'t str, key: &str) -> Option<&'t str> {
    text.split('\n')
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(": "))
}

/// Returns the kinds of `notices`, in order.
fn kinds(notices: &[Notice]) -> Vec<&'static str> {
    notices.iter().map(Notice::kind).collect()
}

/// Lays out the tree a refusal case needs, beside the sandbox's wiki.
fn lay_out(sandbox: &Sandbox, setup: &str) -> TestResult {
    match setup {
        "plain" => {}
        "link" => {
            fs::create_dir(sandbox.top.join("outside"))?;
            unix::fs::symlink(sandbox.top.join("outside"), sandbox.path("notes/evil"))?;
            fs::write(
                sandbox.path(".wiki/settings.json"),
                r#"{"exclude": {"patterns": ["notes/evil"]}}"#,
            )?;
        }
        "excluded page" => fs::write(
            sandbox.path(".wiki/settings.json"),
            r#"{"exclude": {"patterns": ["notes/alpha.md"]}}"#,
        )?,
        "ignored file" => {
            fs::write(sandbox.path("ignored"), "x\n")?;
            fs::write(sandbox.path(".gitignore"), "ignored\n")?;
            sandbox.git(&["init", "-q"])?;
        }
        "inner wiki" => {
            fs::create_dir_all(sandbox.path("notes/inner/.wiki"))?;
            fs::write(sandbox.path("notes/inner/.wiki/settings.json"), "{}\n")?;
        }
        "inner wiki and conflict" => {
            lay_out(sandbox, "inner wiki")?;
            fs::write(sandbox.path("notes/alpha.md"), CONFLICTED)?;
        }
        "legacy, inner wiki and conflict" => {
            lay_out(sandbox, "inner wiki and conflict")?;
            fs::create_dir(sandbox.path("_config"))?;
            fs::write(sandbox.path("_config/settings.json"), "{}\n")?;
        }
        "conflict" => fs::write(sandbox.path("notes/alpha.md"), CONFLICTED)?,
        "deep index" => {
            fs::create_dir(sandbox.path("notes/deep"))?;
            fs::write(
                sandbox.path("notes/deep/_index.md"),
                "---\nname: notes/deep\ndesc: Deep.\n---\n\n# deep\n\n[[notes/_index|..]]\n\n***\n",
            )?;
        }
        "another writer" => fs::write(sandbox.path("notes/raw/_index.md"), "another writer\n")?,
        "dangling index" => {
            unix::fs::symlink(
                sandbox.top.join("missing"),
                sandbox.path("notes/raw/_index.md"),
            )?;
        }
        "excluded conflict" => {
            lay_out(sandbox, "conflict")?;
            fs::write(
                sandbox.path(".wiki/settings.json"),
                r#"{"exclude": {"patterns": ["notes"]}}"#,
            )?;
        }
        _ => anyhow::bail!("no tree {setup:?}"),
    }
    Ok(())
}

/// Checks that each refusal of the target names its cause in v1's words,
/// that a tree that trips two of `new`'s refusals is refused for the one v1
/// checks first, and that nothing is written.
#[test_case("plain", ".", "D.", "C.", "The root index belongs to `wiki init`." ; "the root")]
#[test_case("plain", "../x", "D.", "C.", "Path is outside wiki root: '../x'" ; "outside the root")]
#[test_case("plain", "notes/alpha.md", "D.", "C.", "A file already stands at: 'notes/alpha.md'" ; "a file")]
#[test_case("plain", "missing/x", "D.", "C.", "Parent folder does not exist: 'missing'; create it first (each level carries its own index)." ; "a missing parent")]
#[test_case("plain", "../x", "", "C.", "A desc is required (descriptions are authored, never stubbed)." ; "a blank desc before the target")]
#[test_case("plain", ".", "D.", "...", "Content is required (the section below *** is authored, never stubbed)." ; "the placeholder before the root")]
#[test_case("inner wiki", "notes/inner/bad#", "D.", "C.", "Path is inside the wiki at: [ROOT]/notes/inner; nested wikis are not supported." ; "a wiki above before a name")]
#[test_case("plain", "missing/bad#", "D.", "C.", "Invalid folder name 'bad#': contains a denied character" ; "a name before a missing parent")]
#[test_case("plain", "a\0b/c", "D.", "C.", "Invalid folder name 'a\\x00b': non-printable or a leading-dot name" ; "a NUL in a folder above")]
#[test_case("plain", "notes/a\0b", "D.", "C.", "Invalid folder name 'a\\x00b': non-printable or a leading-dot name" ; "a NUL in the folder")]
#[test_case("link", "notes/evil", "D.", "C.", "Path crosses a symlink at: 'notes/evil'; symlinked directories are not indexed." ; "a link before a pattern")]
#[test_case("excluded page", "notes/alpha.md", "D.", "C.", "Folder is excluded from indexing (exclude.patterns 'notes/alpha.md')." ; "a pattern before a file")]
#[test_case("ignored file", "ignored", "D.", "C.", "Folder is gitignored, or its _index.md is; gitignored paths are not indexed." ; "the fence before a file")]
#[test_case("plain", "notes/raw/sub", "D.", MARKED, "Parent folder is not indexed: 'notes/raw'; run `wiki new` on it first (each level carries its own authored index)." ; "an unindexed parent before the input's marker")]
#[test_case("plain", "notes", "D.", MARKED, "Index already exists: notes/_index.md (edit it; the generator never overwrites)." ; "an index before the input's marker")]
#[test_case("dangling index", "notes/raw", "D.", MARKED, "Cannot read notes/raw/_index.md (a broken link)." ; "a link that leads nowhere as an index before the input's marker")]
#[test_case("conflict", "notes/new", "D.", MARKED, "Merge conflict markers in the authored input; resolve them and rerun." ; "the input's marker before a file's")]
#[test_case("legacy, inner wiki and conflict", "notes/new", "D.", "C.", "Legacy wiki layout. Please perform the following migration:\n  (1) move `_config/` -> `.wiki/` (delete `.wiki/` first if present)\n  (2) run `wiki config`\n  (3) run `wiki update`" ; "the legacy layout before a wiki below")]
#[test_case("inner wiki and conflict", "notes/new", "D.", "C.", "Path encloses the wiki at: [ROOT]/notes/inner; run the command from that declared root." ; "a wiki below before a file's marker")]
fn the_first_refusal_in_v1s_order_is_named(
    setup: &str,
    name: &str,
    desc: &str,
    content: &str,
    refusal: &str,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, setup)?;
    let Run { result, .. } = sandbox.create(name, desc, content);
    let refused = result
        .err()
        .ok_or_else(|| anyhow::anyhow!("{name:?} should be refused"))?;
    assert_eq!(
        refused
            .to_string()
            .replace(&sandbox.root.display().to_string(), "[ROOT]"),
        refusal
    );
    assert!(!sandbox.path("notes/new").exists());
    assert!(!sandbox.path("notes/raw/_index.md").exists());
    Ok(())
}

/// Checks that a missing folder before `..` stops both creation and the
/// parent sweep, and the same name works once the folder exists.
#[test]
fn new_requires_a_folder_before_dot_dot() -> TestResult {
    let sandbox = Sandbox::new()?;
    let name = "notes/missing/../new";
    let Run { result, .. } = sandbox.create(name, "D.", "C.");
    assert!(
        matches!(result, Err(NewError::NoParent { .. })),
        "{result:?}"
    );
    assert!(!sandbox.path("notes/new").exists());
    assert!(!sandbox.path("notes/raw/_index.md").exists());

    fs::create_dir(sandbox.path("notes/missing"))?;
    let Run { result, .. } = sandbox.create(name, "D.", "C.");
    assert_eq!(result?.as_str(), "notes/new/_index.md");
    assert!(sandbox.path("notes/raw/_index.md").is_file());
    Ok(())
}

/// Checks that an index from the root down to the target that is no file
/// of its own is refused before anything is written, naming it, as v1
/// refuses it: the sweep would read it once the index is written. A FIFO
/// above the target would hold the read until a writer came, and a link
/// that reaches no file, there or at the target, would be swept into a
/// placeholder index.
#[test_case("_index.md", None, "notes/new", "not a regular file" ; "a fifo at the root")]
#[test_case("notes/_index.md", None, "notes/deep/new", "not a regular file" ; "a fifo above the parent")]
#[test_case("_index.md", Some("gone.md"), "notes/new", "a broken link" ; "a broken link at the root")]
#[test_case("notes/_index.md", Some("gone.md"), "notes/deep/new", "a broken link" ; "a broken link above the parent")]
#[test_case("notes/deep/_index.md", Some("gone.md"), "notes/deep", "a broken link" ; "a broken link at the target")]
#[test_case("notes/deep/_index.md", Some("_index.md"), "notes/deep", "a broken link" ; "a link to itself at the target")]
fn an_index_down_to_the_target_that_is_no_file_is_refused_first(
    index: &str,
    link: Option<&str>,
    name: &str,
    reason: &str,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, "deep index")?;
    fs::remove_file(sandbox.path(index))?;
    match link {
        Some(target) => unix::fs::symlink(target, sandbox.path(index))?,
        None => support::fifo(&sandbox.path(index))?,
    }
    let files = || -> TestResult<Vec<(PathBuf, Vec<u8>)>> {
        let mut files = Vec::new();
        for path in ["notes/_index.md", "notes/deep/_index.md", "notes/alpha.md"] {
            if path != index {
                files.push((sandbox.path(path), fs::read(sandbox.path(path))?));
            }
        }
        Ok(files)
    };
    let before = files()?;
    let Run { result, .. } = sandbox.create(name, "D.", "C.");
    assert_eq!(
        result.err().map(|error| error.to_string()),
        Some(format!("Cannot read {index} ({reason})."))
    );
    assert!(!sandbox.path("notes/new").exists());
    assert!(!sandbox.path("notes/deep/new").exists());
    assert_eq!(files()?, before);
    Ok(())
}

/// Checks that an index above the parent that is a folder is taken as the
/// walk takes it: only one that is neither a file nor a folder stops the
/// run.
#[test]
fn an_index_above_the_parent_that_is_a_folder_is_taken_as_the_walk_takes_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    lay_out(&sandbox, "deep index")?;
    fs::remove_file(sandbox.path("notes/_index.md"))?;
    fs::create_dir(sandbox.path("notes/_index.md"))?;
    let Run { result, .. } = sandbox.create("notes/deep/new", "D.", "C.");
    result?;
    assert!(sandbox.path("notes/deep/new/_index.md").is_file());
    Ok(())
}

/// Checks that `new` refuses, before it writes, a FIFO its sweep would read
/// and wait on: an index beside the parent's scope, which the refresh of
/// the counts would meet after the write, an attributes file `git status`
/// reads for the parent's scope, from the repository's top folder down to
/// the folder of each tracked file below the scope, one the walk takes out
/// among them, and an ignore file the probes read, each besides the
/// repository's own and the global one.
#[test_case("wiki/other/_index.md", "other/_index.md" ; "an index beside the scope")]
#[test_case("wiki/other/deep/_index.md", "other/deep/_index.md" ; "an index below one beside the scope")]
#[test_case(".gitattributes", "../.gitattributes" ; "the top's attributes")]
#[test_case("wiki/.gitattributes", ".gitattributes" ; "the root's attributes")]
#[test_case("wiki/notes/raw/.gitattributes", "notes/raw/.gitattributes" ; "attributes below the scope")]
#[test_case("wiki/notes/.hidden/.gitattributes", "notes/.hidden/.gitattributes" ; "a dot folder's attributes")]
#[test_case("wiki/notes/.cache/kept/.gitattributes", "notes/.cache/kept/.gitattributes" ; "attributes above a tracked file")]
#[test_case(".git/info/attributes", "../.git/info/attributes" ; "the repository's attributes")]
#[test_case("home/git/attributes", "{top}/home/git/attributes" ; "the global attributes")]
#[test_case("wiki/notes/.gitignore", "notes/.gitignore" ; "the scope's ignore file")]
#[test_case(".git/info/exclude", "../.git/info/exclude" ; "the repository's ignore file")]
#[test_case("home/git/ignore", "{top}/home/git/ignore" ; "the global ignore file")]
fn a_fifo_the_sweep_reads_is_refused_first(fifo: &str, shown: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::create_dir_all(sandbox.path("other/deep"))?;
    // Tracked files the walk takes out: in a dot folder, and two levels
    // below a folder that holds no file.
    for name in ["notes/.hidden/h.md", "notes/.cache/kept/z/f.md"] {
        fs::create_dir_all(sandbox.path(name).parent().unwrap_or(&sandbox.root))?;
        fs::write(sandbox.path(name), "Text.\n")?;
    }
    fs::create_dir_all(sandbox.top.join("home/git"))?;
    sandbox.git(&["init", "-q"])?;
    sandbox.git(&["add", "-A"])?;
    sandbox.git(&["commit", "-q", "-m", "wiki"])?;
    let index = fs::read(sandbox.path("notes/_index.md"))?;
    if fifo.ends_with("exclude") {
        fs::remove_file(sandbox.top.join(fifo))?;
    }
    support::fifo(&sandbox.top.join(fifo))?;
    let Run { result, .. } = sandbox.create("notes/new", "D.", "C.");
    let shown = shown.replace("{top}", &sandbox.top.display().to_string());
    assert_eq!(
        result.err().map(|error| error.to_string()),
        Some(format!("Cannot read {shown} (not a regular file)."))
    );
    assert!(!sandbox.path("notes/new").exists());
    assert_eq!(fs::read(sandbox.path("notes/_index.md"))?, index);
    Ok(())
}

/// Checks that a `new` whose git cannot be started fails at the fence's
/// probe of the target, its first call of git, before it writes.
#[test]
fn a_git_that_cannot_be_started_fails_new_at_the_fence() -> TestResult {
    let sandbox = Sandbox::new()?;
    let bin = sandbox.top.join("bin");
    fs::create_dir_all(&bin)?;
    fs::write(bin.join("git"), "#!/bin/sh\n")?;
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o644))?;
    let unstartable = Git::new(support::vars(
        &sandbox.top.join("home"),
        bin.into_os_string(),
    ));
    let Run { result, .. } =
        sandbox.create_with("notes/new", "D.", "C.", &unstartable, Some(PINNED));
    assert!(matches!(result, Err(NewError::Fence(_))), "{result:?}");
    assert!(!sandbox.path("notes/new").exists());
    Ok(())
}

/// Checks that `new` of a folder below another counts the words from its
/// pre-flight's walk of the whole wiki, with the folder it makes, as v1
/// counts them: the new index is counted, and a page made while the sweep
/// reads git's status is not.
#[test]
fn new_counts_the_wiki_its_pre_flight_walked() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&["init", "-q"])?;
    let late = sandbox.path("late.md");
    let git = sandbox.stand_in(
        "status",
        &format!("printf 'one two\\n' > '{}'", late.display()),
    )?;
    let Run { result, .. } = sandbox.create_with("notes/x", "D.", "C.", &git, Some(PINNED));
    assert_eq!(result?.as_str(), "notes/x/_index.md");
    assert!(late.exists());
    let cache = fs::read_to_string(sandbox.path(".wiki/cache/word_counts.v2.json"))?;
    assert!(cache.contains("\"notes/x/_index.md\""), "{cache}");
    assert!(cache.contains("\"notes/alpha.md\""), "{cache}");
    assert!(!cache.contains("\"late.md\""), "{cache}");
    Ok(())
}

/// Checks that a failure after the checks of the target ends the run in
/// v1's words, before writing the index: a folder of the parent's scope
/// that the walk cannot list, a page the pre-flight's plan cannot read,
/// a parent the folder cannot be made in, a folder the index cannot be
/// written in, and a settings file the run cannot restore.
#[test_case("locked folder", "notes/x", "[Errno 13] Permission denied: '[ROOT]/notes/locked'" ; "the walk")]
#[test_case("locked page", "notes/x", "[Errno 13] Permission denied: '[ROOT]/notes/alpha.md'" ; "the plan")]
#[test_case("locked parent", "notes/x", "[Errno 13] Permission denied: '[ROOT]/notes/x'" ; "the folder")]
#[test_case("locked folder of raw files", "notes/raw", "[Errno 13] Permission denied: '[ROOT]/notes/raw/._index.md." ; "the index")]
#[test_case("locked settings folder", "notes/x", "[Errno 13] Permission denied: '[ROOT]/.wiki/.settings.json." ; "the settings restore")]
fn a_failure_after_the_checks_is_v1s(setup: &str, name: &str, failure: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    // A folder or a page that cannot be read at all, or a folder that can
    // be read and not written.
    let (locked, mode) = match setup {
        "locked folder" => {
            fs::create_dir(sandbox.path("notes/locked"))?;
            (sandbox.path("notes/locked"), 0o000)
        }
        "locked page" => (sandbox.path("notes/alpha.md"), 0o000),
        "locked parent" => (sandbox.path("notes"), 0o555),
        "locked folder of raw files" => (sandbox.path("notes/raw"), 0o555),
        "locked settings folder" => {
            fs::remove_file(sandbox.path(".wiki/settings.json"))?;
            (sandbox.path(".wiki"), 0o555)
        }
        _ => anyhow::bail!("no tree {setup:?}"),
    };
    let open = fs::metadata(&locked)?.permissions();
    fs::set_permissions(&locked, fs::Permissions::from_mode(mode))?;
    let Run { result, .. } = sandbox.create(name, "The folder.", "Its content.");
    fs::set_permissions(&locked, open)?;
    let failed = result
        .err()
        .ok_or_else(|| anyhow::anyhow!("{setup:?} should fail"))?
        .to_string()
        .replace(&sandbox.root.display().to_string(), "[ROOT]");
    assert!(failed.starts_with(failure), "{failed}");
    let index = sandbox.path(name).join("_index.md");
    assert!(!index.exists(), "{setup:?}");
    assert!(!sandbox.path("notes/x").exists(), "{setup:?}");
    Ok(())
}

/// Checks that a fence git cannot draw inside a repository is noted where
/// the target is probed and again where the walk draws the fence, as v1
/// notes it, and that the run goes on unfenced.
#[test]
fn a_fence_git_cannot_draw_is_noted_by_the_probe_and_by_the_walk() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&["init", "-q"])?;
    let broken = sandbox.stand_in(&format!("core.excludesFile={}", "/dev/null"), "exit 128")?;
    let Run { result, notices } = sandbox.create_with(
        "notes/x",
        "The folder.",
        "Its content.",
        &broken,
        Some(PINNED),
    );
    assert_eq!(result?.as_str(), "notes/x/_index.md");
    assert_eq!(
        kinds(&notices[..2]),
        ["git_fence_unavailable", "git_fence_unavailable"]
    );
    assert!(!kinds(&notices[2..]).contains(&"git_fence_unavailable"));
    Ok(())
}

/// Checks that `new` reads the clock before it writes the index and again in
/// the sweep: with a pinned clock the index's two stamps agree, and with a
/// clock that moves between the reads, here while git draws the fence for
/// the pre-flight's walk, `created` is the first read and `updated` the
/// later one.
#[test]
fn the_clock_is_read_before_the_write_and_again_by_the_sweep() -> TestResult {
    let sandbox = Sandbox::new()?;
    let Run { result, .. } = sandbox.create("notes/raw", "The raw files.", "Its content.");
    let text = sandbox.read(&result?.to_string())?;
    assert_eq!(field(&text, "created"), Some(PINNED_STAMP));
    assert_eq!(field(&text, "updated"), Some(PINNED_STAMP));

    let sandbox = Sandbox::new()?;
    sandbox.git(&["init", "-q"])?;
    sandbox.git(&["add", "-A"])?;
    sandbox.git(&["commit", "-q", "-m", "wiki"])?;
    // The first `check-ignore` is the target's probe, before the first
    // read, and the second the fence of the walk, which waits.
    let probed = sandbox.top.join("probed");
    let fenced = sandbox.top.join("fenced");
    let slow = sandbox.stand_in(
        "check-ignore",
        &format!(
            "if [ -e '{probed}' ]; then [ -e '{fenced}' ] || {{ touch '{fenced}'; sleep 1.5; }}; else touch '{probed}'; fi",
            probed = probed.display(),
            fenced = fenced.display(),
        ),
    )?;
    let Run { result, .. } =
        sandbox.create_with("notes/raw", "The raw files.", "Its content.", &slow, None);
    let text = sandbox.read(&result?.to_string())?;
    let created = field(&text, "created").ok_or_else(|| anyhow::anyhow!("{text}"))?;
    let updated = field(&text, "updated").ok_or_else(|| anyhow::anyhow!("{text}"))?;
    assert!(created < updated, "{created} {updated}");
    Ok(())
}

/// Checks that the settings warnings are said once, ahead of every other
/// notice, and that the pre-flight's plan says nothing: a bare page of the
/// parent's scope is adopted once, and the folder with no index is given
/// one once, by the sweep.
#[test]
fn the_warnings_are_said_once_and_the_preflight_plan_says_nothing() -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::write(sandbox.path(".wiki/settings.json"), r#"{"bogus": 1}"#)?;
    fs::write(sandbox.path("notes/bare.md"), "Bare.\n")?;
    let Run { result, notices } = sandbox.prepare("notes/fresh");
    result?;
    assert_eq!(kinds(&notices), ["settings_warning"]);

    let Run { result, notices } =
        sandbox.create("notes/fresh", "The fresh folder.", "Its content.");
    assert_eq!(result?.as_str(), "notes/fresh/_index.md");
    assert_eq!(
        kinds(&notices),
        [
            "settings_warning",
            "page_adopt",
            "index_create",
            "link_add",
            "link_add",
            "link_add",
            "link_add",
            "cache_restore"
        ]
    );
    Ok(())
}

/// A competing save or the loss of a link target during the pre-flight
/// prevents adoption under stale settings.
#[test_case(false ; "new exclusions")]
#[test_case(true ; "lost link target")]
fn a_settings_change_during_preflight_stops_the_index_write(lost: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let marker = sandbox.path(".wiki/settings.json");
    fs::remove_file(&marker)?;
    sandbox.git(&["init", "-q"])?;
    let saved = r#"{"exclude": {"patterns": ["notes/raw"]}}"#;
    let target = sandbox.top.join("settings.json");
    let script = if lost {
        fs::write(&target, r#"{"titles": {"required": true}}"#)?;
        unix::fs::symlink(&target, &marker)?;
        format!("rm -f '{}'", target.display())
    } else {
        format!("printf '%s' '{saved}' > '{}'", marker.display())
    };
    let git = sandbox.stand_in("check-ignore", &script)?;
    let parent = sandbox.read("notes/_index.md")?;
    let Run { result, .. } = sandbox.create_with(
        "notes/raw",
        "The raw files.",
        "Its content.",
        &git,
        Some(PINNED),
    );
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err(".wiki/settings.json changed during the run. Rerun the command.".to_owned())
    );
    if lost {
        assert_eq!(fs::read_link(marker)?, target);
        assert!(!target.exists());
    } else {
        assert_eq!(fs::read_to_string(marker)?, saved);
    }
    assert!(!sandbox.path("notes/raw/_index.md").exists());
    assert_eq!(sandbox.read("notes/_index.md")?, parent);
    Ok(())
}

/// The sweep leaves a link that lost its target after the index write.
#[test]
fn the_sweep_preserves_a_settings_link_that_loses_its_target() -> TestResult {
    let sandbox = Sandbox::new()?;
    let target = sandbox.top.join("settings.json");
    let marker = sandbox.path(".wiki/settings.json");
    fs::rename(&marker, &target)?;
    unix::fs::symlink(&target, &marker)?;
    let draft = sandbox.prepare("notes/raw").result?;
    new::write_index(&draft, support::running())?;
    fs::remove_file(&target)?;
    let Run { result, .. } = sandbox.sweep(&draft, support::running());
    assert!(
        matches!(result, Err(UpdateError::Settings(_))),
        "{result:?}"
    );
    assert_eq!(fs::read_link(marker)?, target);
    assert!(!target.exists());
    assert!(!sandbox.read("notes/_index.md")?.contains("raw"));
    Ok(())
}

/// Checks that a cause of a refusal that lands after the pre-flight and
/// before the sweep fails the sweep with the index written and its parent's
/// row not wired, as in v1: a file that holds a conflict marker, or a wiki of
/// its own below the parent.
#[test_case("conflict" ; "conflict")]
#[test_case("inner wiki" ; "inner wiki")]
fn a_cause_after_the_preflight_fails_the_sweep_with_the_index_written(setup: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let draft = sandbox.prepare("notes/raw").result?;
    lay_out(&sandbox, setup)?;
    new::write_index(&draft, support::running())?;
    let Run { result, .. } = sandbox.sweep(&draft, support::running());
    assert!(
        matches!(
            result,
            Err(UpdateError::Conflicted(_) | UpdateError::Nested(_))
        ),
        "{result:?}"
    );
    assert_eq!(sandbox.read("notes/raw/_index.md")?, draft.text());
    assert!(!sandbox.read("notes/_index.md")?.contains("raw"));
    Ok(())
}

/// Checks that an index another run or an editor puts in place between the
/// pre-flight and the write, a link that leads nowhere among them, is
/// refused as the pre-flight refuses one, and left as it was.
#[test_case("another writer" ; "a file")]
#[test_case("dangling index" ; "a link that leads nowhere")]
fn an_index_written_after_the_preflight_is_never_replaced(setup: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let parent = sandbox.read("notes/_index.md")?;
    let draft = sandbox.prepare("notes/raw").result?;
    let index = sandbox.path("notes/raw/_index.md");
    lay_out(&sandbox, setup)?;
    let refused = new::write_index(&draft, support::running())
        .err()
        .ok_or_else(|| anyhow::anyhow!("the taken index should be refused"))?;
    assert_eq!(
        refused.to_string(),
        "Index already exists: notes/raw/_index.md (edit it; the generator never overwrites)."
    );
    if setup == "another writer" {
        assert_eq!(sandbox.read("notes/raw/_index.md")?, "another writer\n");
    } else {
        assert_eq!(fs::read_link(&index)?, sandbox.top.join("missing"));
    }
    let mut names: Vec<_> = fs::read_dir(sandbox.path("notes/raw"))?
        .map(|entry| Ok(entry?.file_name()))
        .collect::<std::io::Result<_>>()?;
    names.sort();
    assert_eq!(names, ["_index.md", "main.py"]);
    assert_eq!(sandbox.read("notes/_index.md")?, parent);
    Ok(())
}

/// Checks that a target is judged as the disk spells it, even when typed in
/// another case on a volume that folds case: an excluded folder is refused for
/// its pattern under either spelling, before the pre-flight would walk it
/// and refuse its conflict marker in that refusal's place, and an indexed
/// parent's index is written and named in the disk's spelling.
#[test_case("notes" ; "as on disk")]
#[test_case("NOTES" ; "in another case")]
fn a_mis_cased_target_is_judged_as_the_disk_spells_it(parent: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    // A volume formatted to keep case, as APFS may be, finds no `NOTES`.
    #[expect(
        clippy::print_stderr,
        reason = "the test says why it checks nothing on a volume that keeps case"
    )]
    if parent != "notes" && !sandbox.path(parent).try_exists()? {
        eprintln!("skipped: the temporary folder's volume does not fold case");
        return Ok(());
    }
    lay_out(&sandbox, "excluded conflict")?;
    let name = format!("{parent}/x");
    let Run { result, .. } = sandbox.create(&name, "D.", "C.");
    let refused = result
        .err()
        .ok_or_else(|| anyhow::anyhow!("{name:?} should be refused"))?;
    assert_eq!(
        refused.to_string(),
        "Folder is excluded from indexing (exclude.patterns 'notes')."
    );
    assert!(!sandbox.path("notes/x").exists());

    let sandbox = Sandbox::new()?;
    let created = sandbox
        .create(&format!("{parent}/fresh"), "D.", "C.")
        .result?;
    assert_eq!(created.as_str(), "notes/fresh/_index.md");
    let text = sandbox.read("notes/fresh/_index.md")?;
    assert_eq!(field(&text, "name"), Some("notes/fresh"));
    Ok(())
}

/// Checks that a run asked to stop once the index is written stops before
/// the sweep changes anything, the index left in place, and that a run
/// asked to stop before it begins writes nothing.
#[test]
fn an_interrupt_after_the_write_stops_the_sweep_with_the_index_written() -> TestResult {
    let sandbox = Sandbox::new()?;
    let parent = sandbox.read("notes/_index.md")?;
    let draft = sandbox.prepare("notes/raw").result?;
    new::write_index(&draft, support::running())?;
    let Run { result, .. } = sandbox.sweep(&draft, Context::new(&STOPPED));
    assert!(
        matches!(result, Err(UpdateError::Interrupted(_))),
        "{result:?}"
    );
    assert_eq!(sandbox.read("notes/raw/_index.md")?, draft.text());
    assert_eq!(sandbox.read("notes/_index.md")?, parent);

    let sandbox = Sandbox::new()?;
    let settings = sandbox.settings();
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &sandbox.git,
    );
    let Run { result, .. } = new::new(
        &mut listing,
        &settings,
        "notes/fresh",
        "The fresh folder.",
        "Its content.",
        Some(PINNED),
        Context::new(&STOPPED),
    );
    assert!(
        matches!(result, Err(NewError::Interrupted(_))),
        "{result:?}"
    );
    assert!(!sandbox.path("notes/fresh").exists());
    Ok(())
}

/// Checks that a run asked to stop during the pre-flight, here while git
/// draws the fence for the walk of the parent's scope once the target's own
/// probe has passed, stops with nothing written.
#[test]
fn an_interrupt_in_the_preflight_writes_nothing() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&["init", "-q"])?;
    let parent = sandbox.read("notes/_index.md")?;
    // The first `check-ignore` is the target's probe, and the second the
    // fence of the walk, which marks that it has begun and waits.
    let probed = sandbox.top.join("probed");
    let fencing = sandbox.top.join("fencing");
    let git = sandbox.stand_in(
        "check-ignore",
        &format!(
            "if [ -e '{probed}' ]; then touch '{fencing}'; sleep 2; else touch '{probed}'; fi",
            probed = probed.display(),
            fencing = fencing.display(),
        ),
    )?;
    let settings = sandbox.settings();
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &git,
    );
    let interrupted = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let Run { result, .. } = thread::scope(|threads| {
        threads.spawn(|| {
            while !fencing.exists() && !done.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(10));
            }
            interrupted.store(true, Ordering::Release);
        });
        let run = new::new(
            &mut listing,
            &settings,
            "notes/fresh",
            "The fresh folder.",
            "Its content.",
            Some(PINNED),
            Context::new(&interrupted),
        );
        done.store(true, Ordering::Release);
        run
    });
    assert!(
        matches!(result, Err(NewError::Interrupted(_))),
        "{result:?}"
    );
    assert!(fencing.exists());
    assert!(!sandbox.path("notes/fresh").exists());
    assert_eq!(sandbox.read("notes/_index.md")?, parent);
    Ok(())
}
