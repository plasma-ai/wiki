//! Index resolution, changes during a map, and the word count cache.

use std::fs;
use std::os::unix;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use std::time::SystemTime;

use rustix::fs::Access;
use rustix::fs::access;
use serde_json::Value;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::counts;
use wiki_core::counts::Counts;
use wiki_core::counts::CountsError;
use wiki_core::map;
use wiki_core::map::DescLimit;
use wiki_core::map::Indexes;
use wiki_core::map::MapError;
use wiki_core::map::MapOptions;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;
use crate::support::Wiki;
use crate::support::running;

const CACHE: &str = ".wiki/cache/word_counts.v2.json";

/// The two listed pages contribute three words to the notes folder.
fn wiki() -> TestResult<Wiki> {
    Wiki::new(&[
        (".wiki/settings.json", "{}"),
        (
            "_index.md",
            "# wiki\n[[notes/_index|notes/]]\n[[keep|keep]]\n***\n",
        ),
        ("keep.md", "keep\n"),
        (
            "notes/_index.md",
            "# notes\n[[notes/live|live]]\n[[notes/gone|gone]]\n***\n",
        ),
        ("notes/live.md", "one two\n"),
        ("notes/gone.md", "three\n"),
    ])
}

impl Wiki {
    fn map(&self, scope: &str, options: &MapOptions) -> Result<String, MapError> {
        let run = map::map(
            &mut self.listing(),
            &self.settings,
            scope,
            options,
            running(),
        );
        Ok(run.result?.text)
    }

    fn counts(&self) -> Result<Counts, CountsError> {
        counts::load_counts(&mut self.listing(), None, running()).result
    }
}

/// Checks that a file lost after the survey neither contributes stale words nor hides a sibling.
#[test_case(false; "new listing")]
#[test_case(true; "same listing as the survey")]
fn a_page_deleted_during_counting_becomes_a_broken_row(reuse_listing: bool) -> TestResult {
    let wiki = wiki()?;
    wiki.counts()?;
    let gone = wiki.root.join("notes/gone.md");
    fs::write(&gone, "the page changed\n")?;
    let mut listing = wiki.listing();
    let survey = counts::survey(&mut listing, running()).result?;
    fs::remove_file(gone)?;
    let counted = counts::count(
        &wiki.root,
        survey,
        counts::read_cache(&wiki.root),
        running(),
    )?;

    let options = MapOptions {
        words: true,
        ..MapOptions::default()
    };
    if !reuse_listing {
        listing = wiki.listing();
    }
    let rendered = map::render(
        &mut listing,
        &mut Indexes::new(),
        "",
        &options,
        wiki.settings.map()?,
        counted.counts(),
        running(),
    );
    assert_eq!(
        rendered.result?.text,
        "notes/ (5/7)\n  live (2)\n  gone (broken)\nkeep (1)"
    );
    Ok(())
}

/// Checks that a folder losing its index after the parent was read keeps its row without a warning.
#[test_case(false; "index deleted before descent")]
#[test_case(true; "folder deleted after the probe")]
fn disappearance_during_descent_only_omits_the_children(folder: bool) -> TestResult {
    let wiki = wiki()?;
    let mut indexes = Indexes::new();
    let mut listing = wiki.listing();
    indexes
        .gather(&mut listing, "", Some(0), running())
        .result?;
    if folder {
        let folders = ["notes".to_owned()];
        let probed = Indexes::probe(&listing, &folders, running())?;
        fs::remove_dir_all(wiki.root.join("notes"))?;
        indexes
            .read_probed(&mut listing, &folders, &probed, running())
            .result?;
    } else {
        fs::remove_file(wiki.root.join("notes/_index.md"))?;
    }
    let rendered = map::render(
        &mut listing,
        &mut indexes,
        "",
        &MapOptions::default(),
        wiki.settings.map()?,
        &Counts::new(),
        running(),
    );
    assert_eq!(rendered.result?.text, "notes/\nkeep");
    assert!(rendered.notices.is_empty(), "{:?}", rendered.notices);
    Ok(())
}

