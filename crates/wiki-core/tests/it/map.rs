//! Index resolution, changes during a map, and the word count cache.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use std::time::SystemTime;

use rustix::fs::Access;
use rustix::fs::access;
use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::counts;
use wiki_core::counts::Counts;
use wiki_core::counts::CountsError;
use wiki_core::counts::Survey;
use wiki_core::counts::Surveyed;
use wiki_core::git::Git;
use wiki_core::map;
use wiki_core::map::DescLimit;
use wiki_core::map::Indexes;
use wiki_core::map::MapError;
use wiki_core::map::MapOptions;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;
use crate::support::running;

const CACHE: &str = ".wiki/cache/word_counts.v2.json";

/// A temporary wiki with one root page and two pages below a folder.
struct Wiki {
    _guard: TempDir,
    root: PathBuf,
    settings: Settings,
    git: Git,
}

impl Wiki {
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("wiki");
        support::files(
            &root,
            &[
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
            ],
        )?;
        let settings = Settings::new(root.clone(), Vec::new());
        Ok(Self {
            _guard: guard,
            root,
            settings,
            git: support::git(),
        })
    }

    fn listing(&self) -> Listing<'_> {
        Listing::new(
            self.root.clone(),
            PatternSource::Settings(&self.settings),
            &self.git,
        )
    }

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
    let wiki = Wiki::new()?;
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
    let wiki = Wiki::new()?;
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
    let wiki = Wiki::new()?;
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

