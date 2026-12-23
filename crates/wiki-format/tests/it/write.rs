//! Repair, initial values and edits to an existing block.

use test_case::test_case;
use wiki_format::Frontmatter;
use wiki_format::RepairError;
use wiki_format::RepairOptions;
use wiki_format::build_frontmatter;
use wiki_format::repair_breaks_frontmatter;

use crate::support::TestResult;

/// The options for a full repair of a page.
const REPAIR: RepairOptions = RepairOptions {
    category: true,
    title: true,
    order: true,
};

/// Checks that whole fields move in schema order, including comments and custom keys in source order.
#[test]
fn repair_preserves_authored_fields_and_fills_only_blanks() -> TestResult {
    let original = Frontmatter::new(concat!(
        "---\n# page\n",
        "z.note: keep\n",
        "other key: stays here\n",
        "updated: old\n",
        "sources:\n- https://example.com\n",
        "category: Tea\n\n",
        "name: | # path\n  stale\n  # stale too\n# keep\n",
        "a-note: 'also mine'\n",
        "tags: [hot,\n\n  green]\n",
        "title: 'One\n\ncup'\n",
        "created: '' # first\n",
        "desc: # fill\n  # later\n",
        "... # end\n# tail\n---",
    ));
    let expected = concat!(
        "---\n# page\n",
        "name: tea # path\n# keep\n",
        "title: 'One\n\ncup'\n",
        "desc: ... # fill\n  # later\n",
        "category: Tea\n",
        "tags: [hot,\n\n  green]\n",
        "sources:\n- https://example.com\n",
        "z.note: keep\n",
        "other key: stays here\n",
        "a-note: 'also mine'\n",
        "created: now # first\n",
        "updated: old\n",
        "... # end\n# tail\n---",
    );
    let repaired = original.repair("tea", "now", REPAIR)?;
    assert_eq!(repaired.as_str(), expected);
    assert!(repaired.issues().is_empty(), "{:?}", repaired.issues());
    assert!(!repair_breaks_frontmatter(&original, &repaired)?);
    assert_eq!(repaired.repair("tea", "later", REPAIR)?.as_str(), expected);
    Ok(())
}

/// Checks that removing stray blank lines preserves paragraph breaks, spaces and chomped newlines.
#[test_case("desc: plain\n\n  second"; "plain paragraphs")]
#[test_case("desc: |2\n  first\n    "; "spaces beyond explicit indentation")]
#[test_case("desc: |\n  first\n    "; "spaces beyond inferred indentation")]
#[test_case("desc: |+\n  first\n\n"; "literal trailing breaks")]
#[test_case("custom: |+\n  \u{a0}first\n  second\n"; "literal starting with a nonbreaking space")]
#[test_case("custom: >\n  \u{a0}"; "nonbreaking space as folded content")]
#[test_case("custom:\n  |+\n    first\n\n"; "indented literal header")]
#[test_case("custom: # note\n  >+\n    first\n\n"; "indented folded header")]
#[test_case("custom:\n- a: |\n    first\n  b: |+\n    second\n\n"; "sibling in a sequence")]
#[test_case("custom:\n- a: |2\n    first\n  b: |+\n    second\n\n"; "explicit item indentation")]
#[test_case("sources:\n- note: >+\n    first\n\n"; "nested folded trailing breaks")]
#[test_case("desc: \"left\n\nright\""; "quoted paragraph")]
fn blank_lines_within_a_value_belong_to_its_author(field: &str) {
    let page = Frontmatter::new(format!("---\n\n{field}\nname: x\n\n---"));
    assert_eq!(
        page.strip_blank_lines().as_str(),
        format!("---\n{field}\nname: x\n---")
    );
}

