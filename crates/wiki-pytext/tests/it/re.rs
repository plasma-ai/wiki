//! Tests for the regex gateway: Python's patterns, run on native engines as
//! Python runs them.
//!
//! Each expected answer is what CPython 3.14's `re` gives. The function
//! differential holds the gateway to the oracle's interpreter on drawn cases;
//! these tests pin the rules by name.

use std::sync::LazyLock;
use std::thread;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::re;
use wiki_pytext::re::CompileError;
use wiki_pytext::re::Construct;
use wiki_pytext::re::Flags;
use wiki_pytext::re::InvalidReplacementError;
use wiki_pytext::re::ParseWarningKind;
use wiki_pytext::re::Pattern;
use wiki_pytext::re::Replacement;

use crate::support::TestResult;

/// A pattern built once and shared between threads, as a static of the
/// engine is.
static HEADING: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"^(#+) +\b(\w+)$", Flags::default()).expect("the pattern should compile")
});

/// Checks that a search finds the match Python's finds, with the text of
/// each group, on the rules where Python's `re` and the native engines part:
/// its word, digit and space classes, `\b` from its word class, `$` before a
/// final newline, its case folding, and its flags.
#[test_case(r"(?P<word>\w+)", "", "n² + é", Some(&[Some("n²"), Some("n²")]); "word class")]
#[test_case(r"\bn\b", "", "n² n", Some(&[Some("n")]); "boundary of the word class")]
#[test_case(r"\d+", "", "٣4", Some(&[Some("٣4")]); "digit class")]
#[test_case(r"\s+", "", "a\x1c\u{85}b", Some(&[Some("\x1c\u{85}")]); "space class")]
#[test_case(r"[^\W\d]+", "", "1ab2", Some(&[Some("ab")]); "class of negated classes")]
#[test_case(r"foo$", "", "foo\n", Some(&[Some("foo")]); "dollar before a final newline")]
#[test_case(r"foo$", "", "foo\n\n", None; "dollar before another newline")]
#[test_case(r"a\Z", "", "a\n", None; "end of the text")]
#[test_case(r"^b", "m", "a\nb", Some(&[Some("b")]); "multiline")]
#[test_case(r"k", "i", "\u{212a}", Some(&[Some("\u{212a}")]); "kelvin sign under ignore case")]
#[test_case(r"ſ+", "i", "sS", Some(&[Some("sS")]); "long s under ignore case")]
#[test_case(r"a.b", "", "a\nb", None; "dot")]
#[test_case(r"a.b", "s", "a\nb", Some(&[Some("a\nb")]); "dot under dotall")]
#[test_case(r" a b # c", "x", "ab", Some(&[Some("ab")]); "verbose")]
#[test_case(r"(?<=a)b", "", "ab", Some(&[Some("b")]); "lookbehind")]
#[test_case(r"(a+)\1", "", "aaaaa", Some(&[Some("aaaa"), Some("aa")]); "backreference")]
#[test_case(r"(a)|b", "", "b", Some(&[Some("b"), None]); "group that takes no part")]
fn search_finds_what_python_finds(
    pattern: &str,
    flags: &str,
    text: &str,
    expected: Option<&[Option<&str>]>,
) -> TestResult {
    let pattern = Pattern::new(pattern, letters(flags))?;
    let found = pattern.search(text).map(|matched| {
        (0..=pattern.groups())
            .map(|group| matched.get(group))
            .collect::<Vec<_>>()
    });
    assert_eq!(found.as_deref(), expected);
    assert_eq!(pattern.is_match(text), expected.is_some());
    assert_eq!(pattern.try_is_match(text)?, expected.is_some());
    Ok(())
}

/// Checks that a match at the start, and one over the whole text, are
/// Python's: `fullmatch` tries every way to cover the text.
#[test]
fn match_and_fullmatch_are_anchored_as_python_anchors_them() -> TestResult {
    let pattern = Pattern::new("a|ab", Flags::default())?;
    assert_eq!(
        pattern.match_start("ab").map(|matched| matched.range()),
        Some(0..1)
    );
    assert_eq!(
        pattern.fullmatch("ab").map(|matched| matched.range()),
        Some(0..2)
    );
    assert_eq!(
        pattern.try_fullmatch("abc")?.map(|matched| matched.range()),
        None
    );
    assert!(
        Pattern::new("b", Flags::default())?
            .match_start("ab")
            .is_none()
    );
    Ok(())
}

