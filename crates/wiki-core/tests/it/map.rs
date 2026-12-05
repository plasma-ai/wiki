//! Tests for `map` and the counts it reads that the parity harness does not
//! hold: v1's tests that change the tree in the middle of a run, under v1's
//! names, through the stages a run is made of; a write of the counts that
//! fails or is asked to stop; the freshness of an entry as Python compares
//! its numbers; and rows that lead back above themselves.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::fs::File;
use std::fs::FileTimes;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;
use std::time::SystemTime;

use tempfile::TempDir;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::counts;
use wiki_core::counts::Counts;
use wiki_core::git::Git;
use wiki_core::map;
use wiki_core::map::Indexes;
use wiki_core::map::MapError;
use wiki_core::map::MapOptions;
use wiki_core::notice::Notice;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support::TestResult;

/// The flag of a run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The flag of a run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The stack of the thread that follows rows to the recursion limit.
const DEEP_STACK: usize = 64 << 20;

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
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made, finds git on its own `PATH`, and writes the files of its tree"
    )]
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
        let git = Git::new([(
            OsString::from("PATH"),
            env::var_os("PATH").unwrap_or_default(),
        )]);
        Ok(Self {
            _guard: guard,
            root,
            git,
        })
    }

    /// Returns the path of `relative` below the root.
    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Maps the wiki whole under `options`.
    fn map(&self, options: &MapOptions, context: Context<'_>) -> Run<map::Map, MapError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        map::map(&mut listing, &settings, "", options, context)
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
            Context::new(&RUNNING),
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
            .gather(&mut listing, "", Some(0), Context::new(&RUNNING))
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
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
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
fn test_map_survives_page_deleted_mid_count() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design", "doomed"])])?;
    sandbox.map(&plain(), Context::new(&RUNNING)).result?;
    stale(&sandbox.path("core/doomed.md"))?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &sandbox.git,
    );
    let context = Context::new(&RUNNING);

    let cache = counts::read_cache(&sandbox.root)?;
    let survey = counts::survey(&mut listing, context).result?;
    fs::remove_file(sandbox.path("core/doomed.md"))?;
    let counted = counts::count(&sandbox.root, survey, &cache, context)?;
    assert!(!counted.counts().contains_key("core/doomed.md"));
    assert_eq!(counted.counts().get("core/design.md"), Some(&6));
    let rendered = sandbox.render(&mut Indexes::new(), &plain(), counted.counts())?;
    assert_eq!(
        rendered.result?.text,
        "core/ (12/18): The core section.\n  design (6): The design page.\n  doomed (broken): The doomed page."
    );
    Ok(())
}

/// Checks that an index deleted after its parent's rows judged it there and
/// before its own read draws its folder with no lines below it, and the
/// rest of the tree as before, as v1's
/// `test_map_survives_index_deleted_mid_render` holds.
#[test]
fn test_map_survives_index_deleted_mid_render() -> TestResult {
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

/// Checks that a folder deleted after its parent's rows judged it indexed
/// and before its own listing has no delimiter to miss, and draws its row
/// with no lines below it, as v1's
/// `test_map_survives_folder_deleted_mid_probe` holds.
#[test]
fn test_map_survives_folder_deleted_mid_probe() -> TestResult {
    let sandbox = Sandbox::new(&[("doomed", &["gone"]), ("notes", &["alpha"])])?;
    let mut indexes = Indexes::new();
    sandbox.gather_root(&mut indexes)?;
    fs::remove_dir_all(sandbox.path("doomed"))?;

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
/// a folder that holds a file, or that the run is asked to stop, leaves no
/// temporary file and the cache as it was; and that the tree of a failed
/// write still shows the counts.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_write_of_the_counts_that_fails_or_stops_leaves_no_temp_file() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;
    let blocked = sandbox.path(counts::CACHE).join(counts::COUNTS);
    fs::create_dir_all(&blocked)?;
    fs::write(blocked.join("kept"), "")?;

    let mapped = sandbox.map(&plain(), Context::new(&RUNNING)).result?;
    assert!(mapped.text.contains("design (6)"), "{}", mapped.text);
    assert_eq!(sandbox.cached()?, [".gitignore", counts::COUNTS]);
    assert!(blocked.join("kept").exists());

    fs::remove_dir_all(sandbox.path(counts::CACHE))?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        &sandbox.git,
    );
    let context = Context::new(&RUNNING);
    let cache = counts::read_cache(&sandbox.root)?;
    let survey = counts::survey(&mut listing, context).result?;
    let counted = counts::count(&sandbox.root, survey, &cache, context)?;
    let stored = counts::store(&sandbox.root, &cache, &counted, Context::new(&STOPPED));
    assert!(stored.is_err());
    assert!(sandbox.cached()?.is_empty(), "{:?}", sandbox.cached()?);
    Ok(())
}

