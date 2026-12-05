//! Tests for a wiki's settings.
//!
//! The function differential holds every message of the check to v1's on
//! drawn settings files (the probe's `settings` and `name_violation`). These
//! tests pin what it cannot draw: a file the filesystem will not read, the
//! order the cells are read in, the input the engine refuses where v1 runs
//! it, and the link folders of a root at a known depth.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use tempfile::TempDir;
use wiki_core::notice::Notice;
use wiki_core::settings::Block;
use wiki_core::settings::LinkFolder;
use wiki_core::settings::NameError;
use wiki_core::settings::Settings;
use wiki_core::settings::SettingsError;

use crate::support::TestResult;

/// The settings file, below a root.
const FILE: &str = ".wiki/settings.json";

/// A temporary folder that holds a wiki's root.
struct Sandbox {
    _guard: TempDir,
    /// The root, resolved.
    root: PathBuf,
}

impl Sandbox {
    /// Makes a sandbox with an empty root.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made"
    )]
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("wiki");
        fs::create_dir(&root)?;
        Ok(Self {
            _guard: guard,
            root,
        })
    }

    /// Writes `text` as the settings file and returns the settings, with
    /// the system's zone files on the search path.
    fn settings(&self, text: &str) -> TestResult<Settings> {
        fs::create_dir_all(self.root.join(".wiki"))?;
        fs::write(self.root.join(FILE), text)?;
        Ok(self.read())
    }

    /// Returns the settings of the root as it stands.
    fn read(&self) -> Settings {
        Settings::new(
            self.root.clone(),
            vec![PathBuf::from("/usr/share/zoneinfo")],
        )
    }
}

/// Checks that a root with no settings file reads every default, and that
/// a root with an empty object reads them too.
#[test]
fn a_missing_file_reads_as_every_default() -> TestResult {
    let sandbox = Sandbox::new()?;
    for settings in [sandbox.read(), sandbox.settings("{}")?] {
        settings.validate()?;
        assert!(settings.warnings()?.is_empty());
        let naming = settings.naming()?;
        assert!(naming.validate.is_empty() && naming.allow.is_empty());
        assert_eq!(naming.min_length.as_str(), "1");
        assert!(naming.max_length.is_none() && naming.pattern.is_none());
        let mut deny: Vec<char> = naming.deny.iter().copied().collect();
        deny.sort_unstable();
        assert_eq!(deny, ['#', '*', '/', '[', '\\', ']', '|']);
        assert_eq!(
            naming.reserved.iter().collect::<Vec<_>>(),
            [&"_index".to_owned()]
        );
        let timestamp = settings.timestamp()?;
        assert_eq!(timestamp.format_text, "%Y-%m-%dT%H:%M:%SZ");
        assert_eq!(timestamp.zone_key, None);
        let map = settings.map()?;
        assert_eq!(
            (
                map.desc_limit.as_ref(),
                map.indent.as_str(),
                map.ellipsis.as_str()
            ),
            (None, "  ", "...")
        );
        assert!(!settings.titles_required()? && !settings.lint_strict()?);
        assert!(settings.exclude()?.patterns.is_empty() && settings.links()?.is_empty());
    }
    Ok(())
}

/// Checks that a settings file the filesystem does not read as a regular
/// file of UTF-8 text fails every cell with v1's message, and that a path
/// that holds nothing is no such file.
#[test]
fn a_file_that_does_not_read_fails_every_cell() -> TestResult {
    /// Makes what stands at the settings file's path below a root.
    type Make = fn(&Path) -> TestResult;
    let cases: [(&str, Make, &str); 7] = [
        (
            "a folder",
            |root| Ok(fs::create_dir_all(root.join(FILE))?),
            "Cannot read .wiki/settings.json (not a regular file).",
        ),
        (
            "a loop of links",
            |root| {
                fs::create_dir(root.join(".wiki"))?;
                Ok(unix::fs::symlink("settings.json", root.join(FILE))?)
            },
            "Cannot read .wiki/settings.json (Too many levels of symbolic links).",
        ),
        (
            "a file at the folder's path",
            |root| Ok(fs::write(root.join(".wiki"), "{}")?),
            "Cannot read .wiki/settings.json (Not a directory).",
        ),
        (
            "a file no one may read",
            |root| {
                fs::create_dir(root.join(".wiki"))?;
                fs::write(root.join(FILE), "{}")?;
                Ok(fs::set_permissions(
                    root.join(FILE),
                    fs::Permissions::from_mode(0o000),
                )?)
            },
            "Cannot read .wiki/settings.json (Permission denied).",
        ),
        (
            "a byte order mark",
            |root| {
                fs::create_dir(root.join(".wiki"))?;
                Ok(fs::write(root.join(FILE), "\u{feff}{}")?)
            },
            "Cannot read .wiki/settings.json (it starts with a byte-order mark; remove the mark).",
        ),
        (
            "bytes that are not UTF-8",
            |root| {
                fs::create_dir(root.join(".wiki"))?;
                Ok(fs::write(root.join(FILE), b"{\"\xff\": 1}")?)
            },
            "Malformed JSON in .wiki/settings.json: not valid UTF-8 at byte 2",
        ),
        (
            "an array",
            |root| {
                fs::create_dir(root.join(".wiki"))?;
                Ok(fs::write(root.join(FILE), "[]")?)
            },
            ".wiki/settings.json must be a JSON object.",
        ),
    ];
    for (name, make, message) in cases {
        let sandbox = Sandbox::new()?;
        make(&sandbox.root)?;
        let settings = sandbox.read();
        let errors = [
            settings.validate().err(),
            settings.naming().err(),
            settings.links().err(),
            settings.warnings().err(),
        ];
        for error in errors {
            assert_eq!(
                error.map(|error| error.to_string()).as_deref(),
                Some(message),
                "{name}"
            );
        }
    }
    Ok(())
}