/// Checks that the operations that step through a text step as Python's do:
/// an empty match counts, also straight after another match, and after one
/// the next match starts at the same place only if it is not empty.
#[test]
fn stepping_through_a_text_is_pythons() -> TestResult {
    let stars = Pattern::new("x*", Flags::default())?;
    assert_eq!(
        stars.sub(&Replacement::new("-", &stars)?, "abxd"),
        "-a-b--d-"
    );
    let pieces = stars.split("axbc");
    assert_eq!(
        pieces,
        [
            Some(""),
            Some("a"),
            Some(""),
            Some("b"),
            Some("c"),
            Some("")
        ]
    );
    let boundary = Pattern::new(r"\b", Flags::default())?;
    let starts: Vec<usize> = boundary
        .finditer("a b")
        .map(|matched| matched.start())
        .collect();
    assert_eq!(starts, [0, 1, 2, 3]);
    Ok(())
}

/// Checks the lists of `split` and `findall` for a pattern with groups: a
/// group that took no part is `None` in `split` and empty in `findall`,
/// whose list is flat.
#[test]
fn split_and_findall_give_the_groups_of_each_match() -> TestResult {
    let pattern = Pattern::new("(-)|x", Flags::default())?;
    assert_eq!(
        pattern.split("a-bxc"),
        [Some("a"), Some("-"), Some("b"), None, Some("c")]
    );
    let pattern = Pattern::new("(a)(b)?", Flags::default())?;
    assert_eq!(pattern.findall("aab"), ["a", "", "a", "b"]);
    let words = Pattern::new(r"\w+", Flags::default())?;
    assert_eq!(words.findall("é n² _"), ["é", "n²", "_"]);
    Ok(())
}

/// Checks that a replacement reads Python's references to a group, and that
/// one Python rejects is rejected for the same reason.
#[test]
fn a_replacement_reads_references_as_python_does() -> TestResult {
    let pattern = Pattern::new(r"(?P<n>\w)", Flags::default())?;
    let replacement = Replacement::new(r"<\g<n>\1\g<0>>", &pattern)?;
    assert_eq!(pattern.sub(&replacement, "ab"), "<aaa><bbb>");
    let unknown = Replacement::new(r"\g<nope>", &pattern);
    assert!(
        matches!(&unknown, Err(InvalidReplacementError::UnknownGroup { name }) if name == "nope"),
        "{unknown:?}"
    );
    let invalid = Replacement::new(r"\9", &pattern);
    assert!(
        matches!(
            invalid,
            Err(InvalidReplacementError::Invalid {
                position: Some(1),
                ..
            })
        ),
        "{invalid:?}"
    );
    Ok(())
}

/// Checks that `escape` puts a backslash where Python's does, and leaves a
/// text with nothing to escape as it is.
#[test]
fn escape_is_pythons() {
    assert_eq!(re::escape("a.b c\n#"), "a\\.b\\ c\\\n\\#");
    assert_eq!(re::escape("plain"), "plain");
}

/// Checks that a pattern Python rejects is invalid, with the place Python
/// names, also where it holds a construct the gateway refuses.
#[test_case("(", 0; "unterminated group")]
#[test_case(")", 0; "unbalanced parenthesis")]
#[test_case("a**", 2; "multiple repeat")]
#[test_case("[z-a]", 1; "reversed range")]
#[test_case("a(?i)", 1; "flags not at the start")]
#[test_case("x{2,1}", 2; "reversed counts")]
#[test_case("(?P<1>a)", 4; "group name")]
#[test_case("(?>a)(", 5; "refused construct before an error")]
fn a_pattern_python_rejects_is_invalid(pattern: &str, position: usize) {
    let compiled = Pattern::new(pattern, Flags::default());
    assert!(
        matches!(compiled, Err(CompileError::Invalid { position: Some(at), .. }) if at == position),
        "{compiled:?}"
    );
}

/// Checks that each construct outside the supported set is refused by name,
/// and that a construct that only takes the place of one is not.
#[test_case("(?>a)", Construct::AtomicGroup; "atomic group")]
#[test_case("a*+", Construct::PossessiveQuantifier; "possessive quantifier")]
#[test_case("(a)(?(1)b|c)", Construct::ConditionalGroup; "conditional group")]
#[test_case(r"(?a)\w", Construct::AsciiFlag; "flag a")]
#[test_case(r"\N{BULLET}", Construct::NamedCharacter; "named character")]
#[test_case(r"[a-\N{LATIN SMALL LETTER B}]", Construct::NamedCharacter; "named character in a range")]
#[test_case(r"(?i)(a)\1", Construct::IgnoreCaseBackreference; "backreference under flag i")]
#[test_case("(a*)*", Construct::EmptyRepeat; "repeat of an empty match")]
#[test_case("(?:a|)+?", Construct::EmptyRepeat; "lazy repeat of an empty match")]
#[test_case("(x?){2}", Construct::EmptyRepeat; "counted repeat of an empty match")]
fn a_construct_outside_the_set_is_refused(pattern: &str, construct: Construct) {
    let compiled = Pattern::new(pattern, Flags::default());
    assert!(
        matches!(compiled, Err(CompileError::Unsupported { construct: refused }) if refused == construct),
        "{compiled:?}"
    );
}

