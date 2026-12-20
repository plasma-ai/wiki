//! Tests for `map` and the counts it reads: v1's tests that change the tree
//! in the middle of a run, under v1's names less `test_`, through the stages
//! a run is made of; the filters, the cut of a description and the failures
//! a run meets, each with v1's answer on the same tree; a write of the
//! counts that fails or is asked to stop; which entries of the cache are
//! fresh, as Python compares their numbers; what a survey passes by; and
//! rows that lead back above themselves.

use std::ffi::OsString;
use std::fs;
use std::fs::File;
use std::fs::FileTimes;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use std::time::SystemTime;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::counts;
use wiki_core::counts::Counts;
use wiki_core::counts::CountsError;
use wiki_core::git::Git;
use wiki_core::map;
use wiki_core::map::DescLimit;
use wiki_core::map::Indexes;
use wiki_core::map::MapError;
use wiki_core::map::MapOptions;
use wiki_core::notice::Notice;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;

/// The flag of a run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The mtime of a page whose cache entry a test writes: a whole second.
const MTIME: u64 = 1_700_000_000;

/// The levels of arrays a damaged cache nests, past the depth either
/// reader reads.
const NESTING: usize = 100_000;

/// The root index of the wiki of the filters: a folder with a category, a
/// folder with none, a folder with no index, a broken row and a page.
const FILTERED_ROOT: &str = "---\nname: w\n---\n\n# w\n\n[[core/_index|[store] core/]]: The core section.\n\n[[notes/_index|notes/]]: The notes section.\n\n[[loose/_index|loose/]]: Loose files.\n\n[[gone|[docs] gone]]: A page that is gone.\n\n[[readme|[docs] readme]]: Read me first.\n\n***\n";

/// The index of `core` in the wiki of the filters: a page, and a file that
/// is no page, with a category.
const FILTERED_CORE: &str = "---\nname: core\n---\n\n# core\n\n[[_index|..]]\n\n[[core/design|design]]: The design page.\n\n[[core/data.csv|[store] data.csv]]: The data.\n\n***\n";

/// The index of `notes` in the wiki of the filters: a page with a category,
/// one with none, and a folder whose page has another category.
const FILTERED_NOTES: &str = "---\nname: notes\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/alpha|[store] alpha]]: The alpha page.\n\n[[notes/beta|beta]]: The beta page.\n\n[[notes/deep/_index|deep/]]: The deep section.\n\n***\n";

/// The index of `notes/deep` in the wiki of the filters.
const FILTERED_DEEP: &str = "---\nname: deep\n---\n\n# deep\n\n[[notes/_index|..]]\n\n[[notes/deep/gamma|[docs] gamma]]: The gamma page.\n\n***\n";

/// A temporary folder that holds a test's wiki at `w`.
struct Sandbox {
    _guard: TempDir,
    /// The wiki's root, resolved.
    root: PathBuf,
    /// How a run runs git.
    git: Git,
}

impl Sandbox {
    /// Makes a sandbox whose wiki holds a folder for each of `folders`, each
    /// with an index that links its pages, and a root index that links each
    /// folder: v1's `_make_wiki` of `tests/test_core/test_map.py`.
    fn new(folders: &[(&str, &[&str])]) -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("w");
        fs::create_dir_all(root.join(".wiki"))?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        let mut rows = Vec::new();
        for (folder, pages) in folders {
            rows.push(format!(
                "[[{folder}/_index|{folder}/]]: The {folder} section."
            ));
            let mut links = vec!["[[_index|..]]".to_owned()];
            fs::create_dir_all(root.join(folder))?;
            for page in *pages {
                links.push(format!("[[{folder}/{page}|{page}]]: The {page} page."));
                fs::write(
                    root.join(format!("{folder}/{page}.md")),
                    format!("---\nname: {page}\n---\n\n# {page}\n\nSome words of {page}.\n"),
                )?;
            }
            fs::write(
                root.join(format!("{folder}/_index.md")),
                index(folder, &links),
            )?;
        }
        fs::write(root.join("_index.md"), index("w", &rows))?;
        let git = support::git();
        Ok(Self {
            _guard: guard,
            root,
            git,
        })
    }

    /// Makes a sandbox whose wiki holds `files`, each a path below the root
    /// and its text, and no other file but its settings.
    fn with_files(files: &[(&str, &str)]) -> TestResult<Self> {
        let sandbox = Self::new(&[])?;
        fs::remove_file(sandbox.path("_index.md"))?;
        for (name, text) in files {
            let path = sandbox.path(name);
            fs::create_dir_all(path.parent().unwrap_or(&sandbox.root))?;
            fs::write(path, text)?;
        }
        Ok(sandbox)
    }

    /// Returns the path of `relative` below the root.
    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Maps the wiki whole under `options`.
    fn map(&self, options: &MapOptions, context: Context<'_>) -> Run<map::Map, MapError> {
        self.map_scope("", options, context)
    }

    /// Maps the folder the name `scope` names under `options`.
    fn map_scope(
        &self,
        scope: &str,
        options: &MapOptions,
        context: Context<'_>,
    ) -> Run<map::Map, MapError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        map::map(&mut listing, &settings, scope, options, context)
    }

    /// Returns a listing of the wiki, which keeps each folder as it first
    /// lists it.
    fn listing<'s>(&'s self, settings: &'s Settings) -> Listing<'s> {
        Listing::new(
            self.root.clone(),
            PatternSource::Settings(settings),
            &self.git,
        )
    }

    /// Draws the tree from `indexes` under `options`, with `counts`, as the
    /// last stage of a run.
    fn render(
        &self,
        indexes: &mut Indexes,
        options: &MapOptions,
        counts: &Counts,
    ) -> TestResult<Run<map::Map, MapError>> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        let policy = settings.map()?;
        Ok(map::render(
            &mut listing,
            indexes,
            "",
            options,
            policy,
            counts,
            support::running(),
        ))
    }

    /// Reads the index of the root alone, as the first level of a run.
    fn gather_root(&self, indexes: &mut Indexes) -> TestResult {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        indexes
            .gather(&mut listing, "", Some(0), support::running())
            .result?;
        Ok(())
    }

    /// Returns the names in the cache folder, sorted.
    fn cached(&self) -> TestResult<Vec<String>> {
        let mut names = fs::read_dir(self.path(counts::CACHE))?
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect::<Result<Vec<_>, _>>()?;
        names.sort();
        Ok(names)
    }
}

