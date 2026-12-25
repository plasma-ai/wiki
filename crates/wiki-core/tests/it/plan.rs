//! Tests for the changes a walk proposes and the races between reads.

#[cfg(target_os = "linux")]
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::git::Git;
#[cfg(target_os = "linux")]
use wiki_core::name::ReadRootNameError;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::plan::Plan;
use wiki_core::plan::PlanError;
use wiki_core::read::ReadError;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::Tree;
use wiki_core::walk::WalkError;

use crate::support;
use crate::support::TestResult;

/// The time used to seed new files.
const NOW: &str = "2026-01-02T03:04:05Z";

/// A wiki and room beside it for files outside the walk.
struct Wiki {
    dir: TempDir,
    root: PathBuf,
    settings: Settings,
    git: Git,
}

impl Wiki {
    /// Writes the initial files without running an update.
    fn new(files: &[(&str, &str)]) -> TestResult<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?.join("wiki");
        fs::create_dir_all(root.join(".wiki"))?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        support::files(&root, files)?;
        let settings = Settings::new(root.clone(), Vec::new());
        // Keep Git off the path unless a test supplies it.
        let git = support::git_on(dir.path().as_os_str());
        Ok(Self {
            dir,
            root,
            settings,
            git,
        })
    }

    /// Returns a fresh listing so a second walk sees the current tree.
    fn listing(&self) -> Listing<'_> {
        Listing::new(
            self.root.clone(),
            PatternSource::Settings(&self.settings),
            &self.git,
        )
    }

    /// Walks the wiki from its root.
    fn walk(&self) -> TestResult<Tree> {
        Ok(self
            .listing()
            .walk(&RelativePath::root(), support::running())
            .result?)
    }

    /// Plans a previous walk against the files now on disk.
    fn plan(&self, tree: Tree) -> Result<Plan, PlanError> {
        plan::plan(
            &mut self.listing(),
            &self.settings,
            tree,
            NOW.to_owned(),
            false,
            &Listed::default(),
            support::running(),
        )
        .result
    }
}

/// Returns the proposed files and their full texts in write order.
fn changes(plan: &Plan) -> Vec<(&str, &str)> {
    plan.changes()
        .map(|(path, kept)| (path.as_str(), kept.text()))
        .collect()
}

/// Checks that pages precede indexes and child indexes precede parents on every pool.
#[test_case(1 ; "one worker")]
#[test_case(4 ; "four workers")]
fn changes_and_notices_follow_the_same_order(threads: usize) -> TestResult {
    let wiki = Wiki::new(&[
        ("intro.md", "# Intro\n"),
        (
            "a/page.md",
            "---\nname: old\ndesc: Text.\ncreated: c\nupdated: u\n---\n\n# Old\n\n<<<<<<< HEAD\n",
        ),
        ("z/_index.md", "---\n- draft\n---\n\n>>>>>>> branch\n"),
        (
            "_index.md",
            "---\nname: book\ntitle: Home\ndesc: Welcome.\ncreated: c\nupdated: u\n---\n\n# Old\n\n***\n\nKeep.\n",
        ),
    ])?;
    let tree = wiki.walk()?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let plan = pool.install(|| {
        plan::plan(
            &mut wiki.listing(),
            &wiki.settings,
            tree,
            NOW.to_owned(),
            true,
            &Listed::default(),
            support::running(),
        )
        .result
    })?;
    let intro = format!(
        "---\nname: intro\ntitle: Intro\ndesc: ...\ntags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n---\n\n# Intro\n"
    );
    let section = format!(
        "---\nname: a\ntitle: null\ndesc: ...\ntags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n---\n\n# a\n\n[[_index|..]]\n\n[[a/page|page]]: Text.\n\n***\n"
    );
    assert_eq!(
        changes(&plan),
        [
            ("intro.md", intro.as_str()),
            (
                "a/page.md",
                "---\nname: a/page\ntitle: null\ndesc: Text.\ncreated: c\nupdated: u\n---\n\n# a/page\n\n<<<<<<< HEAD\n"
            ),
            ("a/_index.md", section.as_str()),
            (
                "_index.md",
                concat!(
                    "---\nname: book\ntitle: Home\ndesc: Welcome.\ncreated: c\nupdated: u\n---\n\n# Home\n\n",
                    "[[a/_index|a/]]: ...\n\n",
                    "[[intro|intro]]: ...\n\n",
                    "[[z/_index|z/]]: ...\n\n",
                    "***\n\nKeep.\n",
                )
            ),
        ]
    );
    let conflicted: Vec<_> = plan.conflicted().map(RelativePath::as_str).collect();
    assert_eq!(conflicted, ["a/page.md", "z/_index.md"]);
    let notices: Vec<_> = plan.notices().iter().map(Notice::description).collect();
    assert_eq!(
        notices,
        [
            "Adopted bare page: intro.md (frontmatter added; title: seeded from its H1)",
            "Malformed frontmatter (not a key: value mapping) in z/_index.md",
            "New index: a/_index.md (fill in its desc)",
            "New link: [[a/page|page]] in a/_index.md",
            "New link: [[a/_index|a/]] in _index.md",
            "New link: [[z/_index|z/]] in _index.md",
            "New link: [[intro|intro]] in _index.md",
        ]
    );
    Ok(())
}

