//! The fields a page exposes to the index, search and lint.

use test_case::test_case;
use wiki_format::BlockKind;
use wiki_format::Frontmatter;
use wiki_format::IssueCause;
use wiki_format::LineKey;
use wiki_format::ReadFieldError;

use crate::support::TestResult;

/// Checks that a mapping without editable key lines still supplies its description.
#[test_case("{desc: Read me., tags: [tea]}", None; "flow root")]
#[test_case("  desc: Read me.\n  tags: [tea]", None; "indented root")]
#[test_case("<<: {name: old}\ndesc: Read me.\ntags: [tea]", Some("[tea]"); "merge key")]
fn reading_a_mapping_does_not_require_editable_keys(body: &str, tags: Option<&str>) -> TestResult {
    let page = Frontmatter::new(format!("---\n{body}\n---"));
    assert!(page.is_unaddressable());
    assert_eq!(page.desc()?.as_deref(), Some("Read me."));
    assert!(page.is_collection_field("tags"));
    assert_eq!(page.read_field("tags")?.as_deref(), tags);
    Ok(())
}

/// Checks that a key inside a list cannot masquerade as a page field.
#[test_case("# reserved", BlockKind::Empty; "comments only")]
#[test_case("just a sentence", BlockKind::NonMapping; "sentence")]
#[test_case("- name: sample\n  desc: Item.", BlockKind::NonMapping; "list of records")]
fn an_empty_or_nonmapping_body_has_no_fields(body: &str, kind: BlockKind) -> TestResult {
    let page = Frontmatter::new(format!("---\n{body}\n---"));
    assert_eq!(page.block().kind, kind);
    assert_eq!(page.is_nonmapping(), kind == BlockKind::NonMapping);
    assert_eq!(page.name()?, None);
    assert_eq!(page.desc()?, None);
    Ok(())
}

/// Checks that headings and labels occupy one line while descriptions keep their paragraphs.
#[test]
fn scalar_fields_keep_their_intended_breaks() -> TestResult {
    let page = Frontmatter::new(concat!(
        "---\n",
        "name: |\n  café\n  menu\n",
        "title: \"Tea\\r\\n  for two\"\n",
        "category:\n  Hot\n  drinks\n",
        "desc: >+\n  A cup\n  of tea.\n\n  No sugar.\n\n",
        "---",
    ));
    assert_eq!(page.name()?.as_deref(), Some("café menu"));
    assert_eq!(page.title()?, "Tea for two");
    assert_eq!(page.category()?, "Hot drinks");
    assert_eq!(page.desc()?.as_deref(), Some("A cup of tea.\nNo sugar."));
    Ok(())
}

/// Checks that a damaged neighbor does not hide folded text, quoted hashes or the following key.
#[test]
fn malformed_yaml_falls_back_to_the_authored_lines() -> TestResult {
    let page = Frontmatter::new(concat!(
        "---\n",
        "note: apple: pear\n",
        "\u{feff}\u{feff}title: 'Bob''s #1' # ignore\n",
        "\u{feff}\u{feff}desc: >-\n  First\n  paragraph.\n\n  Second.\n",
        "category: rock 'n roll # ignore\n",
        "tags: [\"black\n  # tea\", # outside\n  green]\n",
        "name: next\n",
        "---",
    ));
    let findings: Vec<_> = page
        .issues()
        .iter()
        .map(|issue| (issue.cause, issue.line))
        .collect();
    assert_eq!(findings, [(IssueCause::Parse, 2)]);
    assert_eq!(page.read_field("note")?.as_deref(), Some("apple: pear"));
    assert_eq!(page.title()?, "Bob's #1");
    assert_eq!(page.desc()?.as_deref(), Some("First paragraph.\nSecond."));
    assert_eq!(page.category()?, "rock 'n roll");
    assert_eq!(
        page.read_field("tags")?.as_deref(),
        Some("[\"black # tea\", green]")
    );
    assert_eq!(page.name()?.as_deref(), Some("next"));
    Ok(())
}

/// Checks that the fallback reader stops at the next field even without a closing quote or bracket.
#[test_case("\"a\n  b", "\"a b"; "unclosed quote")]
#[test_case("\"a\n  b\" tail", "\"a b\" tail"; "quote inside the text")]
#[test_case("[a,", "[a,"; "open collection")]
#[test_case("\n  \"a # b\" # c", "a # b"; "quote below a bare key")]
#[test_case("|2\n   x\n  y\n z", "x\ny"; "literal with explicit indentation")]
#[test_case("> inline.", "inline."; "text on the indicator line")]
#[test_case("'Bob's #1' # c", "Bob's #1"; "apostrophe inside quotes")]
fn an_incomplete_description_keeps_its_own_text(value: &str, expected: &str) -> TestResult {
    let page = Frontmatter::new(format!("---\ndesc: {value}\nname: next\nbroken: [\n---"));
    assert_eq!(page.desc()?.as_deref(), Some(expected));
    assert_eq!(page.name()?.as_deref(), Some("next"));
    Ok(())
}

