//! Tests for the line grammar: what the function differential cannot show.
//!
//! The differential holds each function to v1 on drawn lines, as positions
//! counted in code points, so these tests pin the rest: that no line makes a
//! function panic, and that every position a function returns is a byte
//! offset on a character boundary, at the quote that closes the scalar.

use proptest::prelude::*;
use wiki_format::Comments;
use wiki_format::FlowDepth;
use wiki_format::Nulls;
use wiki_format::Quote;

/// Returns the pieces a drawn line is made of: the quotes, brackets, comments,
/// anchors, tags and colons the grammar reads, characters of every width in
/// UTF-8, and whatever else a line holds.
fn line() -> impl Strategy<Value = String> {
    let marks = vec![
        "'", "''", "\"", "\\", "\\\"", "[", "]", "{", "}", ",", ":", ": ", "#", " #", "&a ", "!t ",
        "- ", "? ", " ", "\t", "|", ">", "...", "null",
    ];
    let others = vec!["a", "\u{e9}", "\u{4e2d}", "\u{1f600}", "\u{a0}", "\u{3000}"];
    let piece = prop_oneof![
        4 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>()
            .prop_filter("a line holds no newline", |c| *c != '\n')
            .prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..16).prop_map(|pieces| pieces.concat())
}

/// Returns the quotes a line above may leave open.
fn quote() -> impl Strategy<Value = Option<Quote>> {
    prop::sample::select(vec![None, Some(Quote::Single), Some(Quote::Double)])
}

/// Checks that `at` is a character boundary of `line` where the character
/// `quote` stands.
fn closes(line: &str, at: Option<usize>, quote: char) -> Result<(), TestCaseError> {
    if let Some(at) = at {
        prop_assert!(line.is_char_boundary(at), "{at} in {line:?}");
        prop_assert_eq!(
            line[at..].chars().next(),
            Some(quote),
            "{} in {:?}",
            at,
            line
        );
    }
    Ok(())
}

proptest! {
    /// Checks that a quote closes at a character boundary, wherever in a
    /// line the scalar opens, that the readers of a line take any line, and
    /// that the bounded walk is the walk until it nests past its bound.
    #[test]
    fn no_line_panics_and_every_close_is_a_boundary(line in line(), quote in quote()) {
        for (start, opening) in line.char_indices() {
            closes(&line, wiki_format::closing_quote(&line, start), opening)?;
            closes(&line, wiki_format::flow_close(&line, start), opening)?;
        }
        prop_assert_eq!(wiki_format::closing_quote(&line, line.len()), None);
        if let Some(opening) = line.chars().next() {
            closes(&line, wiki_format::quote_close(&line), opening)?;
        }
        wiki_format::uncommented(&line, quote);
        wiki_format::line_value(&line);
        wiki_format::key_of(&line);
        wiki_format::fold_lines(&line);
        let from = FlowDepth { depth: 1, quote };
        let walked = wiki_format::flow_depth(&line, from);
        let bounded = wiki_format::flow_depth_bounded(&line, from, 1);
        let stopped = FlowDepth { depth: 2, quote: None };
        prop_assert!(bounded == walked || bounded == stopped, "{bounded:?} and {walked:?}");
    }

    /// Checks that the readers of a field take any key line that holds a
    /// colon, with any body, that the end of a block is one of its lines, and
    /// that the first line of a text with no opening fence is never its end.
    #[test]
    fn no_field_panics(key_line in line(), body in line()) {
        let indicator = format!("k:{key_line}");
        let body = format!("{body}\n  {key_line}\n# c\n");
        wiki_format::properties(&indicator);
        wiki_format::is_valueless(&indicator, &body, Nulls::Blank);
        wiki_format::is_valueless(&indicator, &body, Nulls::Null);
        wiki_format::field_comments(&indicator, &body);
        wiki_format::comment_lines(&body, Comments::Unindented);
        wiki_format::collection_text(&format!("{indicator}\n{body}"));
        let block = format!("---\n{indicator}\n{body}...\n{key_line}\n---");
        let lines: Vec<&str> = block.split('\n').collect();
        prop_assert!(wiki_format::end_line(&lines) < lines.len());
        // A text with no opening fence walks its comments up to the first
        // line, which ends no document and is no comment the walk passes.
        let ended = format!("...\n#{key_line}\n  # c\n{key_line}");
        let comments = format!("# a\n#{key_line}\n# b");
        for opened in [ended, comments] {
            let lines: Vec<&str> = opened.split('\n').collect();
            prop_assert_eq!(wiki_format::end_line(&lines), lines.len() - 1);
        }
    }
}