/// Checks that a linked index is refused even when its original count is fresh and the row is hidden.
#[test_case("", false, false; "render")]
#[test_case("notes", false, false; "scope")]
#[test_case("", false, true; "category pass")]
#[test_case("", true, false; "below the depth limit")]
#[test_case("other", true, false; "outside the rendered subtree")]
fn neither_filters_nor_fresh_counts_bypass_index_link_checks(
    scope: &str,
    words: bool,
    filtered: bool,
) -> TestResult {
    let wiki = Wiki::new()?;
    support::files(&wiki.root, &[("other/_index.md", "# other\n***\n")])?;
    let index = wiki.root.join("notes/_index.md");
    let outside = wiki.root.with_file_name("outside.md");
    if words {
        wiki.counts()?;
        fs::rename(&index, &outside)?;
    } else {
        fs::remove_file(&index)?;
        fs::write(&outside, [0xff])?;
    }
    unix::fs::symlink(outside, index)?;
    let options = MapOptions {
        depth: words.then_some(0),
        category: filtered.then(Vec::new),
        words,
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
    if words {
        fs::remove_file(wiki.root.join(CACHE))?;
        check();
    }
    Ok(())
}

/// Checks that a folder missing its own index is unindexed even when the index links to a directory.
#[test]
fn an_unindexed_scope_has_a_single_row() -> TestResult {
    let wiki = Wiki::new()?;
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
    let wiki = Wiki::new()?;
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

/// Checks that a normalized label resolves only to a listed folder, preferring an exact spelling.
#[test_case("cafe\u{301}", "café"; "composed row")]
#[test_case("café", "cafe\u{301}"; "decomposed row")]
fn a_unicode_alias_cannot_enter_an_unlisted_folder(listed: &str, target: &str) -> TestResult {
    let wiki = Wiki::new()?;
    fs::rename(wiki.root.join("notes"), wiki.root.join(listed))?;
    fs::write(
        wiki.root.join("_index.md"),
        format!("[[{target}/_index|manual/]]\n***\n"),
    )?;
    fs::write(
        wiki.root.join(listed).join("_index.md"),
        format!("[[{listed}/live|live]]\n***\n"),
    )?;
    let alternate = wiki.root.join(target);
    // Normalizing volumes already find the same folder by either name.
    if !alternate.try_exists()? {
        let outside = wiki.root.with_file_name("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("_index.md"), [0xff])?;
        unix::fs::symlink(outside, &alternate)?;
    }
    let options = MapOptions {
        category: Some(Vec::new()),
        ..MapOptions::default()
    };
    assert_eq!(wiki.map("", &options)?, "manual/\n  live");
    if alternate.is_symlink() {
        fs::remove_file(&alternate)?;
        fs::create_dir(alternate)?;
        assert_eq!(wiki.map("", &options)?, "manual/ (unindexed)");
    }
    Ok(())
}

/// Checks that a page reached by either spelling still contributes its count and category.
#[test_case("cafe\u{301}", "café"; "composed row")]
#[test_case("café", "cafe\u{301}"; "decomposed row")]
fn a_unicode_page_alias_keeps_its_type_and_count(listed: &str, target: &str) -> TestResult {
    let wiki = Wiki::new()?;
    fs::write(wiki.root.join(format!("notes/{listed}.md")), "one two\n")?;
    fs::write(
        wiki.root.join("notes/_index.md"),
        format!("[[notes/{target}|[docs] page]]\n***\n"),
    )?;
    let mut options = MapOptions {
        category: Some(vec!["docs".into()]),
        markdown: Some(true),
        words: true,
        ..MapOptions::default()
    };
    assert_eq!(wiki.map("", &options)?, "notes/ (3/8)\n  [docs] page (2)");
    options.markdown = Some(false);
    assert_eq!(wiki.map("", &options)?, "");
    Ok(())
}

/// Checks that a Unicode alias can reach an ASCII target only where no exact row claims it.
#[test]
fn a_unicode_alias_yields_to_a_later_exact_row() -> TestResult {
    let wiki = Wiki::new()?;
    fs::write(wiki.root.join("K.md"), "one\n")?;
    fs::write(wiki.root.join("SK.md"), "two words\n")?;
    fs::write(
        wiki.root.join("_index.md"),
        "[[\u{212a}|alias]]\n[[K|exact]]\n[[S\u{212a}|other]]\n***\n",
    )?;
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
    let wiki = Wiki::new()?;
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
    let wiki = Wiki::new()?;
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
    let wiki = Wiki::new()?;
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
    let wiki = Wiki::new()?;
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

/// Checks that stale or impossible counts are recounted while fresh numeric equivalents are kept.
#[test_case("100", "8.0", "3", 3; "integer time and integral float size")]
#[test_case("100.0", "8", "8", 8; "count at byte bound")]
#[test_case("99.0", "8", "3", 2; "stale time")]
#[test_case("100.0", "7", "3", 2; "stale size")]
#[test_case("null", "8", "3", 2; "missing timestamp")]
#[test_case("false", "8", "3", 2; "boolean timestamp")]
#[test_case("100.0", "true", "3", 2; "boolean size")]
#[test_case("100.0", r#""8""#, "3", 2; "quoted size")]
#[test_case("100.0", "8.5", "3", 2; "fractional size")]
#[test_case("100.0", "8", "true", 2; "boolean count")]
#[test_case("100.0", "8", "-1", 2; "negative count")]
#[test_case("100.0", "8", "9", 2; "more words than bytes")]
#[test_case("100.0", "8", "18446744073709551616", 2; "integer overflow")]
#[test_case("100.0", "8", "03", 2; "invalid leading zero")]
fn only_plausible_counts_with_matching_signatures_are_reused(
    mtime: &str,
    size: &str,
    words: &str,
    expected: u64,
) -> TestResult {
    let wiki = Wiki::new()?;
    let page = fs::File::options()
        .write(true)
        .open(wiki.root.join("notes/live.md"))?;
    page.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(100))?;
    let cache = format!(
        "{{\n  \"notes/live.md\": {{\n    \"mtime\": {mtime},\n    \"size\": {size},\n    \"words\": {words}\n  }}\n}}\n"
    );
    support::files(&wiki.root, &[(CACHE, &cache)])?;
    assert_eq!(wiki.counts()?.get("notes/live.md"), Some(&expected));
    Ok(())
}

/// Checks that an invalid document invalidates even an otherwise plausible entry.
#[test]
fn malformed_cache_documents_are_discarded_in_full() -> TestResult {
    let wiki = Wiki::new()?;
    let page = fs::File::options()
        .write(true)
        .open(wiki.root.join("notes/live.md"))?;
    page.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(100))?;
    let fresh = r#""notes/live.md":{"mtime":100,"size":8,"words":3}"#;
    for suffix in [
        String::new(),
        r#""\ud800":1"#.to_owned(),
        format!("\"x\":{}", "9".repeat(4_301)),
        format!("\"x\":{}{}", "[".repeat(513), "]".repeat(513)),
    ] {
        let cache = format!("{{{fresh},{suffix}}}");
        support::files(&wiki.root, &[(CACHE, &cache)])?;
        assert_eq!(wiki.counts()?.get("notes/live.md"), Some(&2), "{suffix}");
    }
    fs::write(wiki.root.join(CACHE), [0xff])?;
    assert_eq!(wiki.counts()?.get("notes/live.md"), Some(&2));
    Ok(())
}

/// Checks that recounting one spelling preserves a distinct fresh entry and its extra fields.
#[test]
fn a_fresh_unicode_entry_survives_a_cache_rewrite() -> TestResult {
    let wiki = Wiki::new()?;
    support::files(
        &wiki.root,
        &[
            ("cafe\u{301}.md", "one two three\n"),
            (
                CACHE,
                r#"{"café.md":{"mtime":200,"size":11,"words":2,"extra":"keep"}}"#,
            ),
        ],
    )?;
    // Supply both spellings even on filesystems that normalize their names.
    let survey = || -> TestResult<Survey> {
        let files = vec![
            Surveyed {
                path: RelativePath::new("cafe\u{301}.md")?,
                mtime: 100.0,
                size: 14,
            },
            Surveyed {
                path: RelativePath::new("café.md")?,
                mtime: 200.0,
                size: 11,
            },
        ];
        Ok(Survey {
            files,
            stopped: None,
        })
    };
    for _ in 0..2 {
        let counted = counts::count(
            &wiki.root,
            survey()?,
            counts::read_cache(&wiki.root),
            running(),
        )?;
        assert_eq!(counted.counts().get("café.md"), Some(&2));
        assert_eq!(counted.counts().get("cafe\u{301}.md"), Some(&3));
        counts::store(&wiki.root, &counted, running())?;
    }
    assert!(fs::read_to_string(wiki.root.join(CACHE))?.contains("keep"));
    Ok(())
}

/// Checks that a failed or interrupted save leaves the previous cache and no temporary files.
#[test]
fn a_failed_save_never_leaves_partial_counts() -> TestResult {
    let wiki = Wiki::new()?;
    wiki.counts()?;
    let cache = wiki.root.join(".wiki/cache");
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
    let options = MapOptions {
        words: true,
        ..MapOptions::default()
    };
    let interrupted = map::map(&mut wiki.listing(), &wiki.settings, "", &options, context);
    assert!(matches!(interrupted.result, Err(MapError::Interrupted(_))));
    assert_eq!(fs::read(wiki.root.join(CACHE))?, original);
    assert_eq!(fs::read_dir(&cache)?.count(), 2);
    Ok(())
}

/// Checks that an unreadable folder fails at listing, but a page read fails only when counted.
#[test_case("notes", 0o311, false; "listing")]
#[test_case("notes", 0o311, true; "count survey")]
#[test_case("notes/_index.md", 0, false; "index")]
#[test_case("notes/live.md", 0, true; "page count")]
fn unreadable_entries_are_not_empty_subtrees(path: &str, mode: u32, words: bool) -> TestResult {
    let wiki = Wiki::new()?;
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