/// Checks that the first bad page wins, then the deepest bad index, then its parents.
#[test_case(1 ; "one worker")]
#[test_case(4 ; "four workers")]
fn fixing_one_decode_error_reveals_the_next_in_plan_order(threads: usize) -> TestResult {
    let wiki = Wiki::new(&[("notes/deep/start.md", "# Start\n")])?;
    let failures = [
        "first.md",
        "second.md",
        "notes/deep/_index.md",
        "notes/_index.md",
        "_index.md",
    ];
    for file in failures {
        fs::write(wiki.root.join(file), b"ok\n\xff")?;
    }
    let tree = wiki.walk()?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    for file in failures {
        let error = pool
            .install(|| wiki.plan(tree.clone()))
            .expect_err("invalid UTF-8");
        let PlanError::Read(ReadError::Decode { path, start }) = error else {
            anyhow::bail!("expected a decoding error for {file}, got {error:?}");
        };
        assert_eq!((path.as_str(), start), (file, 3));
        fs::write(wiki.root.join(file), "---\nname: fixed\n---\n")?;
    }
    wiki.plan(tree)?;
    Ok(())
}

/// A page loses its explicit .md suffix when the asset sharing its stem goes away.
#[test]
fn removing_an_asset_keeps_the_pages_own_description() -> TestResult {
    let wiki = Wiki::new(&[
        (
            "notes/_index.md",
            concat!(
                "---\nname: notes\ndesc: Notes.\ncreated: c\nupdated: u\n---\n\n# notes\n\n",
                "[[_index|..]]\n\n",
                "[[notes/build|build]]: Build script.\n\n",
                "[[notes/build.md|build.md]]: Keep this\npage description.\n\n",
                "[[notes/café|café]]: Café script.\n\n",
                "[[notes/café.md|café.md]]: Menu.\n\n",
                "[[notes/te\u{301}|té]]: Tea script.\n\n",
                "[[notes/té.md|té.md]]: Tea menu.\n\n",
                "[[notes/guide|guide]]: Unrelated page.\n\n",
                "[[notes/notes.md|notes.md]]: Another page.\n\n",
                "[[notes/run|run]]: Run script.\n\n",
                "[[notes/run.md|run.md]]: Removed page.\n\n",
                "***\n\nOverview.\n",
            ),
        ),
        ("notes/build.md", "---\ndesc: ...\n---\n"),
        ("notes/cafe\u{301}.md", "---\ndesc: ...\n---\n"),
        ("notes/té.md", "---\ndesc: ...\n---\n"),
        ("notes/guide.md", "---\ndesc: ...\n---\n"),
        ("notes/notes.md", "---\ndesc: ...\n---\n"),
        ("notes/notes.md.md", "---\ndesc: Another page.\n---\n"),
        ("notes/run", "raw"),
    ])?;
    let plan = wiki.plan(wiki.walk()?)?;
    let (_, index) = plan
        .changes()
        .find(|(path, _)| path.as_str() == "notes/_index.md")
        .expect("the rows change");
    assert_eq!(
        index.text(),
        concat!(
            "---\nname: notes\ndesc: Notes.\ncreated: c\nupdated: u\n---\n\n# notes\n\n",
            "[[_index|..]]\n\n",
            "[[notes/build|build]]: Keep this\npage description.\n\n",
            "[[notes/café|café]]: Menu.\n\n",
            "[[notes/guide|guide]]: Unrelated page.\n\n",
            "[[notes/notes|notes]]: ...\n\n",
            "[[notes/notes.md.md|notes.md.md]]: Another page.\n\n",
            "[[notes/run|run]]: Run script.\n\n",
            "[[notes/te\u{301}|té]]: Tea menu.\n\n",
            "***\n\nOverview.\n",
        )
    );
    Ok(())
}

