//! Tests for the regex gateway: what the function differential cannot show.
//!
//! The differential holds every operation to Python's `re` on drawn cases,
//! so these tests pin the rest: the place Python names for an error and the
//! construct a refusal names, which no answer compares; both sides of each
//! limit; the parser's warnings; that no text panics; and what the Rust
//! shape adds, a fallible search and a pattern shared between threads.

use std::error::Error as _;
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

/// Patterns Python rejects, each with the message and the place, in code
/// points, that CPython 3.14's `re` gives: one or more for each error of
/// its parser.
const INVALID_PATTERNS: &[(&str, &str, Option<usize>)] = &[
    (
        r"(?au)a",
        r"bad inline flags: flags 'a', 'u' and 'L' are incompatible",
        Some(4),
    ),
    (r"(a)(?(2)b)", r"invalid group reference 2", Some(6)),
    (
        r"(?P<n>a)(?(n)b|c|d)",
        r"conditional backref with more than two branches",
        Some(16),
    ),
    (r"(a)(?(1", r"missing ), unterminated name", Some(6)),
    (r"\1(a)", r"invalid group reference 1", Some(1)),
    (r"(a\1)", r"cannot refer to an open group", Some(2)),
    (
        r"(?<=(a)\1)",
        r"cannot refer to group defined in the same lookbehind subpattern",
        Some(9),
    ),
    (r"(?<=\1(a))b", r"invalid group reference 1", Some(5)),
    (r"\x4g", r"incomplete escape \x4", Some(0)),
    (r"\U00110000", r"bad escape \U00110000", Some(0)),
    (r"\N", r"missing {", Some(2)),
    (r"[\U00110000]", r"bad escape \U00110000", Some(1)),
    (r"[\N]", r"missing {", Some(3)),
    (
        r"[\400]",
        r"octal escape value \400 outside of range 0-0o377",
        Some(1),
    ),
    (
        r"\400",
        r"octal escape value \400 outside of range 0-0o377",
        Some(0),
    ),
    (
        r"\777",
        r"octal escape value \777 outside of range 0-0o377",
        Some(0),
    ),
    (r"a{2,1}", r"min repeat greater than max repeat", Some(2)),
    (r"(?P", r"unexpected end of pattern", Some(3)),
    (r"(?Px)", r"unknown extension ?Px", Some(1)),
    (r"(?#abc", r"missing ), unterminated comment", Some(0)),
    (r"(?<", r"unexpected end of pattern", Some(3)),
    (r"(?<x", r"unknown extension ?<x", Some(1)),
    (
        r"(?<=a+)b",
        r"look-behind requires fixed-width pattern",
        None,
    ),
    (
        r"(?<=a{0,70000})",
        r"look-behind requires fixed-width pattern",
        None,
    ),
    (
        r"(?<!x*)",
        r"look-behind requires fixed-width pattern",
        None,
    ),
    (r"(?(0)a)", r"bad group number", Some(3)),
    (r"(?(-1)a)", r"bad character in group name '-1'", Some(3)),
    (r"(?(1x)a)", r"bad character in group name '1x'", Some(3)),
    (r"(?(nope)a)", r"unknown group name 'nope'", Some(3)),
    (r"(?(a", r"missing ), unterminated name", Some(3)),
    (
        r"(?L)a",
        r"bad inline flags: cannot use 'L' flag with a str pattern",
        Some(3),
    ),
    (
        r"(?au:a)",
        r"bad inline flags: flags 'a', 'u' and 'L' are incompatible",
        Some(4),
    ),
    (r"(?i", r"missing -, : or )", Some(3)),
    (r"(?i-", r"missing flag", Some(4)),
    (r"(?ie)a", r"unknown flag", Some(3)),
    (r"(?i-:a)", r"missing flag", Some(4)),
    (
        r"(?-a:b)",
        r"bad inline flags: cannot turn off flags 'a', 'u' and 'L'",
        Some(4),
    ),
    (
        r"(?i-i:a)",
        r"bad inline flags: flag turned on and off",
        Some(5),
    ),
    (r"(?-i)a", r"missing :", Some(4)),
    (r"(?x", r"missing -, : or )", Some(3)),
    (r"(?q)", r"unknown extension ?q", Some(1)),
    (
        r"a{99999999999}",
        r"the repetition number is too large",
        None,
    ),
    (
        r"a{4294967295}",
        r"the repetition number is too large",
        None,
    ),
    (r"(?i:\1)", r"invalid group reference 1", Some(5)),
    (r"(?P=1)", r"bad character in group name '1'", Some(4)),
    (r"(?P=)", r"missing group name", Some(4)),
    (r"(?P<>a)", r"missing group name", Some(4)),
    (
        r"(?P<a>a)(?P<a>b)",
        r"redefinition of group name 'a' as group 2; was group 1",
        Some(12),
    ),
    (r"(?P>a)", r"unknown extension ?P>", Some(1)),
    (r"(?<a>x)(?P=a", r"unknown extension ?<a", Some(1)),
    (r"[a", r"unterminated character set", Some(0)),
    (r"[]", r"unterminated character set", Some(0)),
    (r"[^", r"unterminated character set", Some(0)),
    (r"[a-", r"unterminated character set", Some(0)),
    (r"[\w-a]", r"bad character range \w-a", Some(1)),
    (r"[a-\w]", r"bad character range a-\w", Some(1)),
    (r"\", r"bad escape (end of pattern)", Some(0)),
    (r"\q", r"bad escape \q", Some(0)),
    (r"[\q]", r"bad escape \q", Some(1)),
    (r"(", r"missing ), unterminated subpattern", Some(0)),
    (r"a)", r"unbalanced parenthesis", Some(1)),
    (r"*", r"nothing to repeat", Some(0)),
    (r"a**", r"multiple repeat", Some(2)),
    (r"^*", r"nothing to repeat", Some(1)),
    (r"(?:", r"missing ), unterminated subpattern", Some(0)),
    (r"(?=a", r"missing ), unterminated subpattern", Some(0)),
    (
        r"(?i)(?m)x(?s)",
        r"global flags not at the start of the expression",
        Some(9),
    ),
    (
        r"x(?i)",
        r"global flags not at the start of the expression",
        Some(1),
    ),
    (
        r"(?x) a (?i)",
        r"global flags not at the start of the expression",
        Some(7),
    ),
    (r"(?P<1a>x)", r"bad character in group name '1a'", Some(4)),
    (r"(?P<a-b>x)", r"bad character in group name 'a-b'", Some(4)),
    (r"(?>a)(", r"missing ), unterminated subpattern", Some(5)),
];

/// Replacements Python rejects for the pattern `(a)`, each with the message
/// and the place CPython 3.14's `re` gives.
const INVALID_REPLACEMENTS: &[(&str, &str, Option<usize>)] = &[
    (r"\g", r"missing <", Some(2)),
    (r"\g<", r"missing group name", Some(3)),
    (r"\g<1", r"missing >, unterminated name", Some(3)),
    (r"\g<a-b>", r"bad character in group name 'a-b'", Some(3)),
    (r"\g<-1>", r"bad character in group name '-1'", Some(3)),
    (r"\g<9>", r"invalid group reference 9", Some(3)),
    (r"\9", r"invalid group reference 9", Some(1)),
    (r"\99", r"invalid group reference 99", Some(1)),
    (
        r"\400",
        r"octal escape value \400 outside of range 0-0o377",
        Some(0),
    ),
    (
        r"\777",
        r"octal escape value \777 outside of range 0-0o377",
        Some(0),
    ),
    (r"\q", r"bad escape \q", Some(0)),
    (r"\", r"bad escape (end of pattern)", Some(0)),
    (r"\1\2", r"invalid group reference 2", Some(3)),
    (r"\x41", r"bad escape \x", Some(0)),
    (r"\N{X}", r"bad escape \N", Some(0)),
];

/// Checks that a pattern Python rejects is invalid with Python's message and
/// place, also where it holds a construct the gateway refuses: the
/// differential holds only that both sides reject it.
#[test]
fn a_pattern_python_rejects_is_invalid_where_python_says() {
    for &(pattern, message, position) in INVALID_PATTERNS {
        let compiled = Pattern::new(pattern, Flags::default());
        assert!(
            matches!(
                &compiled,
                Err(CompileError::Invalid { message: said, position: at })
                    if said == message && *at == position
            ),
            "{pattern:?}: {compiled:?}"
        );
    }
}

/// Checks that a replacement Python rejects is invalid with Python's message
/// and place, and that a name the pattern does not have is told apart.
#[test]
fn a_replacement_python_rejects_is_invalid_where_python_says() -> TestResult {
    let pattern = Pattern::new("(a)", Flags::default())?;
    for &(replacement, message, position) in INVALID_REPLACEMENTS {
        let read = Replacement::new(replacement, &pattern);
        assert!(
            matches!(
                &read,
                Err(InvalidReplacementError::Invalid { message: said, position: at })
                    if said == message && *at == position
            ),
            "{replacement:?}: {read:?}"
        );
    }
    let unknown = Replacement::new(r"\g<nope>", &pattern);
    assert!(
        matches!(&unknown, Err(InvalidReplacementError::UnknownGroup { name }) if name == "nope"),
        "{unknown:?}"
    );
    Ok(())
}

/// Checks that each construct outside the supported set is refused by name,
/// in the words the refusal gives: the judge names the construct alike. A
/// pattern that names a character is refused whatever error it holds.
#[test_case("(?>a)", Construct::AtomicGroup, "atomic group"; "atomic group")]
#[test_case("a*+", Construct::PossessiveQuantifier, "possessive quantifier"; "possessive quantifier")]
#[test_case("(a)(?(1)b|c)", Construct::ConditionalGroup, "conditional group"; "conditional group")]
#[test_case(r"(?a)\w", Construct::AsciiFlag, "flag a"; "flag a")]
#[test_case(r"\N{BULLET}", Construct::NamedCharacter, "named character"; "named character")]
#[test_case(r"[a-\N{LATIN SMALL LETTER B}]", Construct::NamedCharacter, "named character"; "named character in a range")]
#[test_case(r"[b-\N{LATIN SMALL LETTER A}]", Construct::NamedCharacter, "named character"; "named range out of order")]
#[test_case(r"\N{PARITY NO SUCH NAME}", Construct::NamedCharacter, "named character"; "name python does not hold")]
#[test_case(r"\N{LATIN SMALL LETTER A}(", Construct::NamedCharacter, "named character"; "named character before an error")]
#[test_case(r"(?i)(a)\1", Construct::IgnoreCaseBackreference, "backreference under flag i"; "backreference under flag i")]
#[test_case("(a*)*", Construct::EmptyRepeat, "repeat of what can match the empty text"; "repeat of an empty match")]
#[test_case("(?:a|)+?", Construct::EmptyRepeat, "repeat of what can match the empty text"; "lazy repeat of an empty match")]
#[test_case("(x?){2}", Construct::EmptyRepeat, "repeat of what can match the empty text"; "counted repeat of an empty match")]
fn a_construct_outside_the_set_is_refused(pattern: &str, construct: Construct, named: &str) {
    let compiled = Pattern::new(pattern, Flags::default());
    assert!(
        matches!(&compiled, Err(CompileError::Unsupported { construct: refused }) if *refused == construct),
        "{compiled:?}"
    );
    assert_eq!(construct.to_string(), named);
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

/// Checks both sides of the nesting the parser reads: a pattern nested
/// deeper than the gateway compiles is read to its end, so Python's error
/// and warnings past the deep groups are the pattern's, and one nested
/// deeper than the parser reads is refused there. A pattern that holds no
/// group nested that deep compiles however long it is.
#[test]
fn nesting_past_what_the_parser_reads_is_refused() -> TestResult {
    let read = format!("{}a{}[[b](", "(".repeat(100), ")".repeat(100));
    let compiled = Pattern::new(&read, Flags::default());
    assert!(
        matches!(
            &compiled,
            Err(CompileError::Invalid {
                position: Some(205),
                ..
            })
        ),
        "{compiled:?}"
    );
    let warnings = re::warnings(&read, Flags::default());
    let warned: Vec<_> = warnings
        .iter()
        .map(|warning| (warning.kind, warning.position))
        .collect();
    assert_eq!(warned, [(ParseWarningKind::NestedSet, 202)]);
    let unread = format!("{}a{}[[b](", "(".repeat(101), ")".repeat(101));
    let compiled = Pattern::new(&unread, Flags::default());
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
/// gateway's limit is refused with the native engine's error, which names
/// the limit, as the cause.
#[test]
fn the_compiled_size_limit_holds_on_both_sides() -> TestResult {
    let pattern = Pattern::new(r"^\w{1,255}$", Flags::default())?;
    assert!(pattern.is_match(&"é".repeat(255)));
    let compiled = Pattern::new(r"(?:\w{1,255}){1,50}", Flags::default());
    let Err(error @ CompileError::Native(_)) = compiled else {
        panic!("the pattern should be past the size limit: {compiled:?}");
    };
    let cause = error.source().map(ToString::to_string);
    assert_eq!(
        cause.as_deref(),
        Some("Compiled regex exceeds size limit of 104857600 bytes.")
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
    "\\w", "\\d", "\\s", "\\N{", "\\g<", "(?", "(?P<n>", "(?P=n)", "\n", "\\A", "\\Z", "\\a",
    "\\f", "\\0", "\\101", "\\1", "\\x41", "\\u00e9", "{1}", "{1,2}", "{,", "(?#", "(?<=", "(?<!",
    "(?=", "(?!", "(?i)", "(?a", "(?u", "(?-i:", "[^", "[\\b", "-]", "\\-", "\\ ",
];

/// The pieces of a drawn replacement: text, references to a group, the
/// escapes `re` reads in one, and pieces that break it.
const REPLACEMENT: &[&str] = &[
    "x", "é", "\\", "\\1", "\\2", "\\01", "\\08", "\\101", "\\400", "\\g<", "\\g<0>", "\\g<1>",
    "\\g<n>", "\\g<m>", "\\a", "\\b", "\\f", "\\n", "\\r", "\\t", "\\v", "\\\\", "\\q", "\\-", ">",
    "1",
];

/// The pieces of a drawn pattern that compiles more often than not, and of
/// the text it is run over.
const PIECES: &[&str] = &[
    "a",
    "b",
    "é",
    ".",
    "\\w",
    "\\W",
    "\\d",
    "\\s",
    "\\b",
    "\\B",
    "^",
    "$",
    "[a-c]",
    "[^b]",
    "(a|é)",
    "(?:b|)",
    "(?=a)",
    "(?<!b)",
    "a*",
    "b+?",
    "\\w{1,2}",
    "(?m:$)",
    "\\D",
    "\\S",
    "[^\\D\\S]",
    "[k-mſ]",
    "(?<=a)",
    "(?<=a{0}b)",
    "(?!b)",
    "(?!)",
    "a{0}",
    "a??",
    "(?s:.)",
    "(?P<n>b)",
    "(?i:k)",
    "\\Z",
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

    /// Checks that no text makes the reader of a replacement panic: every
    /// one is read or rejected, and one that is read replaces each match.
    #[test]
    fn any_replacement_is_read_or_rejected(
        pieces in prop::collection::vec(prop::sample::select(REPLACEMENT), 0..8),
        text in prop::collection::vec(prop::sample::select(TEXT), 0..8),
    ) {
        let pattern = Pattern::new("(?P<n>a)|(b)", Flags::default())
            .map_err(|error| TestCaseError::fail(error.to_string()))?;
        if let Ok(replacement) = Replacement::new(&pieces.concat(), &pattern) {
            let _ = pattern.sub(&replacement, &text.concat());
        }
    }

    /// Checks that the operations of a pattern agree with each other: a
    /// search finds a match where `is_match` says there is one, a match
    /// gives its groups by name as by number, `findall` lists each group of
    /// each match, a replacement by the whole match gives the text back,
    /// and the pieces `split` cuts the text into, with the matches between
    /// them, are the text.
    #[test]
    fn the_operations_of_a_pattern_agree(
        pattern in prop::collection::vec(prop::sample::select(PIECES), 1..5),
        text in prop::collection::vec(prop::sample::select(TEXT), 0..8),
        ignore_case: bool,
        multiline: bool,
        dot_all: bool,
    ) {
        let text = text.concat();
        let flags = Flags { ignore_case, multiline, dot_all, ..Flags::default() };
        let Ok(pattern) = Pattern::new(&pattern.concat(), flags) else {
            return Ok(());
        };
        prop_assert_eq!(pattern.flags(), flags);
        prop_assert_eq!(pattern.is_match(&text), pattern.search(&text).is_some());
        for matched in pattern.finditer(&text) {
            prop_assert_eq!(matched.range(), matched.start()..matched.end());
            for (name, group) in pattern.group_names() {
                prop_assert_eq!(pattern.group_index(name), Some(group));
                prop_assert_eq!(matched.name(name), matched.get(group));
            }
        }
        let found = pattern.findall(&text);
        prop_assert_eq!(found.len(), pattern.finditer(&text).count() * pattern.groups().max(1));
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