/// Checks that a reset removes only leading placeholders and keeps their comments with the page.
#[test]
fn resets_reveal_the_next_authored_value() -> TestResult {
    let page = Frontmatter::new(concat!(
        "---\nname: old\n",
        "title: null # request\n  # reason\n",
        "title:\n",
        "title: 'null'\n",
        "category: null # clear\n",
        "desc: null\n---",
    ));
    assert_eq!(page.title()?, "");
    let repaired = page.repair("p", "now", REPAIR)?;
    assert_eq!(
        repaired.as_str(),
        "---\nname: p\n# request\n# reason\ntitle: 'null'\n# clear\ndesc: null\ncreated: now\nupdated: now\n---"
    );
    assert_eq!(repaired.title()?, "null");
    assert_eq!(repaired.category()?, "");
    assert_eq!(repaired.desc()?.as_deref(), Some("null"));
    Ok(())
}

/// Checks that a new name keeps the comments outside the old name, whatever its scalar style.
#[test_case("rock-'n-roll"; "apostrophe after a dash")]
#[test_case("!!str tea,\"coffee"; "double quote after a comma")]
#[test_case("tea\u{a0}#leaf"; "hash after a nonbreaking space")]
#[test_case("'tea # leaf'"; "hash inside quotes")]
fn replacing_a_name_keeps_only_its_comments(name: &str) -> TestResult {
    let page = Frontmatter::new(format!(
        "---\nname: {name} # note\n# keep\ndesc: Good.\n---"
    ));
    assert!(page.issues().is_empty(), "{:?}", page.issues());
    let repaired = page.repair("p", "now", REPAIR)?;
    assert_eq!(
        repaired.as_str(),
        "---\nname: p # note\n# keep\ndesc: Good.\ncreated: now\nupdated: now\n---"
    );
    assert_eq!(repaired.repair("p", "later", REPAIR)?, repaired);
    Ok(())
}

/// Checks that comments after continued values survive filling, removal and replacement.
#[test]
fn comments_after_continued_values_survive_repair() -> TestResult {
    let page = Frontmatter::new(concat!(
        "---\nname: rock\n  'n roll # rename\n",
        "title:\n  null # reset\n",
        "desc:\n  '' # pending\n",
        "updated: 'old\n  # part of the value' # note\n---"
    ));
    let repaired = page.repair("p", "now", REPAIR)?.restamp_updated("now")?;
    assert_eq!(
        repaired.as_str(),
        concat!(
            "---\nname: p\n  # rename\n# reset\n",
            "desc: ...\n  # pending\n",
            "created: now\nupdated: now\n  # note\n---"
        )
    );
    assert!(repaired.issues().is_empty(), "{:?}", repaired.issues());
    assert_eq!(repaired.repair("p", "later", REPAIR)?, repaired);
    Ok(())
}

/// Checks that replacing a block scalar keeps only comments outside its body.
#[test_case("|"; "inferred indentation")]
#[test_case("\n  >2"; "explicit indentation below the key")]
fn a_dedented_comment_follows_the_replacement(header: &str) -> TestResult {
    let page = Frontmatter::new(format!(
        "---\nupdated: {header}\n  \u{a0}old\n  # text\n # note\n---"
    ));
    assert_eq!(
        page.restamp_updated("now")?.as_str(),
        "---\nupdated: now\n # note\n---"
    );
    Ok(())
}

/// Checks that title and category text resembling a reset stays literal across repair.
#[test_case("!!str null", "null"; "tagged text")]
#[test_case("|\n  null", "null"; "block scalar")]
#[test_case("Null", "Null"; "capitalized")]
#[test_case("NULL", "NULL"; "uppercase")]
#[test_case("~", "~"; "tilde")]
#[test_case("null\n  null", "null null"; "continued plain text")]
fn only_plain_lowercase_null_resets_a_field(value: &str, expected: &str) -> TestResult {
    let text = format!(
        "---\nname: p\ntitle: {value}\ndesc: D.\ncategory: {value}\ncreated: c\nupdated: u\n---"
    );
    let page = Frontmatter::new(text.as_str());
    assert_eq!(page.title()?, expected);
    assert_eq!(page.category()?, expected);
    assert_eq!(page.repair("p", "later", REPAIR)?.as_str(), text);
    Ok(())
}

