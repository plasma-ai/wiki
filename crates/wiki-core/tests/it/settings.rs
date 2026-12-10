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
use wiki_core::settings::CheckSettingsError;
use wiki_core::settings::LinkFolder;
use wiki_core::settings::Settings;
use wiki_core::settings::ValidateNameError;

use crate::support::TestResult;

/// The settings file, below a root.
const FILE: &str = ".wiki/settings.json";

/// The zone the sandbox's zone folder holds: one hour east of UTC, with no
/// transition.
const ZONE: &str = "Test/Zone";

/// A temporary folder that holds a wiki's root and a folder of zone files.
struct Sandbox {
    _guard: TempDir,
    /// The root, resolved.
    root: PathBuf,
    /// The folder of zone files: [`ZONE`], and `zone.tab`, which holds no
    /// TZif data.
    zones: PathBuf,
}

impl Sandbox {
    /// Makes a sandbox with an empty root.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made, and writes the files of its tree"
    )]
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("wiki");
        fs::create_dir(&root)?;
        let zones = guard.path().join("zones");
        fs::create_dir_all(zones.join(ZONE).parent().expect("the zone is in a folder"))?;
        fs::write(zones.join(ZONE), fixed_zone(3_600))?;
        fs::write(zones.join("zone.tab"), "# a table of zones\n")?;
        Ok(Self {
            _guard: guard,
            root,
            zones,
        })
    }

    /// Writes `text` as the settings file and returns the settings, with
    /// the sandbox's zone folder on the search path.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fn settings(&self, text: &str) -> TestResult<Settings> {
        fs::create_dir_all(self.root.join(".wiki"))?;
        fs::write(self.root.join(FILE), text)?;
        Ok(self.read())
    }

    /// Returns the settings of the root as it stands.
    fn read(&self) -> Settings {
        Settings::new(self.root.clone(), vec![self.zones.clone()])
    }
}

/// Returns the TZif data of a zone of version 1 whose one local time type
/// is `offset` seconds from UTC, named `ABC`, with no transition.
fn fixed_zone(offset: i32) -> Vec<u8> {
    let mut data = b"TZif".to_vec();
    data.extend([0; 16]);
    // The counts of the UT and standard indicators, the leap seconds, the
    // transitions, the local time types and the bytes of the names.
    for count in [0_u32, 0, 0, 0, 1, 4] {
        data.extend(count.to_be_bytes());
    }
    data.extend(offset.to_be_bytes());
    data.extend([0, 0]);
    data.extend(b"ABC\0");
    data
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
        assert!(naming.deny.iter().eq(&['#', '*', '/', '[', '\\', ']', '|']));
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
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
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
        let checked = settings.validate();
        assert!(
            matches!(checked, Err(CheckSettingsError::Block(found)) if found == *block),
            "{checked:?}"
        );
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
            assert!(read.is_none(), "{earlier} with {block} broken: {read:?}");
        }
    }
    Ok(())
}