/// Returns the options of a plain `map`: descriptions and words shown.
fn plain() -> MapOptions {
    MapOptions {
        desc: true,
        words: true,
        ..MapOptions::default()
    }
}

/// Returns an index named `name` whose rows are `rows`.
fn index(name: &str, rows: &[String]) -> String {
    format!(
        "---\nname: {name}\n---\n\n# {name}\n\n{}\n\n***\n",
        rows.join("\n\n")
    )
}

/// Appends words to the page `path`, so its cached count is stale.
fn stale(path: &Path) -> TestResult {
    let text = fs::read(path)?;
    fs::write(
        path,
        [text.as_slice(), b"\nMore words for the count.\n"].concat(),
    )?;
    Ok(())
}

/// Checks that a page deleted between the survey that finds it and the read
/// that counts it drops out of the counts, and that the tree still shows
/// the other pages with their counts, as v1's
/// `test_map_survives_page_deleted_mid_count` holds.
#[test]
fn map_survives_page_deleted_mid_count() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design", "doomed"])])?;
    sandbox.map(&plain(), support::running()).result?;
    stale(&sandbox.path("core/doomed.md"))?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &sandbox.git,
    );
    let context = support::running();

    let cache = counts::read_cache(&sandbox.root);
    let survey = counts::survey(&mut listing, context).result?;
    fs::remove_file(sandbox.path("core/doomed.md"))?;
    let counted = counts::count(&sandbox.root, survey, cache, context)?;
    assert!(!counted.counts().contains_key("core/doomed.md"));
    assert_eq!(counted.counts().get("core/design.md"), Some(&6));
    let rendered = sandbox.render(&mut Indexes::new(), &plain(), counted.counts())?;
    assert_eq!(
        rendered.result?.text,
        "core/ (12/18): The core section.\n  design (6): The design page.\n  doomed (broken): The doomed page."
    );
    Ok(())
}

/// A map must refuse a linked index before decoding the file it points to,
/// even when it skips the walk that counts words.
#[test]
fn map_refuses_a_linked_index() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;
    let index = sandbox.path("core/_index.md");
    fs::remove_file(&index)?;
    fs::write(sandbox.path("../outside.md"), [0xff])?;
    unix::fs::symlink("../../outside.md", index)?;

    for (scope, words, filtered) in [
        ("", true, false),
        ("", false, false),
        ("", false, true),
        ("core", false, false),
    ] {
        let options = MapOptions {
            words,
            category: filtered.then(Vec::new),
            ..plain()
        };
        let mapped = sandbox.map_scope(scope, &options, support::running());
        let error = mapped.result.expect_err("map should refuse the link");
        assert_eq!(error.to_string(), "Cannot read core/_index.md (a symlink).");
    }
    Ok(())
}

