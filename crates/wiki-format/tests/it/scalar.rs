//! Quoting a scalar for a page and reading it back.

use proptest::prelude::*;
use wiki_format::Block;
use wiki_format::FieldValue;
use wiki_format::quote;
use wiki_format::unquote;

/// Checks the boundary between plain scalars, quoting for YAML structure and escaping controls.
#[test]
fn quoting_protects_text_a_reader_could_misinterpret() {
    for (text, written) in [
        ("rock 'n roll", "rock 'n roll"),
        ("https://example.com/a#b", "https://example.com/a#b"),
        ("2000-02-29", "'2000-02-29'"),
        ("2026-2-4", "'2026-2-4'"),
        ("09", "'09'"),
        ("0o12", "'0o12'"),
        ("1e9", "'1e9'"),
        ("1900-02-29", "'1900-02-29'"),
        ("a: b", "'a: b'"),
        ("ends:", "'ends:'"),
        ("Bob's #1", "'Bob''s #1'"),
        ("- list", "'- list'"),
        ("[tea]", "'[tea]'"),
        ("*alias", "'*alias'"),
        (" space ", "' space '"),
        ("a\tb", "'a\tb'"),
        ("a\n\"b\\c\"\u{1f}", "\"a\\n\\\"b\\\\c\\\"\\u001f\""),
    ] {
        assert_eq!(quote(text), written, "{text:?}");
    }
}

/// Checks that a fallback read decodes valid escapes without losing unrecognized source text.
#[test]
fn fallback_keeps_invalid_escapes_literal() {
    let text = r#""\x41\u00e9\U0001f331\q\uD800\U00110000""#;
    assert_eq!(unquote(text), r"Aé🌱\q\uD800\U00110000");
}

proptest! {
    /// Checks that both the strict YAML reader and the fallback recover arbitrary scalar text.
    #[test]
    fn both_readers_recover_a_written_scalar(value in prop::collection::vec(any::<char>(), 0..48)) {
        let text: String = value.into_iter().collect();
        let quoted = quote(&text);
        prop_assert_eq!(unquote(&quoted), text.as_str());
        let block = Block::compose(&format!("value: {quoted}"));
        let Some(FieldValue::Scalar(scalar)) = block.field("value") else {
            return Err(TestCaseError::fail(format!("{quoted:?}: {:?}", block.issues)));
        };
        prop_assert_eq!(&scalar.text, &text);
        prop_assert_eq!(&scalar.tag, "tag:yaml.org,2002:str");
    }
}