/// Checks that the constructs nearest those outside the set compile: a repeat
/// of what cannot match the empty text, one round of what can, and a
/// backreference where the ignore-case flag is cleared.
#[test_case("(a+)*"; "repeat of a match that is not empty")]
#[test_case("(a*)?"; "one round of an empty match")]
#[test_case(r"(?i)(?-i:(a)\1)"; "backreference in a group without i")]
fn a_construct_beside_the_line_compiles(pattern: &str) -> TestResult {
    Pattern::new(pattern, Flags::default())?;
    Ok(())
}

/// Checks that groups nested deeper than the gateway reads are refused, and
/// that a pattern that holds no group nested that deep compiles however long
/// it is.
#[test]
fn nesting_past_the_limit_is_refused() -> TestResult {
    let deep = format!("{}a{}", "(".repeat(101), ")".repeat(101));
    let compiled = Pattern::new(&deep, Flags::default());
    assert!(
        matches!(
            compiled,
            Err(CompileError::Unsupported {
                construct: Construct::Nesting
            })
        ),
        "{compiled:?}"
    );
    Pattern::new(&"(a)".repeat(1_000), Flags::default())?;
    Ok(())
}

/// Checks both sides of the compiled-size limit: a pattern Python compiles
/// that the native engine's default limit refuses compiles, and one past the
/// gateway's limit is refused with the native engine's error as the cause.
#[test]
fn the_compiled_size_limit_holds_on_both_sides() -> TestResult {
    let pattern = Pattern::new(r"^\w{1,255}$", Flags::default())?;
    assert!(pattern.is_match(&"é".repeat(255)));
    let compiled = Pattern::new(r"(?:\w{1,255}){1,50}", Flags::default());
    assert!(
        matches!(compiled, Err(CompileError::Native(_))),
        "{compiled:?}"
    );
    Ok(())
}

/// Checks the warnings of Python's parser about a character class, each at
/// the place Python names, also for a pattern that does not compile, and
/// that their text is Python's.
#[test_case("[[a]", ParseWarningKind::NestedSet, 1, "Possible nested set at position 1"; "nested set")]
#[test_case("[a--b]", ParseWarningKind::SetDifference, 2, "Possible set difference at position 2"; "difference")]
#[test_case("[a&&b]", ParseWarningKind::SetIntersection, 2, "Possible set intersection at position 2"; "intersection")]
#[test_case("[a||b]", ParseWarningKind::SetUnion, 2, "Possible set union at position 2"; "union")]
#[test_case("[a~~b]", ParseWarningKind::SetSymmetricDifference, 2, "Possible set symmetric difference at position 2"; "symmetric difference")]
#[test_case("[[a](", ParseWarningKind::NestedSet, 1, "Possible nested set at position 1"; "in a pattern that does not compile")]
fn the_parser_warns_as_python_does(
    pattern: &str,
    kind: ParseWarningKind,
    position: usize,
    message: &str,
) {
    let warnings = re::warnings(pattern, Flags::default());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!((warnings[0].kind, warnings[0].position), (kind, position));
    assert_eq!(warnings[0].to_string(), message);
}

/// Checks where the backtracking engine runs out of its stack: a greedy
/// repeat keeps one place for each round, and one more for each choice a
/// round leaves untried. A search that runs out is an error of the fallible
/// operations, one round short of it is answered.
#[test_case(r"(?:(?=a)a)*b", 1_000_000; "one place a round")]
#[test_case(r"(?:(?=a)a|b)*c", 500_000; "two places a round")]
fn the_backtracking_engine_runs_out_at_its_stack(pattern: &str, rounds: usize) -> TestResult {
    let pattern = Pattern::new(pattern, Flags::default())?;
    let end = if pattern.as_str().ends_with('b') {
        "b"
    } else {
        "c"
    };
    let answered = "a".repeat(rounds - 1) + end;
    assert!(pattern.try_fullmatch(&answered)?.is_some());
    let exhausted = "a".repeat(rounds) + end;
    assert!(pattern.try_fullmatch(&exhausted).is_err());
    assert!(pattern.try_is_match(&exhausted).is_err());
    Ok(())
}