/// Checks that the counts walk refuses a linked index whose count is fresh,
/// even where the render never reads it.
#[test_case("", Some(0); "below the depth limit")]
#[test_case("notes", None; "outside the scope")]
fn map_refuses_a_linked_index_outside_the_render(scope: &str, depth: Option<u64>) -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"]), ("notes", &["draft"])])?;
    let options = MapOptions { depth, ..plain() };
    sandbox.map(&plain(), support::running()).result?;
    // Keep the exact file whose size and mtime the cache holds.
    let index = sandbox.path("core/_index.md");
    fs::rename(&index, sandbox.path("../outside.md"))?;
    unix::fs::symlink("../../outside.md", index)?;

    for cached in [true, false] {
        if !cached {
            fs::remove_file(sandbox.path(counts::CACHE).join(counts::COUNTS))?;
        }
        let mapped = sandbox.map_scope(scope, &options, support::running());
        let error = mapped.result.expect_err("map should refuse the link");
        assert_eq!(error.to_string(), "Cannot read core/_index.md (a symlink).");
    }
    Ok(())
}

/// Checks that an index deleted after its parent's rows judged it there and
/// before its own read draws its folder with no lines below it, and the
/// rest of the tree as before, as v1's
/// `test_map_survives_index_deleted_mid_render` holds.
#[test]
fn map_survives_index_deleted_mid_render() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"]), ("doomed", &["gone"])])?;
    let mut indexes = Indexes::new();
    sandbox.gather_root(&mut indexes)?;
    fs::remove_file(sandbox.path("doomed/_index.md"))?;

    let options = MapOptions {
        words: false,
        ..plain()
    };
    let Run { result, notices } = sandbox.render(&mut indexes, &options, &Counts::new())?;
    assert_eq!(
        result?.text,
        "core/: The core section.\n  design: The design page.\ndoomed/: The doomed section."
    );
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that a folder deleted after the probe that finds its index and
/// before its own listing has no delimiter to miss, and draws its row with
/// no lines below it, as v1's `test_map_survives_folder_deleted_mid_probe`
/// holds.
#[test]
fn map_survives_folder_deleted_mid_probe() -> TestResult {
    let sandbox = Sandbox::new(&[("doomed", &["gone"]), ("notes", &["alpha"])])?;
    let mut indexes = Indexes::new();
    sandbox.gather_root(&mut indexes)?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let mut listing = sandbox.listing(&settings);
    let context = support::running();
    let doomed = ["doomed".to_owned()];
    let probed = Indexes::probe(&listing, &doomed, context)?;
    assert_eq!(probed, [true]);
    fs::remove_dir_all(sandbox.path("doomed"))?;
    indexes
        .read_probed(&mut listing, &doomed, &probed, context)
        .result?;

    let options = MapOptions {
        words: false,
        ..plain()
    };
    let Run { result, notices } = sandbox.render(&mut indexes, &options, &Counts::new())?;
    assert_eq!(
        result?.text,
        "doomed/: The doomed section.\nnotes/: The notes section.\n  alpha: The alpha page."
    );
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that a write of the counts that fails, where the cache's file is
/// a folder that holds a file or the cache's folder is a file, or that the
/// run is asked to stop, leaves no temporary file and the cache as it was;
/// and that the tree of a failed write still shows the counts.
#[test]
fn a_write_of_the_counts_that_fails_or_stops_leaves_no_temp_file() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;
    let blocked = sandbox.path(counts::CACHE).join(counts::COUNTS);
    fs::create_dir_all(&blocked)?;
    fs::write(blocked.join("kept"), "")?;

    let mapped = sandbox.map(&plain(), support::running()).result?;
    assert!(mapped.text.contains("design (6)"), "{}", mapped.text);
    assert_eq!(sandbox.cached()?, [".gitignore", counts::COUNTS]);
    assert!(blocked.join("kept").exists());
    fs::remove_dir_all(sandbox.path(counts::CACHE))?;
    fs::write(sandbox.path(counts::CACHE), "kept\n")?;
    let mapped = sandbox.map(&plain(), support::running()).result?;
    assert!(mapped.text.contains("design (6)"), "{}", mapped.text);
    assert_eq!(fs::read(sandbox.path(counts::CACHE))?, b"kept\n");

    fs::remove_file(sandbox.path(counts::CACHE))?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &sandbox.git,
    );
    let context = support::running();
    let cache = counts::read_cache(&sandbox.root);
    let survey = counts::survey(&mut listing, context).result?;
    let counted = counts::count(&sandbox.root, survey, cache, context)?;
    let stored = counts::store(&sandbox.root, &counted, Context::new(&STOPPED));
    assert!(stored.is_err());
    assert!(sandbox.cached()?.is_empty(), "{:?}", sandbox.cached()?);
    Ok(())
}