/// Checks that a category orders rows without changing the target or the authored wrapping.
#[test]
fn categories_and_descriptions_come_from_the_matching_child() -> TestResult {
    let wiki = Wiki::new(&[
        (
            "notes/_index.md",
            concat!(
                "---\nname: notes\ndesc: Notes.\ncreated: c\nupdated: u\n---\n\n# notes\n\n",
                "[[notes/a|a]]: Old.\n\n",
                "[[notes/b|b]]: Keep\nmy wrapping.\n\n",
                "[[notes/d|d]]: Keep this.\n\n",
                "***\n\nOverview.\n",
            ),
        ),
        (
            "notes/a.md",
            "---\ndesc: |-\n  Start.\n  ***\n  [[x|y]]: Text.\ncategory: zeta\n---\n",
        ),
        (
            "notes/b.md",
            "---\ndesc: Keep my wrapping.\ncategory: alpha\n---\n",
        ),
        (
            "notes/c/_index.md",
            "---\ndesc: Child.\ncategory: alpha\n---\n",
        ),
        ("notes/d.md", "---\ndesc: ...\n---\n"),
        ("notes/file", "raw"),
        ("notes/file.md", "---\ndesc: The page.\n---\n"),
    ])?;
    let plan = wiki.plan(wiki.walk()?)?;
    let (_, index) = plan
        .changes()
        .find(|(path, _)| path.as_str() == "notes/_index.md")
        .expect("the rows change");
    assert_eq!(
        index.text(),
        concat!(
            "---\nname: notes\ndesc: Notes.\ncreated: c\nupdated: u\n---\n\n# notes\n\n",
            "[[_index|..]]\n\n",
            "[[notes/b|[alpha] b]]: Keep\nmy wrapping.\n\n",
            "[[notes/c/_index|[alpha] c/]]: Child.\n\n",
            "[[notes/a|[zeta] a]]: Start.\n\\***\n[\\[x|y]]: Text.\n\n",
            "[[notes/d|d]]: Keep this.\n\n",
            "[[notes/file|file]]: ...\n\n",
            "[[notes/file.md|file.md]]: The page.\n\n",
            "***\n\nOverview.\n",
        )
    );
    let overwritten: Vec<_> = plan
        .notices()
        .iter()
        .filter_map(|notice| {
            if let Notice::DescOverwrite { page, .. } = notice {
                Some(page.as_deref())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(overwritten, [Some("notes/a.md")]);
    Ok(())
}

/// Checks that unsafe paths cannot add body lines or change the meaning of a link.
#[test]
fn an_unrepresentable_path_cannot_supply_a_heading_or_link_target() -> TestResult {
    let root = "---\nname: book\ndesc: Book.\ncreated: c\nupdated: u\n---\n\n# book\n\n***\n";
    let wiki = Wiki::new(&[
        ("_index.md", root),
        ("one\ntwo.md", "---\nname: old\n---\n\n# Old\n\nBody.\n"),
        ("one\rtwo.md", "Bare.\r\n"),
        (
            "a|b/_index.md",
            "---\nname: old\n---\n\n# Old\n\n***\n\nKeep.\n",
        ),
        (
            "a|b/sub/page.md",
            "---\nname: a|b/sub/page\ndesc: Page.\ncreated: c\nupdated: u\n---\n",
        ),
    ])?;
    let plan = wiki.plan(wiki.walk()?)?;
    assert!(changes(&plan).is_empty());
    let skipped: Vec<_> = plan
        .notices()
        .iter()
        .filter_map(|notice| match notice {
            Notice::NameSkip { path, .. } => Some(path.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        skipped,
        [
            "one\ntwo.md",
            "one\rtwo.md",
            "a|b/sub/_index.md",
            "a|b/_index.md",
            "a|b"
        ]
    );
    Ok(())
}

/// Checks that skipping a file also keeps its original line endings.
#[test]
fn unsafe_files_are_never_normalized() -> TestResult {
    let wiki = Wiki::new(&[
        ("_index.md", "Truncated.\r\n"),
        ("open.md", "---\r\ndesc: unfinished\r\n"),
        ("flow.md", "---\r\n{name: old}\r\n---\r\n"),
    ])?;
    let plan = wiki.plan(wiki.walk()?)?;
    assert!(changes(&plan).is_empty());
    assert_eq!(plan.notices().len(), 3);
    Ok(())
}

/// Checks that two assets with canonically equivalent names keep their own rows.
#[test_case(false ; "both assets already linked")]
#[test_case(true ; "only one asset already linked")]
fn distinct_spellings_keep_distinct_descriptions(adding: bool) -> TestResult {
    let composed = "[[café.bin|café.bin]]: Composed.\n\n";
    let decomposed = "[[cafe\u{301}.bin|café.bin]]: Decomposed.\n\n";
    let row = if adding { "" } else { decomposed };
    let header = "---\nname: book\ndesc: Book.\ncreated: c\nupdated: u\n---\n\n# book\n\n";
    let index = format!("{header}{composed}{row}***\n");
    let wiki = Wiki::new(&[
        ("_index.md", &index),
        ("café.bin", ""),
        ("cafe\u{301}.bin", ""),
    ])?;
    // Supply both spellings even on a volume that folds one onto the other.
    let mut tree = wiki.walk()?;
    tree.folders[0].files = vec![
        RelativePath::new("cafe\u{301}.bin")?,
        RelativePath::new("café.bin")?,
    ];
    let plan = wiki.plan(tree.clone())?;
    let first = if adding {
        "[[cafe\u{301}.bin|café.bin]]: ...\n\n"
    } else {
        decomposed
    };
    let expected = format!("{header}{first}{composed}***\n");
    assert_eq!(changes(&plan), [("_index.md", expected.as_str())]);
    fs::write(wiki.root.join("_index.md"), expected)?;
    assert!(changes(&wiki.plan(tree)?).is_empty());
    Ok(())
}

/// Checks that a disputed row with two possible destinations cannot be pruned.
#[test_case("---\n\n[[Å.png|Å.png]]: Keep." ; "leading rule")]
#[test_case("[[Å.png|Å.png]]: Keep.\n\n---\n\nImportant." ; "following page confirms its row")]
#[test_case("\\[\\[Å.png|Å.png\\]\\]: Keep.\n\n---\n\nImportant." ; "escaped row")]
fn an_ambiguous_alias_keeps_the_original_index(rows: &str) -> TestResult {
    let header = "---\nname: book\ndesc: Book.\ncreated: c\nupdated: u\n---\n\n# book\n\n";
    let index = format!("{header}{rows}\n\n[[b|b]]: B.\n\n***\n");
    let page = "---\nname: b\ndesc: B.\ncreated: c\nupdated: u\n---\n";
    let wiki = Wiki::new(&[
        ("_index.md", &index),
        ("b.md", page),
        ("Å.png", ""),
        ("A\u{30a}.png", ""),
    ])?;
    // Supply both spellings even on a volume that folds one onto the other.
    let mut tree = wiki.walk()?;
    tree.folders[0].files = vec![
        RelativePath::new("A\u{30a}.png")?,
        RelativePath::new("b.md")?,
        RelativePath::new("Å.png")?,
    ];
    let plan = wiki.plan(tree)?;
    assert!(changes(&plan).is_empty(), "{:?}", changes(&plan));
    assert!(matches!(plan.notices(), [Notice::IndexAmbiguous { .. }]));
    Ok(())
}

/// Checks that a unique match keeps the row spelling but reads the listed page.
#[test]
fn a_normalized_match_reads_the_listed_child() -> TestResult {
    let index = concat!(
        "---\nname: book\ndesc: Book.\ncreated: c\nupdated: u\n---\n\n# book\n\n",
        "[[café|café]]: ...\n\n***\n",
    );
    let page = "---\nname: café\ndesc: The page.\ncreated: c\nupdated: u\n---\n";
    let wiki = Wiki::new(&[("_index.md", index), ("cafe\u{301}.md", page)])?;
    let plan = wiki.plan(wiki.walk()?)?;
    let expected = index.replace("...", "The page.");
    assert_eq!(changes(&plan), [("_index.md", expected.as_str())]);
    assert!(plan.notices().is_empty());
    Ok(())
}

/// Checks that a skipped index still contributes its description to the parent.
#[test_case("{desc: Kept.}", "keys are not column-0 key: value lines", "Kept." ; "flow mapping")]
#[test_case("tags: [a,\ndesc: d\nk: v]", "its repair would break the YAML", "d" ; "key inside a collection")]
fn an_unsafe_index_can_be_read_without_rewriting_it(
    fields: &str,
    reason: &str,
    desc: &str,
) -> TestResult {
    let root = concat!(
        "---\nname: book\ndesc: Book.\ncreated: c\nupdated: u\n---\n\n# book\n\n",
        "[[notes/_index|notes/]]: ...\n\n***\n",
    );
    let child = format!("---\n{fields}\n---\n\n# Draft\n\n***\n\nKeep me.\n");
    let wiki = Wiki::new(&[("_index.md", root), ("notes/_index.md", &child)])?;
    let plan = wiki.plan(wiki.walk()?)?;
    let expected = root.replace("...", desc);
    assert_eq!(changes(&plan), [("_index.md", expected.as_str())]);
    assert_eq!(
        plan.notices(),
        [Notice::FrontmatterMalformed {
            path: "notes/_index.md".to_owned(),
            reason: reason.to_owned(),
        }]
    );
    Ok(())
}

/// Checks that only Git's candidate keeps a clean page for a later stamp check.
#[test_case("café.md", "cafe\u{301}.md" ; "decomposed in git")]
#[test_case("cafe\u{301}.md", "café.md" ; "composed in git")]
fn listed_names_match_across_unicode_normal_forms(file: &str, listed: &str) -> TestResult {
    let page = "---\nname: café\ndesc: Cafe.\ncreated: c\nupdated: u\n---\n";
    let wiki = Wiki::new(&[
        (file, page),
        (
            "cafe.md",
            "---\nname: cafe\ndesc: Plain.\ncreated: c\nupdated: u\n---\n",
        ),
    ])?;
    let plan = plan::plan(
        &mut wiki.listing(),
        &wiki.settings,
        wiki.walk()?,
        NOW.to_owned(),
        false,
        &Listed::new([listed]),
        support::running(),
    )
    .result?;
    let candidates: Vec<_> = plan
        .files()
        .filter_map(|(position, _)| {
            let kept = plan.kept(position)?;
            (!kept.changes()).then_some(kept.baseline())
        })
        .collect();
    assert_eq!(candidates, [Some(page)]);
    assert_eq!(
        plan.changes()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        ["_index.md"]
    );
    Ok(())
}

/// What takes the place of a walked page and folder.
#[derive(Clone, Copy)]
enum Replacement {
    Absent,
    DifferentKind,
    Symlink,
}

/// Checks that a stale walk prunes vanished entries and skips their whole subtrees.
#[test_case(Replacement::Absent ; "removed")]
#[test_case(Replacement::DifferentKind ; "page became a directory and folder became a file")]
#[test_case(Replacement::Symlink ; "links to files outside the wiki")]
fn replacements_after_the_walk_are_not_planned(replacement: Replacement) -> TestResult {
    let wiki = Wiki::new(&[
        (
            "_index.md",
            concat!(
                "---\nname: book\ndesc: Book.\ncreated: c\nupdated: u\n---\n\n# book\n\n",
                "[[../outside-link|outside]]: Old.\n\n",
                "[[notes/_index|notes/]]: Section.\n\n",
                "[[post|post]]: Post.\n\n",
                "[[stay|stay]]: Keep.\n\n***\n",
            ),
        ),
        ("notes/deep/page.md", "# Nested\n"),
        ("post.md", "# Post\n"),
        (
            "stay.md",
            "---\nname: stay\ndesc: Keep.\ncreated: c\nupdated: u\n---\n",
        ),
    ])?;
    // The outside link is pruned without asking why the walk omitted it.
    unix::fs::symlink("secret.md", wiki.dir.path().join("outside-link.md"))?;
    let tree = wiki.walk()?;
    let folder = wiki.root.join("notes");
    let page = wiki.root.join("post.md");
    let outside = wiki.dir.path().join("outside");
    let secret = wiki.dir.path().join("secret.md");
    fs::rename(&folder, &outside)?;
    fs::rename(&page, &secret)?;
    // Reading either replacement through a link would fail even before planning a row.
    fs::write(outside.join("deep/page.md"), b"\xff")?;
    fs::write(&secret, b"\xff")?;
    match replacement {
        Replacement::Absent => {}
        Replacement::DifferentKind => {
            fs::write(&folder, "new file")?;
            fs::create_dir(&page)?;
            fs::write(page.join("late.md"), "# Late\n")?;
        }
        Replacement::Symlink => {
            unix::fs::symlink(outside, folder)?;
            unix::fs::symlink(secret, page)?;
        }
    }
    let plan = wiki.plan(tree)?;
    let files: Vec<_> = plan.files().map(|(_, path)| path.as_str()).collect();
    assert_eq!(files, ["stay.md", "_index.md"]);
    assert_eq!(
        changes(&plan),
        [(
            "_index.md",
            concat!(
                "---\nname: book\ndesc: Book.\ncreated: c\nupdated: u\n---\n\n# book\n\n",
                "[[stay|stay]]: Keep.\n\n***\n",
            )
        )]
    );
    let mut notices = vec![
        "Pruned link: [[../outside-link|outside]] from _index.md",
        "Pruned link: [[notes/_index|notes/]] from _index.md",
    ];
    if matches!(replacement, Replacement::Symlink) {
        notices.push(
            "Link targets a symlink: [[post|post]] in _index.md (symlinked files are not indexed)",
        );
    }
    notices.push("Pruned link: [[post|post]] from _index.md");
    assert_eq!(
        plan.notices()
            .iter()
            .map(Notice::description)
            .collect::<Vec<_>>(),
        notices
    );
    Ok(())
}

/// Checks that a symlink taking an index's place after the walk fails before the target is read.
#[test]
fn an_index_replaced_with_a_link_stops_planning() -> TestResult {
    let wiki = Wiki::new(&[("notes/_index.md", "---\nname: notes\n---\n")])?;
    let tree = wiki.walk()?;
    let index = wiki.root.join("notes/_index.md");
    let outside = wiki.dir.path().join("outside");
    fs::write(&outside, b"\xff")?;
    fs::remove_file(&index)?;
    unix::fs::symlink(outside, index)?;
    let error = wiki
        .plan(tree)
        .expect_err("an index must be a regular file");
    assert_eq!(
        error.to_string(),
        "Cannot read notes/_index.md (a symlink)."
    );
    Ok(())
}

/// Checks that planning a scope below an external link refuses to read through it.
#[test]
fn a_scope_below_an_external_link_cannot_import_its_pages() -> TestResult {
    let wiki = Wiki::new(&[])?;
    let outside = wiki.dir.path().join("outside");
    fs::create_dir_all(outside.join("area"))?;
    fs::write(
        outside.join("area/page.md"),
        "---\nname: out/area/page\ndesc: Secret.\ncreated: c\nupdated: u\n---\n",
    )?;
    fs::write(
        outside.join("area/_index.md"),
        "---\nname: out/area\ndesc: Area.\ncreated: c\nupdated: u\n---\n\n# area\n\n[[out/area/page|page]]: Kept.\n\n***\n",
    )?;
    unix::fs::symlink(outside, wiki.root.join("out"))?;
    let scope = RelativePath::new("out/area")?;
    let tree = wiki.listing().walk(&scope, support::running()).result?;
    let error = wiki
        .plan(tree)
        .expect_err("a managed read cannot follow a link");
    assert!(matches!(
        error,
        PlanError::Read(ReadError::Os { path, .. }) if path == wiki.root.join("out/area/page.md")
    ));
    Ok(())
}

/// A change after the page has been read.
#[derive(Clone, Copy)]
enum LateChange {
    DeletePage,
    DeleteFolder,
    EditDescriptions,
}

/// Checks that the current plan uses the fields already read and the next one sees the edit.
#[test_case(LateChange::DeletePage ; "page deleted after reading its index")]
#[test_case(LateChange::DeleteFolder ; "folder deleted before reading its index")]
#[test_case(LateChange::EditDescriptions ; "both descriptions edited after reading")]
fn late_changes_reach_parent_rows_on_the_next_walk(change: LateChange) -> TestResult {
    let root = "---\nname: book\ndesc: Book.\ncreated: c\nupdated: u\n---\n\n# book\n\n[[notes/_index|notes/]]: Section.\n\n***\n";
    let index = concat!(
        "---\nname: notes\ndesc: Section.\ncreated: c\nupdated: u\n---\n\n# notes\n\n",
        "[[_index|..]]\n\n[[notes/start|start]]: First.\n\n***\n",
    );
    let page = "---\nname: notes/start\ndesc: First.\ncreated: c\nupdated: u\n---\n";
    let wiki = Wiki::new(&[
        ("_index.md", root),
        ("notes/_index.md", index),
        ("notes/start.md", page),
    ])?;
    let context = support::running();
    let listed = Listed::default();
    let tree = plan::judge(&wiki.root, wiki.walk()?);
    let pages = plan::stage_pages(&wiki.root, &tree, NOW, false, &listed, context)?;
    if matches!(change, LateChange::DeleteFolder) {
        fs::remove_dir_all(wiki.root.join("notes"))?;
    }
    let drafts = plan::stage_index_blocks(&wiki.root, &tree, NOW, false, context)?;
    match change {
        LateChange::DeletePage => fs::remove_file(wiki.root.join("notes/start.md"))?,
        LateChange::DeleteFolder => {}
        LateChange::EditDescriptions => {
            fs::write(
                wiki.root.join("notes/start.md"),
                page.replace("First.", "Second."),
            )?;
            fs::write(
                wiki.root.join("notes/_index.md"),
                index.replace("Section.", "Revised."),
            )?;
        }
    }
    let indexes = plan::stage_index_rows(
        &wiki.root,
        &tree,
        &pages,
        drafts,
        NOW,
        &wiki.settings,
        &listed,
        context,
    )?;
    let plan = plan::finish(&mut wiki.listing(), NOW.to_owned(), pages, indexes, context).result?;
    if matches!(change, LateChange::DeleteFolder) {
        let fresh = format!(
            "---\nname: notes\ndesc: ...\ntags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/start|start]]: ...\n\n***\n"
        );
        assert_eq!(changes(&plan), [("notes/_index.md", fresh.as_str())]);
    } else {
        assert!(changes(&plan).is_empty(), "{:?}", changes(&plan));
        assert!(plan.notices().is_empty(), "{:?}", plan.notices());
    }

    let next = wiki.plan(wiki.walk()?)?;
    match change {
        LateChange::DeletePage => {
            let pruned = index.replace("[[notes/start|start]]: First.\n\n", "");
            assert_eq!(changes(&next), [("notes/_index.md", pruned.as_str())]);
        }
        LateChange::DeleteFolder => {
            let pruned = root.replace("[[notes/_index|notes/]]: Section.\n\n", "");
            assert_eq!(changes(&next), [("_index.md", pruned.as_str())]);
        }
        LateChange::EditDescriptions => {
            let child = index
                .replace("Section.", "Revised.")
                .replace("First.", "Second.");
            let parent = root.replace("Section.", "Revised.");
            assert_eq!(
                changes(&next),
                [
                    ("notes/_index.md", child.as_str()),
                    ("_index.md", parent.as_str())
                ]
            );
        }
    }
    Ok(())
}

/// Checks that an error explaining a prune takes precedence over a later index failure.
#[test_case(false ; "git cannot start")]
#[test_case(true ; "interrupted before asking git")]
fn a_failed_prune_check_stops_at_its_row(interrupted: bool) -> TestResult {
    let wiki = Wiki::new(&[(
        "notes/_index.md",
        "---\nname: notes\n---\n\n# notes\n\n[[notes/late|late]]: Late.\n\n***\n",
    )])?;
    fs::write(wiki.root.join("_index.md"), b"\xff")?;
    let tree = plan::judge(&wiki.root, wiki.walk()?);
    // The walk missed the file, but explaining the removed row now needs Git.
    fs::write(wiki.root.join("notes/late.md"), "# Late\n")?;
    let context = support::running();
    let listed = Listed::default();
    let pages = plan::stage_pages(&wiki.root, &tree, NOW, false, &listed, context)?;
    let drafts = plan::stage_index_blocks(&wiki.root, &tree, NOW, false, context)?;
    let indexes = plan::stage_index_rows(
        &wiki.root,
        &tree,
        &pages,
        drafts,
        NOW,
        &wiki.settings,
        &listed,
        context,
    )?;
    let program = wiki.dir.path().join("git");
    fs::write(&program, "#!/bin/sh\n")?;
    fs::set_permissions(program, fs::Permissions::from_mode(0o644))?;
    let stopped = AtomicBool::new(interrupted);
    let error = plan::finish(
        &mut wiki.listing(),
        NOW.to_owned(),
        pages,
        indexes,
        Context::new(&stopped),
    )
    .result
    .expect_err("the pruned target cannot be checked");
    if interrupted {
        assert!(matches!(error, PlanError::Interrupted(_)), "{error:?}");
    } else {
        assert!(
            matches!(error, PlanError::Walk(WalkError::Git(_))),
            "{error:?}"
        );
    }
    Ok(())
}

/// Checks that an unreadable page or folder fails at the first inaccessible file.
#[test_case("notes/page.md", "notes/page.md" ; "page")]
#[test_case("notes/deep", "notes/deep/_index.md" ; "leaf folder")]
#[test_case("notes", "notes/_index.md" ; "parent folder")]
fn losing_read_access_after_the_walk_reports_the_path(locked: &str, expected: &str) -> TestResult {
    let wiki = Wiki::new(&[
        ("notes/page.md", "# Page\n"),
        ("notes/deep/post.md", "# Post\n"),
    ])?;
    let tree = wiki.walk()?;
    let locked = wiki.root.join(locked);
    let original = fs::metadata(&locked)?.permissions();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    let result = wiki.plan(tree);
    fs::set_permissions(locked, original)?;
    let failure = result.expect_err("permission denied");
    let PlanError::Read(ReadError::Os { path, error }) = failure else {
        anyhow::bail!("expected a read failure for {expected}, got {failure:?}");
    };
    assert_eq!(path, wiki.root.join(expected));
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    Ok(())
}

/// Checks that a pending interrupt takes precedence over a page's decoding error.
#[test]
fn an_interrupted_plan_never_reads_the_first_page() -> TestResult {
    let wiki = Wiki::new(&[])?;
    fs::write(wiki.root.join("page.md"), b"\xff")?;
    let stopped = AtomicBool::new(true);
    let run = plan::plan(
        &mut wiki.listing(),
        &wiki.settings,
        wiki.walk()?,
        NOW.to_owned(),
        false,
        &Listed::default(),
        Context::new(&stopped),
    );
    assert!(matches!(run.result, Err(PlanError::Interrupted(_))));
    Ok(())
}

/// Checks that a root index can supply a name when the folder name cannot be decoded.
#[cfg(target_os = "linux")]
#[test]
fn an_undecodable_root_folder_needs_an_index_name() -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = dir
        .path()
        .canonicalize()?
        .join(OsStr::from_bytes(b"caf\xe9"));
    fs::create_dir(&root)?;
    let wiki = Wiki {
        settings: Settings::new(root.clone(), Vec::new()),
        git: support::git_on(dir.path().as_os_str()),
        dir,
        root,
    };
    let error = wiki
        .plan(wiki.walk()?)
        .expect_err("a fresh index needs a name");
    let PlanError::RootName(ReadRootNameError::NotUtf8 { path, at }) = error else {
        anyhow::bail!("expected an invalid folder name, got {error:?}");
    };
    assert_eq!(path, wiki.root);
    assert_eq!(at, 3);
    fs::write(wiki.root.join("_index.md"), "---\nname: book\n---\n")?;
    let plan = wiki.plan(wiki.walk()?)?;
    let index = format!(
        "---\nname: book\ndesc: ...\ncreated: {NOW}\nupdated: {NOW}\n---\n\n# book\n\n***\n"
    );
    assert_eq!(changes(&plan), [("_index.md", index.as_str())]);
    Ok(())
}

/// Checks that a skipped child supplies its stored stamp to aliases in its parent's row.
#[test_case("name: &id old\ncopy: *id", "its repair would break the YAML"; "orphaned alias")]
#[test_case("name: old", "a display field aliases updated"; "a stamp would change its own input")]
fn skipped_children_keep_their_stamp_in_the_parent(fields: &str, reason: &str) -> TestResult {
    let index = concat!(
        "---\nname: book\ndesc: Book.\ncreated: c\nupdated: u\n---\n\n# book\n\n",
        "[[notes/_index|notes/]]: ...\n\n[[page|page]]: ...\n\n***\n",
    );
    let child = format!(
        "---\n{fields}\nupdated: &when 2025-01-01T00:00:00Z\ndesc: *when\ntitle: *when\n---\n\n# 2025-01-01T00:00:00Z\n"
    );
    let wiki = Wiki::new(&[
        ("_index.md", index),
        ("notes/_index.md", &child),
        ("page.md", &child),
    ])?;
    let plan = wiki.plan(wiki.walk()?)?;
    for path in ["page.md", "notes/_index.md"] {
        assert!(
            plan.notices().contains(&Notice::FrontmatterMalformed {
                path: path.to_owned(),
                reason: reason.to_owned(),
            }),
            "{:?}",
            plan.notices()
        );
    }
    let expected = index.replace("...", "2025-01-01T00:00:00Z");
    assert_eq!(changes(&plan), [("_index.md", expected.as_str())]);
    wiki_core::apply::apply(&wiki.root, &plan, support::running()).result?;
    assert_eq!(
        fs::read_to_string(wiki.root.join("_index.md"))?,
        expected.replace("updated: u", &format!("updated: {NOW}"))
    );
    for now in ["2026-02-01T00:00:00Z", "2026-03-01T00:00:00Z"] {
        let again = plan::plan(
            &mut wiki.listing(),
            &wiki.settings,
            wiki.walk()?,
            now.to_owned(),
            false,
            &Listed::default(),
            support::running(),
        )
        .result?;
        assert!(changes(&again).is_empty());
    }
    Ok(())
}