/// Checks that a survey skips vanished and redirected folders and treats undecodable prose as zero words.
#[test]
fn a_saved_listing_cannot_send_the_count_outside_the_tree() -> TestResult {
    let wiki = wiki()?;
    support::files(
        &wiki.root,
        &[("doomed/gone.md", "text"), ("notes/sub/deep.md", "text")],
    )?;
    fs::write(wiki.root.join("keep.md"), [0xff])?;
    let mut listing = wiki.listing();
    listing
        .find_entries(&RelativePath::root(), running())
        .result?;
    fs::remove_dir_all(wiki.root.join("doomed"))?;
    let outside = wiki.root.with_file_name("outside");
    fs::rename(wiki.root.join("notes"), &outside)?;
    unix::fs::symlink(outside, wiki.root.join("notes"))?;

    let survey = counts::survey(&mut listing, running()).result?;
    let counted = counts::count(&wiki.root, survey, counts::Cache::default(), running())?;
    assert_eq!(counted.counts().len(), 2);
    assert_eq!(counted.counts().get("keep.md"), Some(&0));
    assert_eq!(counted.counts().get("_index.md"), Some(&5));

    let alias = wiki.root.with_file_name("alias");
    unix::fs::symlink(&wiki.root, &alias)?;
    let mut linked = Listing::new(alias, PatternSource::Settings(&wiki.settings), &wiki.git);
    assert!(
        counts::load_counts(&mut linked, None, running())
            .result?
            .is_empty()
    );
    assert!(!wiki.root.join(".wiki/cache").try_exists()?);
    Ok(())
}

/// Checks that a hidden linked index is refused with warm and fresh counts.
#[test_case(""; "below the depth limit")]
#[test_case("other"; "outside the rendered subtree")]
fn counting_checks_indexes_outside_the_visible_tree(scope: &str) -> TestResult {
    let wiki = wiki()?;
    support::files(&wiki.root, &[("other/_index.md", "# other\n***\n")])?;
    let index = wiki.root.join("notes/_index.md");
    let outside = wiki.root.with_file_name("outside.md");
    wiki.counts()?;
    fs::rename(&index, &outside)?;
    unix::fs::symlink(outside, index)?;

    let options = MapOptions {
        depth: Some(0),
        words: true,
        ..MapOptions::default()
    };
    let check = || {
        let error = wiki
            .map(scope, &options)
            .expect_err("a linked index must fail");
        assert_eq!(
            error.to_string(),
            "Cannot read notes/_index.md (a symlink)."
        );
    };
    check();
    fs::remove_file(wiki.root.join(CACHE))?;
    check();
    Ok(())
}

/// Checks that a folder missing its own index is unindexed even when the index links to a directory.
#[test]
fn an_unindexed_scope_has_a_single_row() -> TestResult {
    let wiki = wiki()?;
    let index = wiki.root.join("notes/_index.md");
    fs::remove_file(&index)?;
    let options = MapOptions::default();
    assert_eq!(wiki.map("notes", &options)?, "notes/ (unindexed)");
    unix::fs::symlink("..", index)?;
    assert_eq!(wiki.map("notes", &options)?, "notes/ (unindexed)");
    assert!(matches!(
        wiki.map("missing", &options),
        Err(MapError::Scope(_))
    ));
    Ok(())
}

/// Checks that a folder label cannot turn a page or parent link into a recursive descent.
#[test_case(false; "tree")]
#[test_case(true; "category pass")]
fn a_folder_label_without_a_child_is_broken(filtered: bool) -> TestResult {
    let wiki = wiki()?;
    fs::write(
        wiki.root.join("notes/_index.md"),
        "[[_index|..]]\n[[notes/live|live]]\n[[notes/live|page/]]\n[[_index|up/]]\n***\n",
    )?;
    let options = MapOptions {
        category: filtered.then(Vec::new),
        ..MapOptions::default()
    };
    assert_eq!(
        wiki.map("", &options)?,
        "notes/\n  live\n  page/ (broken)\n  up/ (broken)\nkeep"
    );
    Ok(())
}