/// Checks that a run asked to stop ends with the interrupt and writes no
/// cache.
#[test]
fn a_run_asked_to_stop_ends_the_map() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;

    let mapped = sandbox.map(&plain(), Context::new(&STOPPED)).result;
    assert!(
        matches!(mapped, Err(MapError::Interrupted(_))),
        "{mapped:?}"
    );
    assert!(!sandbox.path(counts::CACHE).exists());
    Ok(())
}

/// Checks that an entry of the cache is fresh where its numbers equal the
/// file's as Python compares them, an integer mtime and a float size among
/// them, and stale where its count is a `bool` or past any count, and that
/// the cache is written again only where an entry changed.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn an_entry_is_fresh_where_python_finds_its_numbers_equal() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;
    let page = sandbox.path("core/design.md");
    let whole = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    File::options()
        .write(true)
        .open(&page)?
        .set_times(FileTimes::new().set_modified(whole))?;
    let size = fs::metadata(&page)?.len();
    let cache = sandbox.path(counts::CACHE).join(counts::COUNTS);
    fs::create_dir_all(sandbox.path(counts::CACHE))?;
    let counted = |words: &str| -> TestResult<Option<u64>> {
        let entry = format!(
            r#"{{"core/design.md": {{"mtime": 1700000000, "size": {size}.0, "words": {words}}}}}"#
        );
        fs::write(&cache, &entry)?;
        let settings = Settings::new(sandbox.root.clone(), Vec::new());
        let mut listing = Listing::new(
            sandbox.root.clone(),
            PatternSource::Settings(&settings),
            &sandbox.git,
        );
        let counts = counts::load_counts(&mut listing, Context::new(&RUNNING)).result?;
        Ok(counts.get("core/design.md").copied())
    };

    assert_eq!(counted("99")?, Some(99));
    assert_eq!(counted("true")?, Some(6));
    assert_eq!(counted("18446744073709551616")?, Some(6));
    Ok(())
}

/// Checks that rows that lead back to a folder above them stop the run as
/// Python's recursion limit stops v1, and that a depth that keeps the tree
/// short draws it.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn rows_that_lead_back_above_themselves_stop_at_the_recursion_limit() -> TestResult {
    let sandbox = Sandbox::new(&[("core", &["design"])])?;
    let looped = index(
        "core",
        &[
            "[[_index|..]]".to_owned(),
            "[[core/design|design]]".to_owned(),
            "[[_index|up/]]".to_owned(),
        ],
    );
    fs::write(sandbox.path("core/_index.md"), looped)?;
    let options = MapOptions {
        words: false,
        ..plain()
    };

    // NOTE: A test's thread has a smaller stack than the binary's main
    // thread, and an unoptimized build's frames are larger.
    let mapped = thread::scope(|scope| {
        thread::Builder::new()
            .stack_size(DEEP_STACK)
            .spawn_scoped(scope, || {
                sandbox.map(&options, Context::new(&RUNNING)).result
            })
            .map(|deep| deep.join())
    })?;
    assert!(matches!(mapped, Ok(Err(MapError::Recursion))), "{mapped:?}");
    let short = MapOptions {
        depth: Some(1),
        ..options
    };
    assert_eq!(
        sandbox.map(&short, Context::new(&RUNNING)).result?.text,
        "core/: The core section.\n  design\n  up/"
    );
    Ok(())
}

/// Checks that an index with no delimiter is reported once for each time
/// the tree reaches it, the scope's last, and that a folder that holds
/// nothing to link reports none.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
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

    let Run { result, notices } = sandbox.map(&options, Context::new(&RUNNING));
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
    sandbox.map(&plain(), Context::new(&RUNNING)).result?;
    stale(&sandbox.path("core/design.md"))?;
    let folder = sandbox.path(counts::CACHE);
    let before = fs::read(folder.join(counts::COUNTS))?;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555))?;

    let mapped = sandbox.map(&plain(), Context::new(&RUNNING));
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755))?;
    assert!(mapped.result?.text.contains("design (11)"));
    assert_eq!(fs::read(folder.join(counts::COUNTS))?, before);
    assert_eq!(sandbox.cached()?, [".gitignore", counts::COUNTS]);
    Ok(())
}