/// Each settings file of one fault, and v1's message for it, from v1 at the
/// oracle commit: one for each check of each block.
const FAULTS: [(&str, &str); 64] = [
    (
        r#"{"naming": 1}"#,
        r#"The naming block must be a JSON object in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"validate": "x"}}"#,
        r#"naming.validate must be a list of predicate names, got "x" in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"validate": [1]}}"#,
        r#"naming.validate entry must be a string, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"validate": ["Alpha"]}}"#,
        r#"Unknown naming predicate 'Alpha' (must be one of ascii, alpha, alphanum, identifier) in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"min_length": 0}}"#,
        r#"naming.min_length must be an int >= 1 or null, got 0 in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"min_length": 1.5}}"#,
        r#"naming.min_length must be an int >= 1 or null, got 1.5 in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"max_length": 0}}"#,
        r#"naming.max_length must be an int >= 1 or null, got 0 in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"max_length": true}}"#,
        r#"naming.max_length must be an int >= 1 or null, got true in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"min_length": 5, "max_length": 2}}"#,
        r#"naming.min_length (5) must not exceed naming.max_length (2) in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"deny": 1}}"#,
        r#"naming.deny must be a string of characters, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"allow": []}}"#,
        r#"naming.allow must be a string of characters, got [] in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"reserved": "x"}}"#,
        r#"naming.reserved must be a list of strings, got "x" in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"reserved": [1]}}"#,
        r#"naming.reserved entry must be a string, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"leading_digits": 1}}"#,
        r#"naming.leading_digits must be a boolean, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"pattern": 1}}"#,
        r#"naming.pattern must be a string or null, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"naming": {"pattern": "["}}"#,
        r#"naming.pattern in .wiki/settings.json is not a valid regex: unterminated character set at position 0"#,
    ),
    (
        r#"{"timestamp": []}"#,
        r#"The timestamp block must be a JSON object in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": 1}}"#,
        r#"timestamp.format must be a string, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": " "}}"#,
        r#"timestamp.format must render a single non-empty line, got " " in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": "a\nb"}}"#,
        r#"timestamp.format must render a single non-empty line, got "a\nb" in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": "a\u0000"}}"#,
        r#"timestamp.format must not hold a NUL character, got "a\u0000" in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": "%j"}}"#,
        r#"Unsupported timestamp.format directive '%j' (must be one of %Y, %m, %d, %H, %M, %S, %z, %:z, %%), got "%j" in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": "%Y%"}}"#,
        r#"Unsupported timestamp.format directive '%' (must be one of %Y, %m, %d, %H, %M, %S, %z, %:z, %%), got "%Y%" in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": "%z5"}}"#,
        r#"timestamp.format must not follow %z with a digit ('%z5' does), got "%z5" in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": "%z%H"}}"#,
        r#"timestamp.format must not follow %z with a digit ('%z%H' does), got "%z%H" in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": "%Y %:x"}}"#,
        r#"Unsupported timestamp.format directive '%:' (must be one of %Y, %m, %d, %H, %M, %S, %z, %:z, %%), got "%Y %:x" in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": "%:z5"}}"#,
        r#"timestamp.format must not follow %:z with a digit ('%:z5' does), got "%:z5" in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"format": "%Y %Y"}}"#,
        r#"timestamp.format must read back the stamp it writes ('2023 2023' does not), got "%Y %Y" in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"timezone": 1}}"#,
        r#"timestamp.timezone must be a string or null, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"timezone": "zone.tab"}}"#,
        r#"timestamp.timezone 'zone.tab' names a zone file that cannot be used (it holds no TZif data) in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"timezone": "No/Zone"}}"#,
        r#"Unknown timestamp.timezone 'No/Zone' in .wiki/settings.json."#,
    ),
    (
        r#"{"map": 1}"#,
        r#"The map block must be a JSON object in .wiki/settings.json."#,
    ),
    (
        r#"{"map": {"desc_limit": -2}}"#,
        r#"map.desc_limit must be an int >= -1 or null, got -2 in .wiki/settings.json."#,
    ),
    (
        r#"{"map": {"desc_limit": "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"}}"#,
        r#"map.desc_limit must be an int >= -1 or null, got "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx... in .wiki/settings.json."#,
    ),
    (
        r#"{"map": {"indent": 1}}"#,
        r#"map.indent must be a string, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"map": {"ellipsis": null}}"#,
        r#"map.ellipsis must be a string, got null in .wiki/settings.json."#,
    ),
    (
        r#"{"titles": 1}"#,
        r#"The titles block must be a JSON object in .wiki/settings.json."#,
    ),
    (
        r#"{"titles": {"required": 1}}"#,
        r#"titles.required must be a boolean, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"lint": []}"#,
        r#"The lint block must be a JSON object in .wiki/settings.json."#,
    ),
    (
        r#"{"lint": {"strict": "x"}}"#,
        r#"lint.strict must be a boolean, got "x" in .wiki/settings.json."#,
    ),
    (
        r#"{"exclude": 1}"#,
        r#"The exclude block must be a JSON object in .wiki/settings.json."#,
    ),
    (
        r#"{"exclude": {"patterns": "a"}}"#,
        r#"exclude.patterns must be a list of glob strings, got "a" in .wiki/settings.json."#,
    ),
    (
        r#"{"exclude": {"patterns": [1]}}"#,
        r#"exclude.patterns entry must be a string, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"exclude": {"patterns": [" "]}}"#,
        r#"Invalid exclude.patterns pattern ' ': empty or whitespace-only pattern in .wiki/settings.json."#,
    ),
    (
        r#"{"exclude": {"patterns": ["!a"]}}"#,
        r#"Invalid exclude.patterns pattern '!a': negation ('!') is not supported in .wiki/settings.json."#,
    ),
    (
        r#"{"exclude": {"patterns": ["a\\b"]}}"#,
        r#"Invalid exclude.patterns pattern 'a\\b': use '/' as the separator (no '\') in .wiki/settings.json."#,
    ),
    (
        r#"{"exclude": {"patterns": ["[^a]"]}}"#,
        r#"Invalid exclude.patterns pattern '[^a]': '[^' does not negate a class (use '[!...]') in .wiki/settings.json."#,
    ),
    (
        r#"{"exclude": {"patterns": ["a//b"]}}"#,
        r#"Invalid exclude.patterns pattern 'a//b': empty segment ('//') in .wiki/settings.json."#,
    ),
    (
        r#"{"exclude": {"patterns": ["a/.."]}}"#,
        r#"Invalid exclude.patterns pattern 'a/..': '.' and '..' segments are not allowed in .wiki/settings.json."#,
    ),
    (
        r#"{"links": 1}"#,
        r#"The links block must be a JSON object in .wiki/settings.json."#,
    ),
    (
        r#"{"links": {"external": "x"}}"#,
        r#"links.external must be a list of folder paths, got "x" in .wiki/settings.json."#,
    ),
    (
        r#"{"links": {"external": [1]}}"#,
        r#"links.external entry must be a string, got 1 in .wiki/settings.json."#,
    ),
    (
        r#"{"links": {"external": [" "]}}"#,
        r#"Invalid links.external folder ' ': empty or whitespace-only path in .wiki/settings.json."#,
    ),
    (
        r#"{"links": {"external": ["~/x"]}}"#,
        r#"Invalid links.external folder '~/x': absolute and '~' paths are not allowed (use a path relative to the wiki root) in .wiki/settings.json."#,
    ),
    (
        r#"{"links": {"external": ["a\\b"]}}"#,
        r#"Invalid links.external folder 'a\\b': use '/' as the separator (no '\') in .wiki/settings.json."#,
    ),
    (
        r##"{"links": {"external": ["#x"]}}"##,
        r#"Invalid links.external folder '#x': contains '#', '|', '[', ']', or a NUL character, which no wikilink target can carry in .wiki/settings.json."#,
    ),
    (
        r#"{"links": {"external": ["../a//b"]}}"#,
        r#"Invalid links.external folder '../a//b': empty segment ('//') in .wiki/settings.json."#,
    ),
    (
        r#"{"links": {"external": ["../."]}}"#,
        r#"Invalid links.external folder '../.': '.' segments are not allowed in .wiki/settings.json."#,
    ),
    (
        r#"{"links": {"external": ["../a/../b"]}}"#,
        r#"Invalid links.external folder '../a/../b': '..' segments are allowed only at the start in .wiki/settings.json."#,
    ),
    (
        r#"{"a": 1, "a": 2}"#,
        r#"Malformed JSON in .wiki/settings.json: duplicate key 'a'"#,
    ),
    (
        r#"{"timestamp": {"timezone": true}}"#,
        r#"timestamp.timezone must be a string or null, got true in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"timezone": 0.5}}"#,
        r#"timestamp.timezone must be a string or null, got 0.5 in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"timezone": []}}"#,
        r#"timestamp.timezone must be a string or null, got [] in .wiki/settings.json."#,
    ),
    (
        r#"{"timestamp": {"timezone": {}}}"#,
        r#"timestamp.timezone must be a string or null, got {} in .wiki/settings.json."#,
    ),
];

