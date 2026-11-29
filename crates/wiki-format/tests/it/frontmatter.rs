//! Tests for a frontmatter block and a strict reader's view of one.

use wiki_format::Block;
use wiki_format::BlockKind;
use wiki_format::Field;
use wiki_format::FieldValue;
use wiki_format::Frontmatter;
use wiki_format::Scalar;
use wiki_format::ScalarStyle;

/// Checks that a block holds what a file does, with nothing normalized: a
/// mark before the fence, the line endings and the spaces at a line's end.
/// Two blocks are equal when their texts are.
#[test]
fn frontmatter_holds_its_text_byte_for_byte() {
    let text = "\u{feff}---\r\nname: page  \r\n---";
    let block = Frontmatter::new(text);
    assert_eq!(block.as_str(), text);
    assert_eq!(block.clone(), block);
    assert_eq!(Frontmatter::new(text), block);
    assert_ne!(block, Frontmatter::new("---\nname: page\n---"));
}

/// Checks that a lookup tells a scalar from a collection, and both from a key
/// the block does not hold.
#[test]
fn block_field_tells_a_scalar_a_collection_and_an_absent_key() {
    let name = Scalar {
        text: "page".to_owned(),
        style: ScalarStyle::Plain,
        tag: "tag:yaml.org,2002:str".to_owned(),
    };
    let block = Block {
        kind: BlockKind::Mapping,
        fields: vec![
            Field {
                key: "name".to_owned(),
                value: FieldValue::Scalar(name.clone()),
            },
            Field {
                key: "tags".to_owned(),
                value: FieldValue::Collection,
            },
        ],
        issues: Vec::new(),
        keys: Vec::new(),
        aliased: false,
    };
    assert_eq!(block.field("name"), Some(&FieldValue::Scalar(name)));
    assert_eq!(block.field("tags"), Some(&FieldValue::Collection));
    assert_eq!(block.field("desc"), None);
}