/// Checks that a run asked to stop ends with the interrupt and writes no
/// cache, and that a read of the indexes asked to stop ends with it too.
#[test]
fn a_run_asked_to_stop_ends_the_map() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;

    let mapped = sandbox.map(&plain(), Context::new(&STOPPED)).result;
    assert!(
        matches!(mapped, Err(MapError::Interrupted(_))),
        "{mapped:?}"
    );
    assert!(!sandbox.path(counts::CACHE).exists());
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let read = Indexes::new()
        .read_probed(
            &mut sandbox.listing(&settings),
            &[String::new()],
            &[true],
            Context::new(&STOPPED),
        )
        .result;
    assert!(read.is_err());
    Ok(())
}

/// Two paths with one NFC key can occur only on some file systems. Supply
/// the survey directly so every host checks that the last file wins, even
/// when it was fresh and an earlier file with its key had to be read again.
#[test_case(""; "a cache written by the tool")]
#[test_case("    \"extra\": [\n      true\n    ],\n"; "a fresh entry with extra fields")]
fn a_cache_rewrite_keeps_the_last_file_with_each_key(extra: &str) -> TestResult {
    let sandbox = Sandbox::with_files(&[("cafe\u{301}.md", "one two three\n"), ("z.md", "one\n")])?;
    let path = sandbox.path(counts::CACHE).join(counts::COUNTS);
    fs::create_dir_all(sandbox.path(counts::CACHE))?;
    let fresh = format!(
        "  \"caf\\u00e9.md\": {{\n{extra}    \"mtime\": 200.0,\n    \"size\": 11,\n    \"words\": 2\n  }}"
    );
    fs::write(&path, format!("{{\n{fresh}\n}}\n"))?;
    let survey = counts::Survey {
        files: vec![
            counts::Surveyed {
                path: RelativePath::new("cafe\u{301}.md")?,
                key: "café.md".to_owned(),
                mtime: 100.0,
                size: 14,
            },
            counts::Surveyed {
                path: RelativePath::new("café.md")?,
                key: "café.md".to_owned(),
                mtime: 200.0,
                size: 11,
            },
            counts::Surveyed {
                path: RelativePath::new("z.md")?,
                key: "z.md".to_owned(),
                mtime: 300.0,
                size: 4,
            },
        ],
        stopped: None,
    };
    let context = support::running();
    let cache = counts::read_cache(&sandbox.root);
    let counted = counts::count(&sandbox.root, survey, cache, context)?;
    assert_eq!(counted.counts().get("café.md"), Some(&2));
    counts::store(&sandbox.root, &counted, context)?;
    let added = "  \"z.md\": {\n    \"mtime\": 300.0,\n    \"size\": 4,\n    \"words\": 1\n  }";
    assert_eq!(
        fs::read(path)?,
        format!("{{\n{fresh},\n{added}\n}}\n").as_bytes()
    );
    Ok(())
}