/// Checks that aliases stay after their anchors and keep working when a blank description is filled.
#[test]
fn an_alias_prevents_reordering() -> TestResult {
    let page = Frontmatter::new("---\ncustom: &t Tea\ntitle: *t\ndesc: &d # fill\ncopy: *d\n---");
    let repaired = page.repair("p", "now", REPAIR)?;
    assert_eq!(
        repaired.as_str(),
        "---\ncustom: &t Tea\ntitle: *t\ndesc: &d ... # fill\ncopy: *d\nname: p\ncreated: now\nupdated: now\n---"
    );
    assert_eq!(repaired.title()?, "Tea");
    assert_eq!(repaired.read_field("copy")?.as_deref(), Some("..."));
    assert!(!repair_breaks_frontmatter(&page, &repaired)?);
    Ok(())
}

/// Checks that refreshing a name and filling blank fields preserve the keys and their aliases.
#[test]
fn repair_keeps_anchors_on_generated_keys() -> TestResult {
    let page = Frontmatter::new(concat!(
        "---\n&n name: old # path\n&d desc: &text ''\n",
        "!<tag:yaml.org,2002:str> &c 'created': # first\n&u updated:\n",
        "columns: [*n, *d, *c, *u]\ncopy: *text\n---"
    ));
    let repaired = page.repair("p", "now", REPAIR)?;
    assert_eq!(
        repaired.as_str(),
        concat!(
            "---\n&n name: p # path\n&d desc: &text ...\n",
            "!<tag:yaml.org,2002:str> &c 'created': now # first\n&u updated: now\n",
            "columns: [*n, *d, *c, *u]\ncopy: *text\n---"
        )
    );
    assert!(!repair_breaks_frontmatter(&page, &repaired)?);
    assert_eq!(repaired.repair("p", "later", REPAIR)?, repaired);
    Ok(())
}

/// Checks that the safety check protects structure folded into owned fields, including tags and items.
#[test_case("name: !t \"p\nk: v\"", true; "key in a tagged name")]
#[test_case("!<tag:yaml.org,2002:str> &k name: 'p\nk: v'\ncopy: *k", true; "tagged name key")]
#[test_case("created: 'p\n- item'", true; "item in a stamp")]
#[test_case("name: &x n\ntitle: *x", true; "rewrite would orphan an alias")]
#[test_case("name: &x n\ntitle: *x\nkey: a\nkey: b", true; "duplicate and orphaned alias")]
#[test_case("name: \"p\n  two\"\n#k: v", false; "marker after a closing quote")]
#[test_case("name: [bad", false; "malformed name repaired")]
#[test_case("desc: unfinished: list", false; "existing error in authored text")]
fn the_repair_guard_detects_unsafe_edits(fields: &str, unsafe_edit: bool) -> TestResult {
    let before = Frontmatter::new(format!("---\n{fields}\n---"));
    let after = before.repair("p", "now", REPAIR)?;
    assert_eq!(
        repair_breaks_frontmatter(&before, &after)?,
        unsafe_edit,
        "{after:?}"
    );
    Ok(())
}

/// Checks that restoring valid YAML must keep custom fields and expose each generated key.
#[test]
fn a_valid_replacement_can_still_lose_fields() -> TestResult {
    let before = Frontmatter::new("---\nname: [bad\ntitle: null\nnote: mine\n---");
    let missing = Frontmatter::new("---\nname: p\ndesc: D.\ncreated: c\nupdated: u\n---");
    let folded =
        Frontmatter::new("---\nname: p\ndesc: D.\nnote: 'mine\ncreated: c'\nupdated: u\n---");
    let kept = Frontmatter::new("---\nname: p\ndesc: D.\nnote: mine\ncreated: c\nupdated: u\n---");
    assert!(repair_breaks_frontmatter(&before, &missing)?);
    assert!(repair_breaks_frontmatter(&before, &folded)?);
    assert!(!repair_breaks_frontmatter(&before, &kept)?);
    Ok(())
}

