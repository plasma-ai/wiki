//! Tests for the form a merged index is brought to, v1's
//! `canonicalize_index`, and for a merge asked to stop.
//!
//! The merge driver itself runs git and the index merge script, so its tests
//! run the binary (`crates/wiki-cli/tests/it/merge.rs`); these pin what the
//! rewrite of an index changes and what it leaves alone, and that a stop
//! asked for while the driver judges a page ends the merge.

use std::ffi::OsStr;
use std::fs;
use std::sync::atomic::AtomicBool;

use test_case::test_case;
use wiki_core::Context;
use wiki_core::child::RunChildError;
use wiki_core::git::Git;
use wiki_core::merge;
use wiki_core::merge::MergeEnvironment;
use wiki_core::merge::MergeFiles;
use wiki_format::ReadFieldError;

use crate::support;
use crate::support::TestResult;

/// Returns an index of the block `block`, the heading `heading` and the rows
/// `rows`, with notes below its delimiter.
fn index(block: &str, heading: &str, rows: &[&str]) -> String {
    let rows: String = rows.iter().map(|row| format!("{row}\n\n")).collect();
    format!("---\n{block}---\n\n{heading}\n\n{rows}***\n\nNotes.\n")
}

/// Checks that an index in form keeps its bytes, and that one out of form
/// is brought to it: the heading from the title or else the name, and the
/// rows in update's order, the parent's first, then the categorized ones,
/// then the rest by label, each followed by a blank line.
#[test_case(
    &index("name: w\n", "# w", &["[[a|a]]: a", "[[b|b]]: b"]),
    &index("name: w\n", "# w", &["[[a|a]]: a", "[[b|b]]: b"]);
    "an index in form is kept"
)]
#[test_case(
    &index("name: w\n", "# w", &["[[c|c]]: c", "[[a|a]]: a", "[[b|b]]: b"]),
    &index("name: w\n", "# w", &["[[a|a]]: a", "[[b|b]]: b", "[[c|c]]: c"]);
    "rows are sorted by label"
)]
#[test_case(
    &index("name: s\n", "# s", &["[[s/q|q]]: q", "[[s/a|[x] a]]: a", "[[_index|..]]", "[[s/b|[a] b]]: b"]),
    &index("name: s\n", "# s", &["[[_index|..]]", "[[s/b|[a] b]]: b", "[[s/a|[x] a]]: a", "[[s/q|q]]: q"]);
    "the parent leads and categories precede the rest"
)]
#[test_case(
    &index("name: w\ntitle: The Title\n", "# w", &["[[a|a]]: a"]),
    &index("name: w\ntitle: The Title\n", "# The Title", &["[[a|a]]: a"]);
    "the heading follows the title"
)]
#[test_case(
    &index("name: new\n", "# old", &["[[a|a]]: a"]),
    &index("name: new\n", "# new", &["[[a|a]]: a"]);
    "the heading follows the name without a title"
)]
#[test_case(
    &index("name: w\n", "# w   ", &["[[a|a]]: a"]),
    &index("name: w\n", "# w   ", &["[[a|a]]: a"]);
    "a heading in form keeps its trailing space"
)]
#[test_case(
    &index("name: w\n", "# w", &["[[b|b]]: b\ncontinued", "[[a|a]]: a"]),
    &index("name: w\n", "# w", &["[[a|a]]: a", "[[b|b]]: b\ncontinued"]);
    "a row moves with the lines that continue its description"
)]
#[test_case(
    &index("name: new\n", "# old", &["[[b|b]]: b", "[[a|a]]: one", "[[a|x]]: two"]),
    &index("name: new\n", "# old", &["[[b|b]]: b", "[[a|a]]: one", "[[a|x]]: two"]);
    "two rows for one target leave the text as it is"
)]
#[test_case(
    "---\nname: new\n---\n\n# old\n\n[[b|b]]: b\n\n[[a|a]]: a\n",
    "---\nname: new\n---\n\n# old\n\n[[b|b]]: b\n\n[[a|a]]: a\n";
    "a text with no delimiter is kept"
)]
#[test_case(
    "# old\n\n[[b|b]]: b\n\n[[a|a]]: a\n\n***\n",
    "# old\n\n[[a|a]]: a\n\n[[b|b]]: b\n\n***\n";
    "a text with no block keeps its heading"
)]
#[test_case(
    "---\nname: w\n---\r\n\r\n# w\r\n\r\n[[b|b]]: b\r\n\r\n[[a|a]]: a\r\n\r\n***\r\n",
    "---\nname: w\n---\r\n\r\n# w\r\n\r\n[[a|a]]: a\n\n[[b|b]]: b\n\n***\r\n";
    "the lines left alone keep their endings"
)]
fn an_index_is_brought_to_update_form(text: &str, expected: &str) {
    assert_eq!(
        merge::canonicalize_index(text).map(|text| text.into_owned()),
        Ok(expected.to_owned())
    );
}

/// Checks that a block whose title cannot be read, its key line holding no
/// colon, fails the rewrite, which the driver then leaves out, where v1
/// raises `IndexError`.
#[test]
fn an_unreadable_title_fails_the_rewrite() {
    let text = "---\n\u{feff}\u{feff}\u{feff}\ntitle:\n  - a\n---\n\n# w\n\n[[b|b]]: b\n\n[[a|a]]: a\n\n***\n";
    assert_eq!(
        merge::canonicalize_index(text),
        Err(ReadFieldError::NoKeyLine("title".to_owned()))
    );
}

/// Checks that a merge of a page asked to stop while the driver judges
/// whether the wiki manages it ends with the interrupt, which the read of
/// where git keeps its ignore files meets.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves a temporary directory it has just made, and writes the sides it merges"
)]
fn a_merge_asked_to_stop_while_a_page_is_judged_is_interrupted() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let top = guard.path().canonicalize()?;
    let root = top.join("wiki");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    for side in ["base", "ours", "theirs"] {
        fs::write(top.join(side), "# page\n")?;
    }
    let vars = support::vars(&top.join("home"), support::path());
    let git = Git::new(vars.clone());
    let pathname = root.join("page.md");
    let files = MergeFiles {
        base: &top.join("base"),
        ours: &top.join("ours"),
        theirs: &top.join("theirs"),
        marker_size: OsStr::new("7"),
        pathname: pathname.as_os_str(),
    };
    let environment = MergeEnvironment {
        env: &vars,
        git: &git,
        tzpath: &[],
        cwd: Some(&top),
    };
    let merged = merge::merge(files, environment, Context::new(&STOPPED));
    assert!(
        matches!(merged, Err(RunChildError::Interrupted(_))),
        "{merged:?}"
    );
    Ok(())
}