/// Checks which entries of the cache are fresh, as Python compares their
/// numbers with the file's: an integer mtime and a float size among them,
/// and a count as large as the file. A `bool` or a value of another type,
/// a size with a fraction, a count no file's body can hold, and a cache
/// that is damaged, one holding an integer past Python's digit limit
/// among them, are counted again with no failure: the cache only saves
/// work.
#[test_case(r#"{"core/design.md": {"mtime": MTIME, "size": SIZE.0, "words": 5}}"#, "5"; "an integer mtime and a float size")]
#[test_case(r#"{"core/design.md": {"mtime": MTIME.0, "size": SIZE, "words": SIZE}}"#, "SIZE"; "a count as large as the file")]
#[test_case(
    "{\n  \"core/design.md\": {\n    \"mtime\": MTIME.0,\n    \"size\": SIZE,\n    \"words\": true\n  }\n}\n",
    "6"; "a count that is a bool"
)]
#[test_case(r#"{"core/design.md": null}"#, "6"; "a null entry")]
#[test_case(r#"{"core/design.md": {"mtime": true, "size": SIZE, "words": 5}}"#, "6"; "an mtime that is a bool")]
#[test_case(r#"{"core/design.md": {"mtime": "MTIME", "size": SIZE, "words": 5}}"#, "6"; "an mtime that is a string")]
#[test_case(r#"{"core/design.md": {"mtime": MTIME, "size": true, "words": 5}}"#, "6"; "a size that is a bool")]
#[test_case(r#"{"core/design.md": {"mtime": MTIME, "size": null, "words": 5}}"#, "6"; "a size that is null")]
#[test_case(r#"{"core/design.md": {"mtime": MTIME, "size": SIZE.5, "words": 5}}"#, "6"; "a size with a fraction")]
#[test_case(r#"{"core/design.md": {"mtime": MTIME, "size": SIZE, "words": -1}}"#, "6"; "a count below 0")]
#[test_case(r#"{"core/design.md": {"mtime": MTIME, "size": SIZE, "words": PAST}}"#, "6"; "a count past the size of the file")]
#[test_case(r#"{"core/design.md": {"mtime": MTIME, "size": SIZE, "words": 18446744073709551616}}"#, "6"; "a count past 64 bits")]
#[test_case(r#"{"\ud800": 1, "core/design.md": {"mtime": MTIME, "size": SIZE, "words": 5}}"#, "6"; "a key with a lone surrogate")]
#[test_case(r#"{"core/design.md": DEEP}"#, "6"; "a cache nested past the reader")]
#[test_case(r#"{"x": MANY, "core/design.md": {"mtime": MTIME, "size": SIZE, "words": 5}}"#, "6"; "a cache with an integer past the digit limit")]
#[test_case("{", "6"; "a cache that is no JSON")]
#[test_case("[]", "6"; "a cache that is no mapping")]
#[test_case("{\"core/design.md\": <ff>}", "6"; "a cache that is not UTF-8")]
#[test_case(
    "{\n  \"core/design.md\": {\n    \"mtime\": MTIME.0,\n    \"size\": SIZE,\n    \"words\": 05\n  }\n}\n",
    "6"; "a leading zero in an otherwise well-formed entry"
)]
#[test_case(
    "{\n  \"core/design.md\": {\n    \"mtime\": MTIME.0,\n    \"size\": SIZE,\n    \"words\": 5\n  },\n}\n",
    "6"; "a trailing comma after a fresh entry"
)]
fn a_cached_count_is_shown_where_its_entry_is_fresh(cache: &str, words: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;
    let page = sandbox.path("core/design.md");
    File::options().write(true).open(&page)?.set_times(
        FileTimes::new().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(MTIME)),
    )?;
    let size = fs::metadata(&page)?.len();
    let filled = |text: &str| {
        text.replace("MTIME", &MTIME.to_string())
            .replace("PAST", &(size + 1).to_string())
            .replace("SIZE", &size.to_string())
            .replace("DEEP", &("[".repeat(NESTING) + &"]".repeat(NESTING)))
            .replace("MANY", &"9".repeat(5_000))
    };
    // A NUL stands in for the byte that is not UTF-8 until the text is bytes.
    let bytes: Vec<u8> = filled(cache)
        .replace("<ff>", "\0")
        .bytes()
        .map(|byte| if byte == 0 { 0xff } else { byte })
        .collect();
    fs::create_dir_all(sandbox.path(counts::CACHE))?;
    fs::write(sandbox.path(counts::CACHE).join(counts::COUNTS), bytes)?;

    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let counts =
        counts::load_counts(&mut sandbox.listing(&settings), None, support::running()).result?;
    assert_eq!(
        counts.get("core/design.md").copied(),
        Some(filled(words).parse()?)
    );
    Ok(())
}

/// A folder label on a page or parent index is broken. Neither the render
/// nor the category pass can use it to enter the same folder again.
#[test]
fn map_rejects_folder_labels_on_page_and_parent() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;
    let rows = [
        "[[_index|..]]".to_owned(),
        "[[core/design|design]]".to_owned(),
        "[[core/design|page/]]".to_owned(),
        "[[_index|up/]]".to_owned(),
    ];
    fs::write(sandbox.path("core/_index.md"), index("core", &rows))?;

    for category in [None, Some(Vec::new())] {
        let options = MapOptions {
            category,
            ..MapOptions::default()
        };
        let mapped = sandbox.map(&options, support::running()).result?;
        assert_eq!(
            mapped.text,
            "core/\n  design\n  page/ (broken)\n  up/ (broken)"
        );
    }
    Ok(())
}

/// A link spelling that normalizes to a listed child still opens that
/// child, even if the spelling in the row names a symlink on disk.
#[test_case("cafe\u{301}", "café" ; "a composed row")]
#[test_case("café", "cafe\u{301}" ; "a decomposed row")]
fn map_follows_listed_folder_spelling(listed: &str, target: &str) -> TestResult {
    let sandbox = Sandbox::new(&[(listed, &["design"])])?;
    let row = format!("[[{target}/_index|manual/]]");
    fs::write(sandbox.path("_index.md"), index("w", &[row]))?;
    let alternate = sandbox.path(target);
    // A normalizing volume already finds the listed folder by either name.
    if !alternate.try_exists()? {
        fs::create_dir(sandbox.path("../outside"))?;
        fs::write(sandbox.path("../outside/_index.md"), [0xff])?;
        unix::fs::symlink("../outside", &alternate)?;
    }

    let options = MapOptions {
        category: Some(Vec::new()),
        ..MapOptions::default()
    };
    let mapped = sandbox.map(&options, support::running()).result?;
    assert_eq!(mapped.text, "manual/\n  design");

    // On a volume that can hold both folders the exact spelling wins.
    if alternate.is_symlink() {
        fs::remove_file(&alternate)?;
        fs::create_dir(&alternate)?;
        let mapped = sandbox.map(&options, support::running()).result?;
        assert_eq!(mapped.text, "manual/ (unindexed)");
    }
    Ok(())
}