/// Checks that a normalized link finds only listed folders and keeps the page's type and count.
#[test_case("cafe\u{301}", "café"; "composed links")]
#[test_case("café", "cafe\u{301}"; "decomposed links")]
fn unicode_aliases_follow_the_spelling_on_disk(listed: &str, target: &str) -> TestResult {
    let wiki = Wiki::new(&[
        (".wiki/settings.json", "{}"),
        ("_index.md", &format!("[[{target}/_index|manual/]]\n***\n")),
        (
            &format!("{listed}/_index.md"),
            &format!("[[{listed}/{target}|[docs] page]]\n***\n"),
        ),
        (&format!("{listed}/{listed}.md"), "one two\n"),
    ])?;
    let alternate = wiki.root.join(target);
    // Normalizing volumes already find the same folder by either name.
    if !alternate.try_exists()? {
        let outside = wiki.root.with_file_name("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("_index.md"), [0xff])?;
        unix::fs::symlink(outside, &alternate)?;
    }
    let mut options = MapOptions {
        category: Some(vec!["docs".into()]),
        markdown: Some(true),
        words: true,
        ..MapOptions::default()
    };
    assert_eq!(wiki.map("", &options)?, "manual/ (3/5)\n  [docs] page (2)");
    options.markdown = Some(false);
    assert_eq!(wiki.map("", &options)?, "");

    // A real folder with the exact spelling wins, even without an index.
    if alternate.is_symlink() {
        fs::remove_file(&alternate)?;
        fs::create_dir(alternate)?;
        assert_eq!(wiki.map("", &MapOptions::default())?, "manual/ (unindexed)");
    }
    Ok(())
}

/// Checks that a Unicode alias can reach an ASCII target only where no exact row claims it.
#[test]
fn a_unicode_alias_yields_to_a_later_exact_row() -> TestResult {
    let wiki = Wiki::new(&[
        (".wiki/settings.json", "{}"),
        (
            "_index.md",
            "[[\u{212a}|alias]]\n[[K|exact]]\n[[S\u{212a}|other]]\n***\n",
        ),
        ("K.md", "one\n"),
        ("SK.md", "two words\n"),
    ])?;
    let options = MapOptions {
        words: true,
        ..MapOptions::default()
    };
    assert_eq!(
        wiki.map("", &options)?,
        "alias (broken)\nexact (1)\nother (2)"
    );
    Ok(())
}

/// Checks that distinct paths with one composed spelling keep their counts and both add to the tree.
#[test]
fn unicode_counts_agree_after_cache_migration_and_rebuild() -> TestResult {
    let wiki = wiki()?;
    let one = wiki.root.join("notes/café.md");
    let many = wiki.root.join("notes/cafe\u{301}.md");
    fs::write(&one, "abcde")?;
    if many.try_exists()? {
        // A normalizing volume can hold only one spelling.
        return Ok(());
    }
    fs::write(&many, "a b c")?;
    for path in [one, many] {
        let page = fs::File::options().write(true).open(path)?;
        page.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(100))?;
    }
    support::files(
        &wiki.root,
        &[
            (
                "notes/_index.md",
                "[[notes/café|one]]\n[[notes/cafe\u{301}|many]]\n***\n",
            ),
            (
                CACHE,
                r#"{"notes/café.md":{"mtime":100,"size":5,"words":3}}"#,
            ),
        ],
    )?;
    let options = MapOptions {
        words: true,
        ..MapOptions::default()
    };
    let expected = "notes/ (3/10)\n  one (1)\n  many (3)\nkeep (1)";
    assert_eq!(wiki.map("", &options)?, expected);
    assert_eq!(wiki.map("", &options)?, expected);
    fs::remove_file(wiki.root.join(CACHE))?;
    assert_eq!(wiki.map("", &options)?, expected);
    Ok(())
}

