//! How a wiki reads its settings and reports ineffective policy.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::clock;
use wiki_core::lint::Issue;
use wiki_core::notice::Level;
use wiki_core::notice::Notice;
use wiki_core::settings::CheckSettingsError;
use wiki_core::settings::LinkFolder;
use wiki_core::settings::Settings;
use wiki_pytext::json;
use wiki_pytext::json::Value;

use crate::support::TestResult;

const FILE: &str = ".wiki/settings.json";

/// A root named `wiki` beside a private zone directory.
struct Wiki {
    project: TempDir,
    root: PathBuf,
}

impl Wiki {
    /// Makes a wiki with no settings file.
    fn new() -> TestResult<Self> {
        let project = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = project.path().canonicalize()?.join("wiki");
        fs::create_dir(&root)?;
        Ok(Self { project, root })
    }

    /// Returns a reader for the current file and the project's own zones.
    fn read(&self) -> Settings {
        Settings::new(self.root.clone(), vec![self.project.path().join("zones")])
    }

    /// Writes the bytes a fresh reader will see.
    fn settings(&self, bytes: impl AsRef<[u8]>) -> TestResult<Settings> {
        fs::create_dir_all(self.root.join(".wiki"))?;
        fs::write(self.root.join(FILE), bytes)?;
        Ok(self.read())
    }

    /// Returns the diagnostic for a file that cannot supply policy.
    fn rejection(&self, bytes: impl AsRef<[u8]>) -> TestResult<String> {
        let error = self
            .settings(bytes)?
            .validate()
            .expect_err("invalid settings");
        Ok(error.to_string())
    }
}

/// Checks that absent and empty settings allow ordinary names and keep the structural rules.
#[test_case(None; "no file")]
#[test_case(Some("{}"); "empty object")]
fn defaults_protect_index_and_link_syntax(file: Option<&str>) -> TestResult {
    let wiki = Wiki::new()?;
    let settings = match file {
        Some(bytes) => wiki.settings(bytes)?,
        None => wiki.read(),
    };
    settings.validate()?;
    assert!(settings.warnings()?.is_empty());
    assert!(settings.validate_name("3 Café-au-lait.md")?);
    for name in [
        "", ".hidden", "a\nb", "_index", "a/b", "*", "\\", "[", "]", "|", "#",
    ] {
        assert!(!settings.validate_name(name)?, "{name:?}");
    }
    assert_eq!(
        clock::utc_now(settings.timestamp()?, Some(0)),
        "1970-01-01T00:00:00Z"
    );
    assert!(!settings.titles_required()?);
    assert!(!settings.lint_strict()?);
    assert!(settings.links()?.is_empty());
    assert!(settings.exclude()?.patterns.is_empty());
    assert_eq!(wiki.root.join(FILE).exists(), file.is_some());
    Ok(())
}

/// Checks that an unreadable marker never selects the defaults.
#[test]
fn unreadable_settings_name_the_filesystem_error() -> TestResult {
    let wiki = Wiki::new()?;
    let folder = wiki.root.join(".wiki");
    let file = wiki.root.join(FILE);
    let check = |reason: &str| {
        let error = wiki.read().validate().expect_err("unreadable settings");
        assert_eq!(error.to_string(), format!("Cannot read {FILE} ({reason})."));
    };

    fs::write(&folder, "{}")?;
    check("Not a directory");
    fs::remove_file(&folder)?;
    fs::create_dir_all(&file)?;
    check("not a regular file");
    fs::remove_dir(&file)?;
    unix::fs::symlink("settings.json", &file)?;
    check("Too many levels of symbolic links");
    fs::remove_file(&file)?;
    fs::write(&file, "{}")?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000))?;
    if fs::File::open(&file).is_err() {
        check("Permission denied");
    }
    Ok(())
}