/// Checks that a cell is checked when it is first read, whatever the other
/// blocks hold, and that the check reads the blocks in the documented
/// order: with every block from one on broken, the check names that one.
#[test]
fn each_block_is_checked_when_it_is_read_and_the_check_reads_them_in_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    let broken: Vec<String> = Block::ALL
        .iter()
        .rev()
        .map(|block| format!("\"{block}\": 1"))
        .collect();
    for (place, block) in Block::ALL.iter().enumerate() {
        let file = format!("{{{}}}", broken[..Block::ALL.len() - place].join(", "));
        let settings = sandbox.settings(&file)?;
        assert_eq!(settings.validate(), Err(SettingsError::Block(*block)));
        for earlier in &Block::ALL[..place] {
            let read = match earlier {
                Block::Naming => settings.naming().err(),
                Block::Timestamp => settings.timestamp().err(),
                Block::Map => settings.map().err(),
                Block::Titles => settings.titles_required().err(),
                Block::Lint => settings.lint_strict().err(),
                Block::Exclude => settings.exclude().err(),
                Block::Links => settings.links().err(),
            };
            assert_eq!(read, None, "{earlier} with {block} broken");
        }
    }
    Ok(())
}

/// Checks the input the engine refuses where v1 runs it, each in a message
/// that names its key: a naming pattern outside the regex gateway's set, a
/// format whose stamps the gateway cannot read back, and a zone whose file
/// no folder of the search path holds. A pattern whose repeat count holds
/// more digits than Python's `int` reads fails with Python's own message.
#[test]
fn the_engine_refuses_what_it_does_not_run_and_names_the_key() -> TestResult {
    let sandbox = Sandbox::new()?;
    let named = sandbox.settings(r#"{"naming": {"pattern": "\\N{LATIN SMALL LETTER A}"}}"#)?;
    let refused = named.validate();
    assert!(
        matches!(refused, Err(SettingsError::UnsupportedPattern(_))),
        "{refused:?}"
    );
    assert!(refused.err().is_some_and(|error| {
        error
            .to_string()
            .starts_with("naming.pattern in .wiki/settings.json is")
    }));
    let digits = sandbox.settings(&format!(
        r#"{{"naming": {{"pattern": "a{{{}}}"}}}}"#,
        "9".repeat(5_000)
    ))?;
    assert_eq!(
        digits.validate().map_err(|error| error.to_string()),
        Err("Exceeds the limit (4300 digits) for integer string conversion: value has 5000 digits; use sys.set_int_max_str_digits() to increase the limit".to_owned())
    );
    let long = sandbox.settings(&format!(
        r#"{{"timestamp": {{"format": "{}"}}}}"#,
        "'".repeat(640_000)
    ))?;
    let refused = long.validate();
    assert!(
        matches!(refused, Err(SettingsError::UnreadFormat { .. })),
        "{refused:?}"
    );
    let empty = TempDir::new()?;
    fs::create_dir_all(sandbox.root.join(".wiki"))?;
    fs::write(
        sandbox.root.join(FILE),
        r#"{"timestamp": {"timezone": "UTC"}}"#,
    )?;
    let zoneless = Settings::new(sandbox.root.clone(), vec![empty.path().to_path_buf()]);
    assert_eq!(
        zoneless.validate(),
        Err(SettingsError::UnknownZone {
            key: "UTC".to_owned(),
            missing: true
        })
    );
    let outside = sandbox.settings(r#"{"timestamp": {"timezone": "../UTC"}}"#)?;
    assert_eq!(
        outside.validate(),
        Err(SettingsError::UnknownZone {
            key: "../UTC".to_owned(),
            missing: false
        })
    );
    Ok(())
}

/// Checks that a name the naming pattern runs the backtracking engine out of
/// its stack on is refused in a message that names the pattern, where
/// Python's engine answers; a name one round shorter is judged.
#[test]
fn a_name_the_pattern_cannot_finish_on_is_refused() -> TestResult {
    let sandbox = Sandbox::new()?;
    let settings = sandbox.settings(r#"{"naming": {"pattern": "(?:(?=a)a)*b"}}"#)?;
    assert!(settings.validate_name(&("a".repeat(999_999) + "b"))?);
    let judged = settings.name_violation(&("a".repeat(1_000_000) + "b"));
    let Err(error @ NameError::Search { .. }) = judged else {
        panic!("the search should run out: {judged:?}");
    };
    assert!(
        error
            .to_string()
            .starts_with("naming.pattern '(?:(?=a)a)*b' in .wiki/settings.json")
    );
    Ok(())
}

/// Checks that the warnings follow the keys in the file's order, each a
/// `settings_warning` notice of v1's words, and that a valid setting draws
/// none.
#[test]
fn the_warnings_follow_the_order_of_the_file() -> TestResult {
    let sandbox = Sandbox::new()?;
    let settings = sandbox.settings(
        r#"{
            "exclude": {"patterns": [" a", "b", "c "], "extra": 1},
            "nmaing": {},
            "naming": {"leading_digits": false, "validate": ["ascii"]},
            "lint": {"strict": true}
        }"#,
    )?;
    settings.validate()?;
    let warnings: Vec<(String, String)> = settings
        .warnings()?
        .into_iter()
        .map(|notice| match notice {
            Notice::SettingsWarning { path, key, reason } => {
                assert_eq!(path, FILE);
                (key, reason)
            }
            other => panic!("a warning should be a settings warning: {other:?}"),
        })
        .collect();
    let space = "starts or ends with a space (the space is part of the pattern)";
    let expected = [
        ("exclude.patterns", format!("exclude.patterns entry ' a' {space}")),
        ("exclude.patterns", format!("exclude.patterns entry 'c ' {space}")),
        ("exclude.extra", "unknown key 'exclude.extra' (ignored)".to_owned()),
        ("nmaing", "unknown key 'nmaing' (ignored)".to_owned()),
        (
            "naming.leading_digits",
            "naming.leading_digits is false without 'identifier' in naming.validate (it has no effect)"
                .to_owned(),
        ),
    ];
    let expected: Vec<(String, String)> = expected
        .into_iter()
        .map(|(key, reason)| (key.to_owned(), reason))
        .collect();
    assert_eq!(warnings, expected);
    Ok(())
}

/// Checks that a link folder joins onto the root by its text: two
/// spellings of one folder keep the first, a climb past the filesystem's
/// root names the whole filesystem, and a climb back into the root names a
/// folder inside it.
#[test]
fn link_folders_join_onto_the_root_by_their_text() -> TestResult {
    let sandbox = Sandbox::new()?;
    let above = sandbox
        .root
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let settings =
        sandbox.settings(r#"{"links": {"external": ["../x", "../x/", "../../y/z"]}}"#)?;
    let folders = settings.links()?;
    assert_eq!(
        folders,
        [
            LinkFolder {
                folder: "../x".to_owned(),
                joined: above.join("x"),
            },
            LinkFolder {
                folder: "../../y/z".to_owned(),
                joined: above
                    .parent()
                    .map(|parent| parent.join("y/z"))
                    .unwrap_or_default(),
            },
        ]
    );
    let depth = sandbox.root.components().count();
    let climb = "../".repeat(depth + 2);
    let whole = sandbox.settings(&format!(r#"{{"links": {{"external": ["{climb}"]}}}}"#))?;
    assert_eq!(
        whole.links().err().map(|error| error.to_string()),
        Some(format!(
            "Invalid links.external folder '{climb}': names the whole filesystem in .wiki/settings.json."
        ))
    );
    let inside = sandbox.settings(r#"{"links": {"external": ["../wiki/a"]}}"#)?;
    assert_eq!(
        inside.links().err().map(|error| error.to_string()),
        Some(
            "Invalid links.external folder '../wiki/a': inside the wiki root (in-wiki links need no allowlist) in .wiki/settings.json."
                .to_owned()
        )
    );
    Ok(())
}