/// Checks that repeated byte order marks disappear only at the start of frontmatter lines.
#[test]
fn repair_leaves_interior_marks_and_the_body_alone() -> TestResult {
    let text = concat!(
        "---\n\u{feff}\u{feff}desc: Keep \u{feff}this.\n",
        "\u{feff}\u{feff}\u{feff}title: Page\n---\n\n\u{feff}\u{feff}Body."
    );
    let (block, body) = wiki_format::parse_page(text);
    let repaired = block.expect("closed block").repair("p", "now", REPAIR)?;
    assert_eq!(
        wiki_format::render_page(&repaired, body),
        "---\nname: p\ntitle: Page\ndesc: Keep \u{feff}this.\ncreated: now\nupdated: now\n---\n\n\u{feff}\u{feff}Body."
    );
    assert_eq!(repaired.repair("p", "later", REPAIR)?, repaired);
    Ok(())
}

/// Checks that a restamp replaces a whole continued value and retains its anchor, comments and tail.
#[test_case("\n"; "LF")]
#[test_case("\r\n"; "CRLF")]
fn restamping_an_anchored_field_changes_only_its_value(eol: &str) -> TestResult {
    let head = "---\nname: café\nupdated: &when ";
    let tail = "\u{feff}\u{feff}# Keep\ncopy: *when\n\u{feff}\u{feff}...\n\u{feff}# tail\n---";
    let before = format!("{head}| # time\n  stale\n{tail}").replace('\n', eol);
    let expected = format!("{head}'2026: O''Brien\\01' # time\n{tail}").replace('\n', eol);
    let after = Frontmatter::new(before).restamp_updated("2026: O'Brien\\01")?;
    assert_eq!(after.as_str(), expected);
    assert_eq!(
        after.read_field("copy")?.as_deref(),
        Some("2026: O'Brien\\01")
    );
    Ok(())
}

/// Checks that an unrelated YAML error still allows replacing the existing marked stamp in place.
#[test]
fn fallback_finds_a_marked_stamp() -> TestResult {
    let page = Frontmatter::new("---\nname: [page\n\u{feff}\u{feff}updated: old\n---");
    let updated = page.restamp_updated("today")?;
    assert_eq!(updated.as_str(), "---\nname: [page\nupdated: today\n---");
    Ok(())
}

/// Checks that writers report an incomplete last field instead of appending another copy.
#[test]
fn an_open_final_field_names_the_key_that_cannot_be_edited() {
    for key in ["name", "desc", "created", "updated", "title", "category"] {
        let page = Frontmatter::new(format!("---\nk: v\n{key}:"));
        let error = Err(RepairError::NoKeyLine(key.to_owned()));
        assert_eq!(page.repair("p", "now", REPAIR), error, "{key}");
        if matches!(key, "created" | "updated") {
            assert_eq!(page.restamp(key, "now"), error);
            assert_eq!(page.fill_stamp(key, "now", None), error);
        }
    }
}

/// Checks that a fresh multiline description preserves first-line indentation and escapes controls.
#[test_case("  Leading\nLine.", "|2\n    Leading\n  Line."; "initial spaces")]
#[test_case("\tLeading\nLine.", "|2\n  \tLeading\n  Line."; "initial tab")]
#[test_case("First\n---\nLast.", "|\n  First\n  ---\n  Last."; "embedded fence")]
#[test_case("First\n\u{2028}Last.", "\"First\\n\\LLast.\""; "escaped line separator")]
fn fresh_descriptions_read_back_with_their_line_breaks(desc: &str, written: &str) -> TestResult {
    let page = build_frontmatter("O'Brien: #1", "then", "now", desc);
    assert_eq!(
        page.as_str(),
        format!(
            "---\nname: 'O''Brien: #1'\ndesc: {written}\ntags: []\nsources: []\ncreated: then\nupdated: now\n---"
        )
    );
    assert!(page.issues().is_empty(), "{:?}", page.issues());
    assert_eq!(page.desc()?.as_deref(), Some(desc));
    Ok(())
}
