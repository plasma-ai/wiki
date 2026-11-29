//! Tests that hold the crate to the oracle `parity/oracle.toml` names.

use wiki_pytext::unicode;

/// The oracle file, read at compile time, so the tests touch no filesystem.
const ORACLE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../parity/oracle.toml"
));

/// Checks that the character tables are of the Unicode version of the oracle
/// side's interpreter.
#[test]
fn unicode_version_is_the_one_of_the_oracle_side() {
    assert_eq!(oracle_side("unicode"), Some(unicode::VERSION));
}

/// Checks that the tables of the normalization crate are of the Unicode
/// version of the oracle side's interpreter.
#[test]
fn normalization_tables_are_of_the_unicode_version_of_the_oracle_side() {
    let (major, minor, patch) = unicode_normalization::UNICODE_VERSION;
    assert_eq!(
        oracle_side("unicode"),
        Some(format!("{major}.{minor}.{patch}").as_str())
    );
}

/// Returns the value of `key` in the `[sides.oracle]` table of the oracle
/// file.
fn oracle_side(key: &str) -> Option<&'static str> {
    let (_, table) = ORACLE.split_once("[sides.oracle]\n")?;
    let (table, _) = table.split_once("\n[").unwrap_or((table, ""));
    table.split('\n').find_map(|line| {
        line.strip_prefix(key)?
            .strip_prefix(" = \"")?
            .strip_suffix('"')
    })
}