/// Checks that the reader rejects invalid bytes and ambiguous JSON even under an unknown key.
#[test_case(b"\xef\xbb\xbf{}", "it starts with a byte-order mark; remove the mark"; "byte order mark")]
#[test_case(b"{\"\xff\":1}", "not valid UTF-8 at byte 2"; "invalid bytes")]
#[test_case(b"[]", "must be a JSON object"; "top level array")]
#[test_case(br#"{"exclude": {}, "exclude": {}}"#, "duplicate key 'exclude'"; "duplicate block")]
#[test_case(br#"{"other": {"a": 1, "\u0061": 2}}"#, "duplicate key 'a'"; "nested duplicate")]
#[test_case(br#"{"other": 1e400}"#, "number too large to represent"; "out of range")]
fn settings_require_a_strict_json_object(bytes: &[u8], reason: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let error = wiki.rejection(bytes)?;
    assert!(error.contains(FILE) && error.contains(reason), "{error}");
    Ok(())
}

/// Checks that validation names the first broken block in policy order, regardless of file order.
#[test]
fn validation_checks_each_block_in_order() -> TestResult {
    let wiki = Wiki::new()?;
    let mut broken = Vec::new();
    for key in [
        "links",
        "exclude",
        "lint",
        "titles",
        "map",
        "timestamp",
        "naming",
    ] {
        broken.push(format!(r#""{key}": false"#));
        let file = format!("{{{}}}", broken.join(", "));
        assert_eq!(
            wiki.rejection(&file)?,
            format!("The {key} block must be a JSON object in {FILE}."),
            "{file}"
        );
    }

    let settings = wiki.settings(r#"{"map": null, "titles": {"required": true}}"#)?;
    assert!(settings.titles_required()?);
    assert!(settings.validate().is_err());
    assert!(settings.validate_name("Page")?);
    Ok(())
}

/// Checks that each bad value is shown as JSON beside its key and the required type or range.
#[test_case("naming", "validate", r#""ascii""#, "a list of predicate names"; "predicate list")]
#[test_case("naming", "min_length", "0", "an int >= 1 or null"; "zero minimum")]
#[test_case("naming", "max_length", "true", "an int >= 1 or null"; "boolean length")]
#[test_case("naming", "min_length", "1.5", "an int >= 1 or null"; "fractional length")]
#[test_case("naming", "deny", "1", "a string of characters"; "deny")]
#[test_case("naming", "allow", "[]", "a string of characters"; "allow")]
#[test_case("naming", "reserved", r#""x""#, "a list of strings"; "reserved names")]
#[test_case("naming", "leading_digits", "1", "a boolean"; "digit flag")]
#[test_case("naming", "pattern", "1", "a string or null"; "regex")]
#[test_case("timestamp", "format", "1", "a string"; "format")]
#[test_case("timestamp", "timezone", "false", "a string or null"; "false zone")]
#[test_case("map", "desc_limit", "-2", "an int >= -1 or null"; "negative limit")]
#[test_case("map", "indent", r#"{"a": true}"#, "a string"; "object")]
#[test_case("map", "ellipsis", "null", "a string"; "null")]
#[test_case("titles", "required", "1", "a boolean"; "title flag")]
#[test_case("lint", "strict", r#""false""#, "a boolean"; "strict flag")]
#[test_case("exclude", "patterns", r#""x""#, "a list of glob strings"; "glob list")]
#[test_case("links", "external", r#""x""#, "a list of folder paths"; "folder list")]
fn invalid_values_name_the_rule_and_value(
    block: &str,
    key: &str,
    value: &str,
    rule: &str,
) -> TestResult {
    let wiki = Wiki::new()?;
    let file = format!(r#"{{"{block}": {{"{key}": {value}}}}}"#);
    assert_eq!(
        wiki.rejection(file)?,
        format!("{block}.{key} must be {rule}, got {value} in {FILE}.")
    );
    Ok(())
}

/// Checks that a bad list entry is singled out even after a valid entry.
#[test_case(r#"{"naming":{"validate":["ascii", 1]}}"#, "naming.validate", "1"; "predicate")]
#[test_case(r#"{"naming":{"reserved":["a", ["x"]]}}"#, "naming.reserved", r#"["x"]"#; "nested list")]
#[test_case(r#"{"exclude":{"patterns":["tmp", true]}}"#, "exclude.patterns", "true"; "glob")]
#[test_case(r#"{"links":{"external":["..", null]}}"#, "links.external", "null"; "folder")]
fn lists_name_the_non_string_entry(file: &str, key: &str, value: &str) -> TestResult {
    let wiki = Wiki::new()?;
    assert_eq!(
        wiki.rejection(file)?,
        format!("{key} entry must be a string, got {value} in {FILE}.")
    );
    Ok(())
}

/// Checks that a long value is cut only after the first 80 characters of its JSON spelling.
#[test]
fn a_diagnostic_bounds_the_rejected_value() -> TestResult {
    let wiki = Wiki::new()?;
    let file = format!(r#"{{"map":{{"desc_limit":"{}"}}}}"#, "x".repeat(80));
    assert_eq!(
        wiki.rejection(file)?,
        format!(
            "map.desc_limit must be an int >= -1 or null, got \"{}... in {FILE}.",
            "x".repeat(79)
        )
    );
    Ok(())
}

/// Checks that naming preserves the reason for rejecting a policy and quotes unsafe regex errors.
#[test_case(r#"{"min_length":5,"max_length":2}"#, "naming.min_length (5) must not exceed naming.max_length (2)"; "inverted bounds")]
#[test_case(r#"{"validate":["Alpha"]}"#, "Unknown naming predicate 'Alpha'"; "predicate case")]
#[test_case(r#"{"pattern":"["}"#, "not a valid regex: unterminated character set at position 0"; "syntax")]
#[test_case(r#"{"pattern":"[z-\u001b]"}"#, r"not a valid regex: 'bad character range z-\x1b at position 1'"; "escape")]
#[test_case(r#"{"pattern":"a{4294967296}"}"#, "not a valid regex: the repetition number is too large"; "oversized repeat")]
#[test_case(r#"{"pattern":"\\N{LATIN SMALL LETTER A}"}"#, "is a regex this engine does not run"; "unsupported regex")]
fn invalid_naming_rules_are_diagnosed_before_use(naming: &str, reason: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let file = format!(r#"{{"naming":{naming}}}"#);
    let error = wiki.rejection(file)?;
    assert!(error.contains(FILE) && error.contains(reason), "{error}");
    Ok(())
}

/// Checks that naming reports an oversized repeat and a failed match as errors.
#[test]
fn naming_reports_regex_limits() -> TestResult {
    let wiki = Wiki::new()?;
    let file = format!(r#"{{"naming":{{"pattern":"a{{{}}}"}}}}"#, "9".repeat(5_000));
    let error = wiki
        .settings(file)?
        .validate()
        .expect_err("oversized integer");
    assert!(matches!(error, CheckSettingsError::PatternDigits(_)));
    assert!(error.to_string().contains("value has 5000 digits"));

    let settings = wiki.settings(r#"{"naming":{"pattern":"(?:(?=a)a|b)*c"}}"#)?;
    let name = "a".repeat(500_000) + "c";
    let error = settings
        .name_violation(&name)
        .expect_err("regex stack exhausted");
    assert_eq!(
        error.to_string(),
        format!(
            r#"cannot match naming.pattern "(?:(?=a)a|b)*c" of {FILE} against the name "{}..."#,
            "a".repeat(79)
        )
    );
    Ok(())
}

/// Checks that only predicates strip allowed characters and the pattern matches the whole name.
#[test]
fn the_first_broken_naming_rule_wins() -> TestResult {
    let wiki = Wiki::new()?;
    let settings = wiki.settings(
        r#"{
            "naming": {
                "validate": ["ascii", "alpha"], "allow": "-$", "deny": "$",
                "min_length": 2, "max_length": 6, "reserved": ["drafts"],
                "pattern": "[a-z]+-[a-z]+"
            }
        }"#,
    )?;
    for (name, reason) in [
        ("a", Some("shorter than 2 character(s)")),
        ("a-b-c-d", Some("longer than 6 character(s)")),
        (".ab", Some("non-printable or a leading-dot name")),
        ("a\u{7}", Some("non-printable or a leading-dot name")),
        ("drafts", Some("a reserved name")),
        ("_index", Some("a reserved name")),
        ("a$b", Some("contains a denied character")),
        ("abcd-é", Some("fails the 'ascii' rule")),
        ("a-9", Some("fails the 'alpha' rule")),
        ("a-b-C", Some("does not match the required pattern")),
        ("co-op", None),
    ] {
        let found = settings.name_violation(name)?.map(|rule| rule.to_string());
        assert_eq!(found.as_deref(), reason, "{name:?}");
    }
    Ok(())
}

/// Checks that leading digits are opt-out for identifiers and unrelated to alphanumeric names.
#[test_case(r#"{"validate":["identifier"]}"#, "1a", "a b"; "leading digits by default")]
#[test_case(r#"{"validate":["identifier"],"allow":"-","leading_digits":false}"#, "a-2", "-2a"; "stripped identifier")]
#[test_case(r#"{"validate":["alphanum"]}"#, "2é", "a-b"; "unicode alphanumeric")]
fn predicates_apply_to_the_remaining_characters(
    naming: &str,
    valid: &str,
    invalid: &str,
) -> TestResult {
    let wiki = Wiki::new()?;
    let settings = wiki.settings(format!(r#"{{"naming":{naming}}}"#))?;
    assert!(settings.validate_name(valid)?);
    assert!(!settings.validate_name(invalid)?);
    assert!(settings.warnings()?.is_empty());
    Ok(())
}

/// Checks that a named zone changes the default offset but preserves an authored format.
#[test]
fn timestamps_use_the_named_zone_and_the_authored_format() -> TestResult {
    let wiki = Wiki::new()?;
    let zones = wiki.project.path().join("zones");
    fs::create_dir(&zones)?;
    // A TZif v1 header with one local time type, no transitions and a four-byte name.
    let mut zone = b"TZif".to_vec();
    zone.extend([0; 16]);
    for count in [0_u32, 0, 0, 0, 1, 4] {
        zone.extend(count.to_be_bytes());
    }
    zone.extend(3_600_i32.to_be_bytes());
    zone.extend(b"\0\0ABC\0");
    fs::write(zones.join("East"), zone)?;

    for (timestamp, stamp) in [
        (r#"{"timezone":"East"}"#, "1970-01-02T00:00:00+01:00"),
        (
            r#"{"timezone":"East","format":"%Y-%m-%d %z"}"#,
            "1970-01-02 +0100",
        ),
        (r#"{"timezone":null}"#, "1970-01-01T23:00:00Z"),
        (r#"{"timezone":""}"#, "1970-01-01T23:00:00Z"),
        (r#"{"format":"%Y-%m-%d"}"#, "1970-01-01"),
        (r#"{"format":"%%z%H"}"#, "%z23"),
    ] {
        let settings = wiki.settings(format!(r#"{{"timestamp":{timestamp}}}"#))?;
        assert_eq!(
            clock::utc_now(settings.timestamp()?, Some(23 * 3_600)),
            stamp,
            "{timestamp}"
        );
    }
    Ok(())
}

/// Checks that an absent, invalid or unusable zone cannot silently select UTC.
#[test]
fn a_zone_must_be_available_and_usable() -> TestResult {
    let wiki = Wiki::new()?;
    let zones = wiki.project.path().join("zones");
    fs::create_dir(&zones)?;
    fs::write(zones.join("zone.tab"), "# zone table\n")?;
    let error = wiki.rejection(r#"{"timestamp":{"timezone":"zone.tab"}}"#)?;
    assert!(
        error.contains("timestamp.timezone 'zone.tab'") && error.contains("no TZif data"),
        "{error}"
    );
    for (zone, absent) in [("UTC", true), ("../UTC", false)] {
        let file = format!(r#"{{"timestamp":{{"timezone":"{zone}"}}}}"#);
        let error = wiki.settings(file)?.validate().expect_err("unknown zone");
        assert_eq!(
            error.to_string(),
            format!("Unknown timestamp.timezone '{zone}' in {FILE}.")
        );
        assert!(
            matches!(error, CheckSettingsError::UnknownZone { missing, .. } if missing == absent)
        );
    }
    Ok(())
}

/// Checks that timestamp errors identify the first unsafe or unreadable part of the format.
#[test_case(" ", "render a single non-empty line"; "blank")]
#[test_case(r"a\nb", "render a single non-empty line"; "line break")]
#[test_case(r"a\u0000", "not hold a NUL character"; "nul")]
#[test_case("%z%H%j", "Unsupported timestamp.format directive '%j'"; "directive before offset")]
#[test_case("%Y%", "Unsupported timestamp.format directive '%'"; "trailing percent")]
#[test_case("%Y %:x", "Unsupported timestamp.format directive '%:'"; "unknown colon directive")]
#[test_case("%z5", "must not follow %z with a digit ('%z5' does)"; "literal digit")]
#[test_case("%:z%H", "must not follow %:z with a digit ('%:z%H' does)"; "numeric directive")]
#[test_case("%Y %Y", "must read back the stamp it writes ('2023 2023' does not)"; "duplicate year")]
fn bad_stamp_formats_explain_the_failure(format: &str, reason: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let file = format!(r#"{{"timestamp":{{"format":"{format}"}}}}"#);
    let error = wiki.rejection(file)?;
    assert!(
        error.contains("timestamp.format") && error.contains(reason),
        "{error}"
    );
    assert!(
        error.ends_with(&format!(r#"got "{format}" in {FILE}."#)),
        "{error}"
    );
    Ok(())
}

/// Checks that the format limit counts characters and takes precedence over other faults.
#[test]
fn stamp_formats_allow_1024_characters() -> TestResult {
    let wiki = Wiki::new()?;
    let full = format!("%Y{}", "𝄞".repeat(1_022));
    let file = |suffix: &str| format!(r#"{{"timestamp":{{"format":"{full}{suffix}"}}}}"#);
    wiki.settings(file(""))?.validate()?;
    for suffix in ["𝄞", r"\n"] {
        let error = wiki.rejection(file(suffix))?;
        assert!(
            error.starts_with("timestamp.format must be 1024 characters or fewer"),
            "{error}"
        );
    }
    Ok(())
}

/// Checks that invalid globs name the rejected entry and explain the syntax error.
#[test_case(" ", "empty or whitespace-only pattern"; "blank")]
#[test_case("!keep", "negation ('!') is not supported"; "negation")]
#[test_case(r"a\\b", "use '/' as the separator"; "backslash")]
#[test_case("[^a]", "use '[!...]'"; "caret class")]
#[test_case("a//b", "empty segment"; "empty segment")]
#[test_case("/a/../b", "'.' and '..' segments are not allowed"; "parent segment")]
fn bad_globs_identify_the_offending_pattern(pattern: &str, reason: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let file = format!(r#"{{"exclude":{{"patterns":["vendor/", "{pattern}"]}}}}"#);
    let error = wiki.rejection(file)?;
    assert!(
        error.starts_with(&format!("Invalid exclude.patterns pattern '{pattern}':")),
        "{error}"
    );
    assert!(error.contains(reason) && error.contains(FILE), "{error}");
    Ok(())
}

/// Checks that external folders are linkable relative paths outside the wiki.
#[test_case(" ", "empty or whitespace-only path"; "blank")]
#[test_case("/src", "absolute and '~' paths are not allowed"; "absolute")]
#[test_case("~/src", "absolute and '~' paths are not allowed"; "home")]
#[test_case(r"..\\src", "use '/' as the separator"; "backslash")]
#[test_case("../a#b", "no wikilink target can carry"; "heading")]
#[test_case("../src//a", "empty segment"; "empty segment")]
#[test_case(".././src", "'.' segments are not allowed"; "dot segment")]
#[test_case("../src/../a", "'..' segments are allowed only at the start"; "late climb")]
#[test_case("notes", "inside the wiki root"; "internal")]
#[test_case("../wiki/notes", "inside the wiki root"; "back inside")]
fn bad_link_folders_identify_the_offending_path(folder: &str, reason: &str) -> TestResult {
    let wiki = Wiki::new()?;
    let file = format!(r#"{{"links":{{"external":["..", "{folder}"]}}}}"#);
    let error = wiki.rejection(file)?;
    assert!(
        error.starts_with(&format!("Invalid links.external folder '{folder}':")),
        "{error}"
    );
    assert!(error.contains(reason) && error.contains(FILE), "{error}");
    Ok(())
}

/// Checks that repeated link folders keep their first spelling and cannot admit the filesystem.
#[test]
fn external_folders_are_distinct_by_path() -> TestResult {
    let wiki = Wiki::new()?;
    let project = wiki.project.path().canonicalize()?;
    let settings =
        wiki.settings(r#"{"links":{"external":["../manual/", "../manual", "../wiki-copy"]}}"#)?;
    assert_eq!(
        settings.links()?,
        [
            LinkFolder {
                folder: "../manual/".to_owned(),
                joined: project.join("manual"),
            },
            LinkFolder {
                folder: "../wiki-copy".to_owned(),
                joined: project.join("wiki-copy"),
            },
        ]
    );

    let climb = "../".repeat(wiki.root.components().count());
    let file = format!(r#"{{"links":{{"external":["{climb}"]}}}}"#);
    assert_eq!(
        wiki.rejection(file)?,
        format!("Invalid links.external folder '{climb}': names the whole filesystem in {FILE}.")
    );
    Ok(())
}

/// Checks that warnings follow file order and only unknown keys fail even strict lint.
#[test]
fn lint_separates_unknown_keys_from_ineffective_settings() -> TestResult {
    let wiki = Wiki::new()?;
    let file = r#"{
        "exclude": {"pattern": ["kept"], "patterns": [" drafts", "tmp", "notes "]},
        "nmaing": {"validate": ["identifier"]},
        "naming": {"leading_digits": false, "validate": ["ascii"]},
        "lint": {"strict": true}
    }"#;
    let settings = wiki.settings(file)?;
    settings.validate()?;
    let exclusions = &settings.exclude()?.exclusions;
    for (path, pattern) in [
        ("kept", None),
        ("drafts", None),
        (" drafts", Some(" drafts")),
        ("tmp", Some("tmp")),
        ("notes", None),
        ("notes ", Some("notes ")),
    ] {
        assert_eq!(exclusions.excluded_by(path), pattern, "{path:?}");
    }

    let warning = |key: &str, reason: &str| Notice::SettingsWarning {
        path: FILE.to_owned(),
        key: key.to_owned(),
        reason: reason.to_owned(),
    };
    let padded = |pattern: &str| {
        warning(
            "exclude.patterns",
            &format!(
                "exclude.patterns entry '{pattern}' starts or ends with a space (the space is part of the pattern)"
            ),
        )
    };
    let digits = warning(
        "naming.leading_digits",
        "naming.leading_digits is false without 'identifier' in naming.validate (it has no effect)",
    );
    let warnings = settings.warnings()?;
    assert_eq!(
        warnings,
        [
            warning("exclude.pattern", "unknown key 'exclude.pattern' (ignored)"),
            padded(" drafts"),
            padded("notes "),
            warning("nmaing", "unknown key 'nmaing' (ignored)"),
            digits.clone(),
        ]
    );
    assert!(
        warnings
            .iter()
            .all(|notice| notice.level() == Level::Warning)
    );

    let (issues, notes) = settings.lint_warnings()?;
    let expected = json::strict_loads(
        r#"[
            {
                "severity": "issue", "kind": "unknown_settings_key",
                "path": ".wiki/settings.json", "key": "exclude.pattern",
                "text": ".wiki/settings.json: unknown key 'exclude.pattern' (ignored)"
            },
            {
                "severity": "issue", "kind": "unknown_settings_key",
                "path": ".wiki/settings.json", "key": "nmaing",
                "text": ".wiki/settings.json: unknown key 'nmaing' (ignored)"
            }
        ]"#,
    )?;
    assert_eq!(
        Value::List(issues.iter().map(Issue::row).collect()),
        expected
    );
    assert_eq!(notes, [padded(" drafts"), padded("notes "), digits]);
    let expected = json::strict_loads(
        r#"{
            "severity": "note", "kind": "settings_warning",
            "path": ".wiki/settings.json", "key": "exclude.patterns",
            "reason": "exclude.patterns entry ' drafts' starts or ends with a space (the space is part of the pattern)",
            "text": ".wiki/settings.json: exclude.patterns entry ' drafts' starts or ends with a space (the space is part of the pattern)"
        }"#,
    )?;
    assert_eq!(notes[0].row(), expected);
    assert_eq!(fs::read(wiki.root.join(FILE))?, file.as_bytes());
    Ok(())
}