/// Checks that an index with no delimiter is reported once for each time
/// the tree reaches it, the scope's last, and that a folder that holds
/// nothing to link reports none.
#[test]
fn an_index_with_no_delimiter_is_reported_where_it_holds_entries() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"]), ("empty", &[])])?;
    for index in ["_index.md", "core/_index.md", "empty/_index.md"] {
        let text = fs::read(sandbox.path(index))?;
        let cut: Vec<u8> = text.strip_suffix(b"***\n").unwrap_or(&text).to_vec();
        fs::write(sandbox.path(index), cut)?;
    }
    let options = MapOptions {
        words: false,
        ..plain()
    };

    let Run { result, notices } = sandbox.map(&options, support::running());
    assert!(result?.markerless);
    let paths: Vec<String> = notices
        .iter()
        .map(|notice| match notice {
            Notice::IndexMarkerless { path } => path.clone(),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(paths, ["core/_index.md", "_index.md"]);
    Ok(())
}

/// Checks that a cache folder its owner cannot write leaves the counts to
/// be counted and shown, with no file written, as v1's
/// `test_map_survives_readonly_cache` holds of v1's.
#[test]
fn a_cache_folder_that_cannot_be_written_still_shows_the_counts() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;
    sandbox.map(&plain(), support::running()).result?;
    stale(&sandbox.path("core/design.md"))?;
    let folder = sandbox.path(counts::CACHE);
    let before = fs::read(folder.join(counts::COUNTS))?;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555))?;

    let mapped = sandbox.map(&plain(), support::running());
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755))?;
    assert!(mapped.result?.text.contains("design (11)"));
    assert_eq!(fs::read(folder.join(counts::COUNTS))?, before);
    assert_eq!(sandbox.cached()?, [".gitignore", counts::COUNTS]);
    Ok(())
}

/// Checks the lines each filter keeps, as v1 draws them on the same tree: a
/// category shows its rows, and each folder above a row it shows even past
/// the depth; the empty list shows the rows with no category; the Markdown
/// filter keeps the pages or the other files, and every folder; a folder
/// with no index and a broken row show as such.
#[test_case(None, None, None, "[store] core/: The core section.\n  design: The design page.\n  [store] data.csv: The data.\nnotes/: The notes section.\n  [store] alpha: The alpha page.\n  beta: The beta page.\n  deep/: The deep section.\n    [docs] gamma: The gamma page.\nloose/ (unindexed): Loose files.\n[docs] gone (broken): A page that is gone.\n[docs] readme: Read me first."; "no filter")]
#[test_case(Some(&["store"]), None, None, "[store] core/: The core section.\n  [store] data.csv: The data.\nnotes/: The notes section.\n  [store] alpha: The alpha page."; "a category")]
#[test_case(Some(&["docs"]), None, Some(0), "notes/: The notes section.\n[docs] gone (broken): A page that is gone.\n[docs] readme: Read me first."; "a category below the depth")]
#[test_case(Some(&[]), None, None, "[store] core/: The core section.\n  design: The design page.\nnotes/: The notes section.\n  beta: The beta page.\n  deep/: The deep section.\nloose/ (unindexed): Loose files."; "no category")]
#[test_case(Some(&["store"]), Some(true), None, "[store] core/: The core section.\nnotes/: The notes section.\n  [store] alpha: The alpha page."; "a category of pages")]
#[test_case(Some(&["store"]), Some(false), None, "[store] core/: The core section.\n  [store] data.csv: The data."; "a category of other files")]
#[test_case(None, Some(false), None, "[store] core/: The core section.\n  [store] data.csv: The data.\nnotes/: The notes section.\n  deep/: The deep section.\nloose/ (unindexed): Loose files.\n[docs] gone (broken): A page that is gone."; "other files")]
#[test_case(Some(&["absent"]), None, None, ""; "no matching rows")]
fn a_filter_keeps_the_lines_v1_keeps(
    category: Option<&[&str]>,
    markdown: Option<bool>,
    depth: Option<u64>,
    expected: &str,
) -> TestResult {
    let sandbox = filtered_wiki()?;
    let options = MapOptions {
        depth,
        category: category.map(|names| names.iter().map(OsString::from).collect()),
        markdown,
        words: false,
        ..plain()
    };

    let Run { result, notices } = sandbox.map(&options, support::running());
    assert_eq!(result?.text, expected);
    assert!(notices.is_empty(), "{notices:?}");

    // Statistics must also discard the ancestors of filtered-out rows.
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let stats = map::map_stat(
        &mut sandbox.listing(&settings),
        &settings,
        "",
        &options,
        support::running(),
    )
    .result?;
    assert_eq!(stats.lines, expected.lines().count());
    assert_eq!(stats.chars, expected.chars().count());
    assert_eq!(stats.words, expected.split_whitespace().count());
    Ok(())
}