/// Checks that each check of each block fails a file with v1's message, the
/// value it prints cut at 80 characters, and that a file of a named zone, an
/// authored format and a desc limit passes.
#[test]
fn each_check_fails_with_v1s_message() -> TestResult {
    let sandbox = Sandbox::new()?;
    for (file, message) in FAULTS {
        let settings = sandbox.settings(file)?;
        let error = settings.validate().err().map(|error| error.to_string());
        assert_eq!(error.as_deref(), Some(message), "{file}");
    }
    let zoned = sandbox.settings(
        r#"{"timestamp": {"timezone": "Test/Zone", "format": "%Y-%m-%d %H:%M %z"}, "map": {"desc_limit": 5, "indent": "\t"}}"#,
    )?;
    zoned.validate()?;
    assert_eq!(zoned.timestamp()?.zone_key.as_deref(), Some(ZONE));
    assert_eq!(
        zoned.map()?.desc_limit.as_ref().map(|limit| limit.as_str()),
        Some("5")
    );
    Ok(())
}

/// Checks that a `timestamp.format` of more than 1,024 characters is
/// refused before every other rule of the format, counted in characters and
/// not bytes, and that one of 1,024 passes, in one-byte and in four-byte
/// characters.
#[test]
fn a_format_past_its_length_limit_is_refused_first() -> TestResult {
    const LIMIT: usize = 1_024;
    const STAMP: &str = "%Y-%m-%dT%H:%M:%SZ";
    let sandbox = Sandbox::new()?;
    let padded = |pad: char, length: usize| {
        let pads = length - STAMP.chars().count();
        format!("{STAMP}{}", pad.to_string().repeat(pads))
    };
    let rows = [
        (padded('x', LIMIT), true),
        (padded('x', LIMIT + 1), false),
        (padded('\u{1D11E}', LIMIT), true),
        (padded('\u{1D11E}', LIMIT + 1), false),
        ("a\n".repeat(LIMIT), false),
    ];
    for (format, taken) in rows {
        let quoted = format.replace('\n', "\\n");
        let file = format!(r#"{{"timestamp": {{"format": "{quoted}"}}}}"#);
        let error = sandbox
            .settings(&file)?
            .validate()
            .err()
            .map(|error| error.to_string());
        if taken {
            assert_eq!(error, None, "{format}");
        } else {
            let error = error.unwrap_or_default();
            assert!(
                error.starts_with("timestamp.format must be 1024 characters or fewer, got \""),
                "{error}"
            );
        }
    }
    Ok(())
}

/// Checks that a name is judged by each rule in v1's order, each broken
/// rule in v1's words, against v1's own answers: the lengths, a hidden or
/// unprintable name, a reserved one, a denied character, each rule of
/// `naming.validate` on the name less its allowed characters, and the
/// pattern.
#[test]
fn each_rule_a_name_breaks_is_named_as_v1_names_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    let strict = sandbox.settings(
        r#"{"naming": {"validate": ["ascii", "alpha", "alphanum", "identifier"], "allow": "-", "deny": "$", "min_length": 2, "max_length": 6, "reserved": ["drafts"], "pattern": "[a-z-]+", "leading_digits": false}}"#,
    )?;
    let judged = [
        ("a", Some("shorter than 2 character(s)")),
        ("abcdefg", Some("longer than 6 character(s)")),
        (".ab", Some("non-printable or a leading-dot name")),
        ("a\u{7}", Some("non-printable or a leading-dot name")),
        ("drafts", Some("a reserved name")),
        ("_index", Some("a reserved name")),
        ("pri$e", Some("contains a denied character")),
        ("ab-cd", None),
        ("caf\u{e9}", Some("fails the 'ascii' rule")),
        ("AB", Some("does not match the required pattern")),
        ("ab1", Some("fails the 'alpha' rule")),
    ];
    for (name, violation) in judged {
        let found = strict
            .name_violation(name)?
            .map(|violation| violation.to_string());
        assert_eq!(found.as_deref(), violation, "{name:?}");
        assert_eq!(strict.validate_name(name)?, violation.is_none(), "{name:?}");
    }
    let alphanumeric = sandbox.settings(r#"{"naming": {"validate": ["alphanum"]}}"#)?;
    let found = alphanumeric
        .name_violation("a-b")?
        .map(|violation| violation.to_string());
    assert_eq!(found.as_deref(), Some("fails the 'alphanum' rule"));
    let identifier = sandbox.settings(r#"{"naming": {"validate": ["identifier"]}}"#)?;
    assert!(identifier.validate_name("1a")?);
    let found = identifier
        .name_violation("a b")?
        .map(|violation| violation.to_string());
    assert_eq!(found.as_deref(), Some("fails the 'identifier' rule"));
    Ok(())
}

/// Checks the input the engine refuses where v1 runs it, each in a message
/// that names its key: a naming pattern outside the regex gateway's set,
/// and a zone whose file no folder of the search path holds. A pattern whose repeat count holds
/// more digits than Python's `int` reads fails with Python's own message.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn the_engine_refuses_what_it_does_not_run_and_names_the_key() -> TestResult {
    let sandbox = Sandbox::new()?;
    let named = sandbox.settings(r#"{"naming": {"pattern": "\\N{LATIN SMALL LETTER A}"}}"#)?;
    let refused = named.validate();
    assert!(
        matches!(refused, Err(CheckSettingsError::UnsupportedPattern(_))),
        "{refused:?}"
    );
    assert_eq!(
        refused.err().map(|error| error.to_string()).as_deref(),
        Some("naming.pattern of .wiki/settings.json is a regex this engine does not run")
    );
    let digits = sandbox.settings(&format!(
        r#"{{"naming": {{"pattern": "a{{{}}}"}}}}"#,
        "9".repeat(5_000)
    ))?;
    assert_eq!(
        digits.validate().map_err(|error| error.to_string()),
        Err("Exceeds the limit (4300 digits) for integer string conversion: value has 5000 digits; use sys.set_int_max_str_digits() to increase the limit".to_owned())
    );
    let empty = TempDir::new()?;
    fs::create_dir_all(sandbox.root.join(".wiki"))?;
    fs::write(
        sandbox.root.join(FILE),
        r#"{"timestamp": {"timezone": "UTC"}}"#,
    )?;
    let zoneless = Settings::new(sandbox.root.clone(), vec![empty.path().to_path_buf()]);
    let refused = zoneless.validate();
    let Err(CheckSettingsError::UnknownZone { key, missing }) = &refused else {
        panic!("the zone should have no file: {refused:?}");
    };
    assert_eq!((key.as_str(), *missing), ("UTC", true));
    let outside = sandbox.settings(r#"{"timestamp": {"timezone": "../UTC"}}"#)?;
    let refused = outside.validate();
    let Err(CheckSettingsError::UnknownZone { key, missing }) = &refused else {
        panic!("the key should name no zone: {refused:?}");
    };
    assert_eq!((key.as_str(), *missing), ("../UTC", false));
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
    let Err(error @ ValidateNameError::Search { .. }) = judged else {
        panic!("the search should run out: {judged:?}");
    };
    let pattern = r#""(?:(?=a)a)*b""#;
    let name = format!("\"{}...", "a".repeat(79));
    assert_eq!(
        error.to_string(),
        format!(
            "cannot match naming.pattern {pattern} of .wiki/settings.json against the name {name}"
        )
    );

    Ok(())
}

/// Checks that the warnings follow the keys in the file's order, each a
/// `settings_warning` notice of v1's words, and that a valid setting draws
/// none; and that `lint` takes each unknown key as an issue on its warning's
/// line, in the same order, and the other warnings as notes. A block that
/// is no object draws none either, where the warnings are asked of a file
/// the check has not passed.
#[test]
fn the_warnings_follow_the_order_of_the_file() -> TestResult {
    let sandbox = Sandbox::new()?;
    let settings = sandbox.settings(
        r#"{
            "exclude": {"patterns": [" a", "b", "c "], "extra": 1},
            "nmaing": {},
            "naming": {"leading_digits": false, "validate": ["ascii"]},
            "lint": {"strict": true},
            "timestamp": {"timezone": null, "zone": 1},
            "titles": {"required": false, "always": true}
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
        ("timestamp.zone", "unknown key 'timestamp.zone' (ignored)".to_owned()),
        ("titles.always", "unknown key 'titles.always' (ignored)".to_owned()),
    ];
    let expected: Vec<(String, String)> = expected
        .into_iter()
        .map(|(key, reason)| (key.to_owned(), reason))
        .collect();
    assert_eq!(warnings, expected);
    let (issues, notes) = settings.lint_warnings()?;
    let issues: Vec<(&str, &str)> = issues
        .iter()
        .map(|issue| (issue.kind().name(), issue.text()))
        .collect();
    let unknown = |key: &str| format!("{FILE}: unknown key '{key}' (ignored)");
    let lines = [
        unknown("exclude.extra"),
        unknown("nmaing"),
        unknown("timestamp.zone"),
        unknown("titles.always"),
    ];
    let expected: Vec<(&str, &str)> = lines
        .iter()
        .map(|line| ("unknown_settings_key", line.as_str()))
        .collect();
    assert_eq!(issues, expected);
    let notes: Vec<String> = notes.iter().map(Notice::description).collect();
    let expected: Vec<String> = warnings
        .iter()
        .filter(|(_, reason)| !reason.starts_with("unknown key"))
        .map(|(_, reason)| format!("{FILE}: {reason}"))
        .collect();
    assert_eq!(notes, expected);
    let unchecked = sandbox.settings(r#"{"lint": 1, "naming": {}}"#)?;
    assert!(unchecked.warnings()?.is_empty());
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