/// Checks that a broken row cannot take its type from a file outside the listing.
#[test]
fn only_listed_pages_pass_the_markdown_filter() -> TestResult {
    let wiki = wiki()?;
    fs::write(wiki.root.with_file_name("outside.md"), "outside\n")?;
    fs::write(wiki.root.join("keep"), "attachment\n")?;
    fs::write(
        wiki.root.join("_index.md"),
        "[[../outside|outside]]\n[[keep|attachment]]\n[[keep.md|page]]\n***\n",
    )?;
    let mut options = MapOptions {
        markdown: Some(true),
        words: true,
        ..MapOptions::default()
    };
    assert_eq!(wiki.map("", &options)?, "page (1)");
    options.markdown = Some(false);
    assert_eq!(wiki.map("", &options)?, "outside (broken)\nattachment (0)");
    fs::remove_file(wiki.root.join("keep"))?;
    assert_eq!(wiki.map("", &options)?, "outside (broken)");
    options.markdown = Some(true);
    assert_eq!(wiki.map("", &options)?, "attachment (1)\npage (broken)");
    Ok(())
}

/// Checks that a category pass on gathered indexes observes cancellation before reading a child.
#[test]
fn cancellation_stops_the_category_pass() -> TestResult {
    let wiki = wiki()?;
    fs::write(wiki.root.join("notes/_index.md"), [0xff])?;
    let mut indexes = Indexes::new();
    let mut listing = wiki.listing();
    indexes.gather(&mut listing, "", None, running()).result?;
    let options = MapOptions {
        category: Some(Vec::new()),
        ..MapOptions::default()
    };
    let stopped = AtomicBool::new(true);
    let run = map::render(
        &mut listing,
        &mut indexes,
        "",
        &options,
        wiki.settings.map()?,
        &Counts::new(),
        Context::new(&stopped),
    );
    assert!(matches!(run.result, Err(MapError::Interrupted(_))));
    Ok(())
}

/// Checks that description limits count characters after folding whitespace and reserve room for the mark.
#[test_case(None, ": élan…"; "configured limit")]
#[test_case(Some(DescLimit::At(0)), ""; "zero")]
#[test_case(Some(DescLimit::At(1)), ": é"; "no room for a mark")]
#[test_case(Some(DescLimit::At(2)), ": é…"; "one character and a mark")]
#[test_case(Some(DescLimit::At(9)), ": élan bleu"; "exact fit")]
#[test_case(Some(DescLimit::Uncut), ": élan bleu"; "disable the configured limit")]
fn description_limits_use_the_configured_ellipsis(
    limit: Option<DescLimit>,
    suffix: &str,
) -> TestResult {
    let wiki = wiki()?;
    fs::write(
        wiki.root.join(".wiki/settings.json"),
        r#"{"map":{"ellipsis":"…","desc_limit":5,"indent":"\t"}}"#,
    )?;
    fs::write(
        wiki.root.join("notes/_index.md"),
        "[[notes/live|live]]: élan\n  bleu\n[[notes/gone|gone]]: ...\n***\n",
    )?;
    let options = MapOptions {
        desc: true,
        desc_limit: limit,
        ..MapOptions::default()
    };
    assert_eq!(
        wiki.map("", &options)?,
        format!("notes/\n\tlive{suffix}\n\tgone\nkeep")
    );
    Ok(())
}