/// Checks that a scope whose folder has no index is one line that says so,
/// as v1 draws it.
#[test]
fn a_scope_with_no_index_is_one_line_that_says_so() -> TestResult {
    let sandbox = filtered_wiki()?;

    let mapped = sandbox.map_scope("loose", &plain(), support::running());
    assert_eq!(mapped.result?.text, "loose/ (unindexed)");

    // A link to a folder is no index file either.
    unix::fs::symlink("../core", sandbox.path("loose/_index.md"))?;
    let mapped = sandbox.map_scope("loose", &plain(), support::running());
    assert_eq!(mapped.result?.text, "loose/ (unindexed)");
    Ok(())
}

/// Checks that a description is cut as v1 cuts it, on one line with its
/// white space runs as one space: to the limit with the mark of a cut where
/// the limit leaves room for more than the mark, to the limit alone where
/// it does not, and whole where it fits or there is no limit; and that the
/// placeholder shows nothing.
#[test_case(None, "core/: The core section.\n  design\n  notes: Notes that"; "the setting's limit")]
#[test_case(Some(DescLimit::At(0)), "core/\n  design\n  notes"; "zero limit")]
#[test_case(Some(DescLimit::At(3)), "core/: The\n  design\n  notes: Not"; "no room for the mark")]
#[test_case(Some(DescLimit::At(4)), "core/: T...\n  design\n  notes: N..."; "room for one character")]
#[test_case(Some(DescLimit::At(12)), "core/: The core ...\n  design\n  notes: Notes that"; "a cut")]
#[test_case(Some(DescLimit::At(17)), "core/: The core section.\n  design\n  notes: Notes that"; "a limit the description fits")]
#[test_case(Some(DescLimit::Uncut), "core/: The core section.\n  design\n  notes: Notes that"; "no limit")]
fn a_description_is_cut_as_v1_cuts_it(desc_limit: Option<DescLimit>, expected: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design", "notes"])])?;
    let rows = [
        "[[_index|..]]".to_owned(),
        "[[core/design|design]]: ...".to_owned(),
        "[[core/notes|notes]]: Notes   that".to_owned(),
    ];
    fs::write(sandbox.path("core/_index.md"), index("core", &rows))?;
    let options = MapOptions {
        desc_limit,
        words: false,
        ..plain()
    };

    assert_eq!(
        sandbox.map(&options, support::running()).result?.text,
        expected
    );
    Ok(())
}

/// Checks that a run fails where v1 fails, and with v1's failure, with the
/// category filter's pass ahead of the render or not: a scope that names no
/// folder; a folder that can be searched but not listed, met by the walk of
/// the counts where the lines show words; an index that cannot be read,
/// where its folder holds nothing to link too; and a page that cannot be
/// read for its count.
#[test_case(Fault::NoScope, false, false, Failure::Scope; "a scope that names no folder")]
#[test_case(Fault::Unlisted, false, false, Failure::Walk; "a folder that cannot be listed")]
#[test_case(Fault::Unlisted, false, true, Failure::Walk; "a folder that cannot be listed, filtered")]
#[test_case(Fault::Unlisted, true, false, Failure::CountsWalk; "a folder that cannot be listed, counted")]
#[test_case(Fault::Unreadable, false, false, Failure::Read; "an index that cannot be read")]
#[test_case(Fault::Unreadable, false, true, Failure::Read; "an index that cannot be read, filtered")]
#[test_case(Fault::UnreadableAlone, false, false, Failure::Read; "an index that cannot be read alone in its folder")]
#[test_case(Fault::UnreadablePage, true, false, Failure::CountsRead; "a page that cannot be read")]
fn a_run_fails_where_v1_fails(
    fault: Fault,
    words: bool,
    filtered: bool,
    failure: Failure,
) -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;
    let mode = |path: &str, mode: u32| {
        fs::set_permissions(sandbox.path(path), fs::Permissions::from_mode(mode))
    };
    let mut scope = "";
    match fault {
        Fault::NoScope => scope = "nope",
        Fault::Unlisted => mode("core", 0o311)?,
        Fault::Unreadable => mode("core/_index.md", 0o000)?,
        Fault::UnreadableAlone => {
            fs::remove_file(sandbox.path("core/design.md"))?;
            mode("core/_index.md", 0o000)?;
        }
        Fault::UnreadablePage => mode("core/design.md", 0o000)?,
    }
    let options = MapOptions {
        category: filtered.then(Vec::new),
        words,
        ..plain()
    };

    let mapped = sandbox.map_scope(scope, &options, support::running());
    mode("core", 0o755)?;
    assert!(
        mapped
            .result
            .as_ref()
            .is_err_and(|error| failure.holds(error)),
        "{:?}",
        mapped.result
    );
    Ok(())
}