/// Checks that only a comment after plain text cuts a description short.
#[test_case("Kiwi\n  fruit # cut.", "Kiwi fruit", true; "comment in a continuation")]
#[test_case("'Kiwi # fruit'", "Kiwi # fruit", false; "quoted hash")]
#[test_case("Kiwi\n\u{feff}\u{feff}  # cut.", "Kiwi", false; "marked comment line")]
#[test_case("Kiwi#1.", "Kiwi#1.", false; "hash within a word")]
fn a_comment_can_end_a_plain_description(value: &str, text: &str, cut: bool) -> TestResult {
    let page = Frontmatter::new(format!("---\ndesc: {value}\n---"));
    assert_eq!(page.desc()?.as_deref(), Some(text));
    assert_eq!(page.comment_cuts_desc(), cut);
    Ok(())
}

/// Checks that double quotes decode escapes and lint sees each control once before text cleanup.
#[test]
fn decoded_controls_keep_their_order() -> TestResult {
    let page = Frontmatter::new(concat!(
        "---\n",
        "desc: \"\\frac\\0b\\f\\r\\nend.\"\n",
        "title: '\\frac'\n",
        "---",
    ));
    assert_eq!(page.quoted_controls("desc"), ['\x0c', '\0', '\r', '\n']);
    assert_eq!(page.desc()?.as_deref(), Some("\x0cracb\x0c\nend."));
    assert!(page.quoted_controls("title").is_empty());
    assert_eq!(page.title()?, "\\frac");
    Ok(())
}

/// Checks that collections contribute their items to search, with no anchors or comments.
#[test]
fn collection_fields_keep_quoted_comments_and_drop_other_comments() -> TestResult {
    let page = Frontmatter::new(concat!(
        "---\n",
        "tags: &list [tea, 'ice\n  # cold', # skip\n  chai]\n",
        "\u{feff}\u{feff}# private\n",
        "desc:\n  topic: tea\n",
        "---",
    ));
    assert!(page.is_collection_field("desc"));
    assert_eq!(page.desc()?.as_deref(), Some("topic: tea"));
    assert_eq!(
        page.read_field("tags")?.as_deref(),
        Some("[tea, 'ice # cold', chai]")
    );
    Ok(())
}

/// Checks that an incomplete collection fails explicitly when its key has no closing line break.
#[test]
fn an_unterminated_last_collection_reports_its_key() {
    let page = Frontmatter::new("---\ntags: [tea]");
    assert_eq!(
        page.read_field("tags"),
        Err(ReadFieldError::NoKeyLine("tags".to_owned()))
    );
}

/// Checks that search can strip a composed key while keeping a key-shaped continuation intact.
#[test]
fn search_reads_each_line_with_its_own_key() {
    let page = Frontmatter::new("---\n'Bob''s key': &t 'Tea #1' # skip\ndesc: \"a\nname: b\"\n---");
    let lines = page.line_keys();
    assert_eq!(
        lines.into_iter().collect::<Vec<_>>(),
        [(2, "Bob's key"), (3, "desc")]
    );
    assert_eq!(
        wiki_format::field_value(
            "'Bob''s key': &t 'Tea #1' # skip",
            LineKey::Composed("Bob's key")
        ),
        "Tea #1"
    );
    assert_eq!(
        wiki_format::field_value("name: b\"", LineKey::Unkeyed),
        "name: b\""
    );
}

/// Checks that a maximum-length Unicode key works both as YAML and in the fallback grammar.
#[test]
fn a_simple_key_can_have_1024_four_byte_characters() -> TestResult {
    let key = "😀".repeat(1024);
    let line = format!("{key}: v");
    let page = Frontmatter::new(format!("---\n{line}\n---"));
    assert!(page.issues().is_empty(), "{:?}", page.issues());
    assert_eq!(page.read_field(&key)?.as_deref(), Some("v"));
    assert_eq!(page.read_field_lines(&key).as_deref(), Some("v"));
    assert_eq!(
        wiki_format::field_value(&line, LineKey::Composed(&key)),
        "v"
    );
    Ok(())
}