/// Checks that a damaged or obsolete cache is repaired once and reused on a warm read.
#[test]
fn damaged_word_counts_are_recomputed() -> TestResult {
    let wiki = wiki()?;
    let expected = wiki.counts()?;
    let cache = wiki.root.join(CACHE);
    let original = fs::read(&cache)?;
    let mut entries: Value = serde_json::from_slice(&original)?;
    let bytes = i64::try_from(fs::metadata(wiki.root.join("notes/live.md"))?.len())?;
    let mut corrupt = vec![
        br#"{"notes/live.md":{"mtime":100,"size":8,"words":3}}"#.to_vec(),
        b"{".to_vec(),
        vec![0xff],
    ];
    for words in [-1, bytes + 1] {
        entries["notes/live.md"]["words"] = Value::from(words);
        corrupt.push(serde_json::to_vec(&entries)?);
    }
    for content in corrupt {
        fs::write(&cache, &content)?;
        assert_eq!(wiki.counts()?, expected, "{content:?}");
        assert_eq!(fs::read(&cache)?, original);
    }

    let repaired = fs::File::open(&cache)?;
    assert_eq!(wiki.counts()?, expected);
    assert_eq!(fs::metadata(cache)?.ino(), repaired.metadata()?.ino());
    Ok(())
}

/// Checks that a failed or interrupted save leaves the previous cache and no temporary files.
#[test]
fn a_failed_save_never_leaves_partial_counts() -> TestResult {
    let wiki = wiki()?;
    wiki.counts()?;
    let cache = wiki.root.join(".wiki/cache");
    let entries = fs::read_dir(&cache)?.count();
    let original = fs::read(wiki.root.join(CACHE))?;
    fs::write(wiki.root.join("keep.md"), "new text\n")?;
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o555))?;
    if access(&cache, Access::WRITE_OK).is_err() {
        let read = wiki.counts();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o755))?;
        assert_eq!(read?.get("keep.md"), Some(&2));
        assert_eq!(fs::read(wiki.root.join(CACHE))?, original);
    }

    let survey = counts::survey(&mut wiki.listing(), running()).result?;
    let counted = counts::count(
        &wiki.root,
        survey,
        counts::read_cache(&wiki.root),
        running(),
    )?;
    let stopped = AtomicBool::new(true);
    let context = Context::new(&stopped);
    assert!(counts::store(&wiki.root, &counted, context).is_err());
    assert_eq!(fs::read(wiki.root.join(CACHE))?, original);
    assert_eq!(fs::read_dir(&cache)?.count(), entries);

    // Cancellation at the earlier survey stage must also reach the map caller.
    let options = MapOptions {
        words: true,
        ..MapOptions::default()
    };
    let interrupted = map::map(&mut wiki.listing(), &wiki.settings, "", &options, context);
    assert!(matches!(interrupted.result, Err(MapError::Interrupted(_))));
    Ok(())
}

/// Checks that an unreadable folder fails at listing, but a page read fails only when counted.
#[test_case("notes", 0o311, false; "listing")]
#[test_case("notes", 0o311, true; "count survey")]
#[test_case("notes/_index.md", 0, false; "index")]
#[test_case("notes/live.md", 0, true; "page count")]
fn unreadable_entries_are_not_empty_subtrees(path: &str, mode: u32, words: bool) -> TestResult {
    let wiki = wiki()?;
    let blocked = wiki.root.join(path);
    fs::set_permissions(&blocked, fs::Permissions::from_mode(mode))?;
    if access(&blocked, Access::READ_OK).is_ok() {
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o755))?;
        return Ok(());
    }
    let options = MapOptions {
        words,
        ..MapOptions::default()
    };
    let error = wiki.map("", &options);
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o755))?;
    let error = error.expect_err("the unreadable entry must be reported");
    match (path, words) {
        ("notes", false) => assert!(matches!(error, MapError::Walk(_)), "{error:?}"),
        ("notes", true) => assert!(
            matches!(error, MapError::Counts(CountsError::Walk(_))),
            "{error:?}"
        ),
        (_, true) => assert!(
            matches!(error, MapError::Counts(CountsError::Read(_))),
            "{error:?}"
        ),
        (_, false) => assert!(matches!(error, MapError::Read(_)), "{error:?}"),
    }
    Ok(())
}