/// Checks what a survey passes by: a folder gone, and a folder swapped for
/// a link with every folder below it, since the run's listing found them;
/// that a page that is not UTF-8 counts no words, as v1 counts it; and that
/// a root that is a link has no counts and leaves the cache as it was.
#[test]
fn a_survey_passes_by_what_left_the_tree_since_its_listing() -> TestResult {
    let sandbox = Sandbox::new(&[
        ("core", &["design"]),
        ("doomed", &["gone"]),
        ("linked", &["alpha"]),
    ])?;
    fs::create_dir_all(sandbox.path("linked/sub"))?;
    fs::write(sandbox.path("linked/sub/beta.md"), "# beta\n")?;
    fs::write(sandbox.path("core/design.md"), b"\xff\xfe\n")?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let mut listing = sandbox.listing(&settings);
    let context = support::running();
    listing
        .find_entries(&RelativePath::root(), context)
        .result?;
    fs::remove_dir_all(sandbox.path("doomed"))?;
    let elsewhere = sandbox.root.with_file_name("elsewhere");
    fs::rename(sandbox.path("linked"), &elsewhere)?;
    unix::fs::symlink(&elsewhere, sandbox.path("linked"))?;

    let survey = counts::survey(&mut listing, context).result?;
    let keys: Vec<&str> = survey.files.iter().map(|file| file.key.as_str()).collect();
    assert_eq!(keys, ["_index.md", "core/_index.md", "core/design.md"]);
    assert!(survey.stopped.is_none());
    let cache = counts::read_cache(&sandbox.root);
    let counted = counts::count(&sandbox.root, survey, cache, context)?;
    assert_eq!(counted.counts().get("core/design.md"), Some(&0));

    let link = sandbox.root.with_file_name("link");
    unix::fs::symlink(&sandbox.root, &link)?;
    let mut linked = Listing::new(link, PatternSource::Settings(&settings), &sandbox.git);
    assert!(
        counts::load_counts(&mut linked, None, context)
            .result?
            .is_empty()
    );
    assert!(!sandbox.path(counts::CACHE).exists());
    Ok(())
}

/// How a run is made to fail.
#[derive(Debug, Clone, Copy)]
enum Fault {
    /// The scope is a name no folder answers to.
    NoScope,
    /// The folder `core` can be searched but not listed.
    Unlisted,
    /// The index of `core` cannot be read.
    Unreadable,
    /// The index of `core` cannot be read, and is all its folder holds.
    UnreadableAlone,
    /// The page `core/design.md` cannot be read.
    UnreadablePage,
}

/// The failure a run ends with.
#[derive(Debug, Clone, Copy)]
enum Failure {
    /// The scope names no folder.
    Scope,
    /// A folder the rows reach cannot be listed.
    Walk,
    /// An index cannot be read.
    Read,
    /// The walk of the counts cannot list a folder.
    CountsWalk,
    /// A page cannot be read for its count.
    CountsRead,
}

impl Failure {
    /// Returns whether `error` is this failure.
    fn holds(self, error: &MapError) -> bool {
        match self {
            Self::Scope => matches!(error, MapError::Scope(_)),
            Self::Walk => matches!(error, MapError::Walk(_)),
            Self::Read => matches!(error, MapError::Read(_)),
            Self::CountsWalk => matches!(error, MapError::Counts(CountsError::Walk(_))),
            Self::CountsRead => matches!(error, MapError::Counts(CountsError::Read(_))),
        }
    }
}

/// Returns a sandbox whose wiki holds the tree of the filters.
fn filtered_wiki() -> TestResult<Sandbox> {
    Sandbox::with_files(&[
        ("_index.md", FILTERED_ROOT),
        ("readme.md", "# readme\n\nRead me.\n"),
        ("core/_index.md", FILTERED_CORE),
        ("core/design.md", "# design\n\nSome words of design.\n"),
        ("core/data.csv", "a,b\n"),
        ("notes/_index.md", FILTERED_NOTES),
        ("notes/alpha.md", "# alpha\n\nAlpha.\n"),
        ("notes/beta.md", "# beta\n\nBeta.\n"),
        ("notes/deep/_index.md", FILTERED_DEEP),
        ("notes/deep/gamma.md", "# gamma\n\nGamma.\n"),
        ("loose/a.md", "x\n"),
    ])
}