/// Checks that a pattern built once answers alike on several threads.
#[test]
fn a_shared_pattern_answers_on_every_thread() -> TestResult {
    let texts = ["# Heading", "## n²", "#nope", "### é\n"];
    let found = |text: &str| {
        HEADING
            .search(text)
            .and_then(|matched| matched.get(2))
            .map(String::from)
    };
    let expected: Vec<_> = texts.iter().map(|text| found(text)).collect();
    let answers = thread::scope(|scope| {
        let handles: Vec<_> = texts
            .iter()
            .map(|text| scope.spawn(move || found(text)))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join())
            .collect::<Result<Vec<_>, _>>()
    });
    assert_eq!(answers.ok(), Some(expected.clone()));
    assert_eq!(
        expected,
        [
            Some("Heading".into()),
            Some("n²".into()),
            None,
            Some("é".into())
        ]
    );
    Ok(())
}

/// The pieces a drawn pattern is made of: Python's syntax, constructs
/// outside the set, and pieces that break a pattern.
const SYNTAX: &[&str] = &[
    "a", "b", "é", "²", " ", "\\", "(", ")", "[", "]", "{", "}", "?", "*", "+", "|", "^", "$", ".",
    "-", ",", "0", "1", "<", ">", "=", "!", ":", "#", "P", "N", "x", "i", "m", "s", "u", "\\b",
    "\\w", "\\d", "\\s", "\\N{", "\\g<", "(?", "(?P<n>", "(?P=n)", "\n",
];

/// The pieces of a drawn pattern that compiles more often than not, and of
/// the text it is run over.
const PIECES: &[&str] = &[
    "a", "b", "é", ".", "\\w", "\\W", "\\d", "\\s", "\\b", "\\B", "^", "$", "[a-c]", "[^b]",
    "(a|é)", "(?:b|)", "(?=a)", "(?<!b)", "a*", "b+?", "\\w{1,2}", "(?m:$)",
];
const TEXT: &[&str] = &["a", "b", "é", "²", "_", "1", " ", "\n", "ab"];

proptest! {
    /// Checks that no text makes the parser or the translator panic: every
    /// pattern compiles, is refused or is invalid, and its warnings come
    /// out.
    #[test]
    fn any_pattern_compiles_or_is_rejected(
        pieces in prop::collection::vec(prop::sample::select(SYNTAX), 0..16),
        ignore_case: bool,
        verbose: bool,
    ) {
        let text = pieces.concat();
        let flags = Flags { ignore_case, verbose, ..Flags::default() };
        let _ = Pattern::new(&text, flags);
        let _ = re::warnings(&text, flags);
    }

    /// Checks that the operations of a pattern agree with each other: a
    /// search finds a match where `is_match` says there is one, a
    /// replacement by the whole match gives the text back, and the pieces
    /// `split` cuts the text into, with the matches between them, are the
    /// text.
    #[test]
    fn the_operations_of_a_pattern_agree(
        pattern in prop::collection::vec(prop::sample::select(PIECES), 1..5),
        text in prop::collection::vec(prop::sample::select(TEXT), 0..8),
        multiline: bool,
    ) {
        let text = text.concat();
        let flags = Flags { multiline, ..Flags::default() };
        let Ok(pattern) = Pattern::new(&pattern.concat(), flags) else {
            return Ok(());
        };
        prop_assert_eq!(pattern.is_match(&text), pattern.search(&text).is_some());
        let whole = Replacement::new(r"\g<0>", &pattern).map_err(|error| TestCaseError::fail(error.to_string()))?;
        prop_assert_eq!(pattern.sub(&whole, &text), text.as_str());
        let matched: Vec<&str> = pattern.finditer(&text).map(|matched| matched.as_str()).collect();
        let pieces = pattern.split(&text);
        let mut rebuilt = String::new();
        let mut pieces = pieces.iter().step_by(pattern.groups() + 1);
        for between in matched {
            rebuilt.push_str(pieces.next().copied().flatten().unwrap_or_default());
            rebuilt.push_str(between);
        }
        rebuilt.push_str(pieces.next().copied().flatten().unwrap_or_default());
        prop_assert_eq!(rebuilt, text);
    }
}

/// Returns the flags the letters `i`, `m`, `s` and `x` name.
fn letters(letters: &str) -> Flags {
    Flags {
        ignore_case: letters.contains('i'),
        multiline: letters.contains('m'),
        dot_all: letters.contains('s'),
        verbose: letters.contains('x'),
    }
}
