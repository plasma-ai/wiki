//! Tests for the regex gateway: what the function differential cannot show.
//!
//! The differential holds every operation to Python's `re` on drawn cases,
//! so these tests pin the rest: the place Python names for an error and the
//! construct a refusal names, which no answer compares; both sides of each
//! limit; the parser's warnings; that no text panics; and what the Rust
//! shape adds, a fallible search and a pattern shared between threads. One
//! table holds what a long run of the differential found and a pull
//! request's run does not draw: the patterns the backtracking engine would
//! rewrite.

use std::convert::Infallible;
use std::error::Error as _;
use std::ops::Range;
use std::sync::LazyLock;
use std::thread;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::re;
use wiki_pytext::re::CompileError;
use wiki_pytext::re::Construct;
use wiki_pytext::re::Flags;
use wiki_pytext::re::InvalidReplacementError;
use wiki_pytext::re::LineSearch;
use wiki_pytext::re::ParseWarningKind;
use wiki_pytext::re::Pattern;
use wiki_pytext::re::Replacement;

use crate::support;
use crate::support::TestResult;

/// A pattern built once and shared between threads, as a static of the
/// engine is.
static HEADING: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"^(#+) +\b(\w+)$", Flags::default()).expect("the pattern should compile")
});

/// A pattern the backtracking engine takes time exponential in the length
/// of a run of `a` to answer no for.
const STUCK: &str = r"(\w+\s?)+(?<!\w)$";

/// The length of a run of `a` that [`STUCK`] takes more than one round
/// over.
const STUCK_RUN: usize = 18;

/// A text Python's `re` rejects, with the message and the place, in code
/// points, that CPython 3.14 gives.
struct Rejected {
    text: &'static str,
    message: &'static str,
    position: Option<usize>,
}

/// Patterns Python rejects, one or more for each error of its parser.
const INVALID_PATTERNS: &[Rejected] = &[
    Rejected {
        text: "(?P<a'b>x)",
        message: r#"bad character in group name "a'b""#,
        position: Some(4),
    },
    Rejected {
        text: r#"(?P<a'"b>x)"#,
        message: r#"bad character in group name 'a\'"b'"#,
        position: Some(4),
    },
    Rejected {
        text: r"(?P<a\b>x)",
        message: r"bad character in group name 'a\\b'",
        position: Some(4),
    },
    Rejected {
        text: "(?P<a\x01b>x)",
        message: r"bad character in group name 'a\x01b'",
        position: Some(4),
    },
    Rejected {
        text: r"(?au)a",
        message: r"bad inline flags: flags 'a', 'u' and 'L' are incompatible",
        position: Some(4),
    },
    Rejected {
        text: r"(a)(?(2)b)",
        message: r"invalid group reference 2",
        position: Some(6),
    },
    Rejected {
        text: r"(?(001073741823)b)",
        message: r"invalid group reference 1073741823",
        position: Some(3),
    },
    Rejected {
        text: r"(?(099999999999999999999999)b)",
        message: r"invalid group reference 99999999999999999999999",
        position: Some(3),
    },
    Rejected {
        text: r"(?P<n>a)(?(n)b|c|d)",
        message: r"conditional backref with more than two branches",
        position: Some(16),
    },
    Rejected {
        text: r"(a)(?(1",
        message: r"missing ), unterminated name",
        position: Some(6),
    },
    Rejected {
        text: r"\1(a)",
        message: r"invalid group reference 1",
        position: Some(1),
    },
    Rejected {
        text: r"(a\1)",
        message: r"cannot refer to an open group",
        position: Some(2),
    },
    Rejected {
        text: r"(?<=(a)\1)",
        message: r"cannot refer to group defined in the same lookbehind subpattern",
        position: Some(9),
    },
    Rejected {
        text: r"(?<=\1(a))b",
        message: r"invalid group reference 1",
        position: Some(5),
    },
    Rejected {
        text: r"\x4g",
        message: r"incomplete escape \x4",
        position: Some(0),
    },
    Rejected {
        text: r"\U00110000",
        message: r"bad escape \U00110000",
        position: Some(0),
    },
    Rejected {
        text: r"\N",
        message: r"missing {",
        position: Some(2),
    },
    Rejected {
        text: r"[\U00110000]",
        message: r"bad escape \U00110000",
        position: Some(1),
    },
    Rejected {
        text: r"[\N]",
        message: r"missing {",
        position: Some(3),
    },
    Rejected {
        text: r"[\400]",
        message: r"octal escape value \400 outside of range 0-0o377",
        position: Some(1),
    },
    Rejected {
        text: r"\400",
        message: r"octal escape value \400 outside of range 0-0o377",
        position: Some(0),
    },
    Rejected {
        text: r"\777",
        message: r"octal escape value \777 outside of range 0-0o377",
        position: Some(0),
    },
    Rejected {
        text: r"a{2,1}",
        message: r"min repeat greater than max repeat",
        position: Some(2),
    },
    Rejected {
        text: r"(?P",
        message: r"unexpected end of pattern",
        position: Some(3),
    },
    Rejected {
        text: r"(?Px)",
        message: r"unknown extension ?Px",
        position: Some(1),
    },
    Rejected {
        text: r"(?#abc",
        message: r"missing ), unterminated comment",
        position: Some(0),
    },
    Rejected {
        text: r"(?<",
        message: r"unexpected end of pattern",
        position: Some(3),
    },
    Rejected {
        text: r"(?<x",
        message: r"unknown extension ?<x",
        position: Some(1),
    },
    Rejected {
        text: r"(?<=a+)b",
        message: r"look-behind requires fixed-width pattern",
        position: None,
    },
    Rejected {
        text: r"(?<=a{0,70000})",
        message: r"look-behind requires fixed-width pattern",
        position: None,
    },
    Rejected {
        text: r"(?<!x*)",
        message: r"look-behind requires fixed-width pattern",
        position: None,
    },
    Rejected {
        text: r"(?<=(?<=a+)a{4294967294}aa)",
        message: r"looks too much behind",
        position: None,
    },
    Rejected {
        text: r"(?<=a{4294967294}aa(?<=a+))",
        message: r"looks too much behind",
        position: None,
    },
    Rejected {
        text: r"(?<=a+)(?<=a{4294967294}aa)",
        message: r"look-behind requires fixed-width pattern",
        position: None,
    },
    Rejected {
        text: r"(?(0)a)",
        message: r"bad group number",
        position: Some(3),
    },
    Rejected {
        text: r"(?(-1)a)",
        message: r"bad character in group name '-1'",
        position: Some(3),
    },
    Rejected {
        text: r"(?(1x)a)",
        message: r"bad character in group name '1x'",
        position: Some(3),
    },
    Rejected {
        text: r"(?(nope)a)",
        message: r"unknown group name 'nope'",
        position: Some(3),
    },
    Rejected {
        text: r"(?(a",
        message: r"missing ), unterminated name",
        position: Some(3),
    },
    Rejected {
        text: r"(?L)a",
        message: r"bad inline flags: cannot use 'L' flag with a str pattern",
        position: Some(3),
    },
    Rejected {
        text: r"(?au:a)",
        message: r"bad inline flags: flags 'a', 'u' and 'L' are incompatible",
        position: Some(4),
    },
    Rejected {
        text: r"(?i",
        message: r"missing -, : or )",
        position: Some(3),
    },
    Rejected {
        text: r"(?i-",
        message: r"missing flag",
        position: Some(4),
    },
    Rejected {
        text: r"(?ie)a",
        message: r"unknown flag",
        position: Some(3),
    },
    Rejected {
        text: r"(?i-:a)",
        message: r"missing flag",
        position: Some(4),
    },
    Rejected {
        text: r"(?-a:b)",
        message: r"bad inline flags: cannot turn off flags 'a', 'u' and 'L'",
        position: Some(4),
    },
    Rejected {
        text: r"(?i-i:a)",
        message: r"bad inline flags: flag turned on and off",
        position: Some(5),
    },
    Rejected {
        text: r"(?-i)a",
        message: r"missing :",
        position: Some(4),
    },
    Rejected {
        text: r"(?x",
        message: r"missing -, : or )",
        position: Some(3),
    },
    Rejected {
        text: r"(?q)",
        message: r"unknown extension ?q",
        position: Some(1),
    },
    Rejected {
        text: r"a{99999999999}",
        message: r"the repetition number is too large",
        position: None,
    },
    Rejected {
        text: r"a{4294967295}",
        message: r"the repetition number is too large",
        position: None,
    },
    Rejected {
        text: r"(?i:\1)",
        message: r"invalid group reference 1",
        position: Some(5),
    },
    Rejected {
        text: r"(?P=1)",
        message: r"bad character in group name '1'",
        position: Some(4),
    },
    Rejected {
        text: r"(?P=)",
        message: r"missing group name",
        position: Some(4),
    },
    Rejected {
        text: r"(?P<>a)",
        message: r"missing group name",
        position: Some(4),
    },
    Rejected {
        text: r"(?P<a>a)(?P<a>b)",
        message: r"redefinition of group name 'a' as group 2; was group 1",
        position: Some(12),
    },
    Rejected {
        text: r"(?P>a)",
        message: r"unknown extension ?P>",
        position: Some(1),
    },
    Rejected {
        text: r"(?<a>x)(?P=a",
        message: r"unknown extension ?<a",
        position: Some(1),
    },
    Rejected {
        text: r"[a",
        message: r"unterminated character set",
        position: Some(0),
    },
    Rejected {
        text: r"[]",
        message: r"unterminated character set",
        position: Some(0),
    },
    Rejected {
        text: r"[^",
        message: r"unterminated character set",
        position: Some(0),
    },
    Rejected {
        text: r"[a-",
        message: r"unterminated character set",
        position: Some(0),
    },
    Rejected {
        text: r"[\w-a]",
        message: r"bad character range \w-a",
        position: Some(1),
    },
    Rejected {
        text: r"[a-\w]",
        message: r"bad character range a-\w",
        position: Some(1),
    },
    Rejected {
        text: r"\",
        message: r"bad escape (end of pattern)",
        position: Some(0),
    },
    Rejected {
        text: r"\q",
        message: r"bad escape \q",
        position: Some(0),
    },
    Rejected {
        text: r"[\q]",
        message: r"bad escape \q",
        position: Some(1),
    },
    Rejected {
        text: r"(",
        message: r"missing ), unterminated subpattern",
        position: Some(0),
    },
    Rejected {
        text: r"a)",
        message: r"unbalanced parenthesis",
        position: Some(1),
    },
    Rejected {
        text: r"*",
        message: r"nothing to repeat",
        position: Some(0),
    },
    Rejected {
        text: r"a**",
        message: r"multiple repeat",
        position: Some(2),
    },
    Rejected {
        text: r"^*",
        message: r"nothing to repeat",
        position: Some(1),
    },
    Rejected {
        text: r"(?:",
        message: r"missing ), unterminated subpattern",
        position: Some(0),
    },
    Rejected {
        text: r"(?=a",
        message: r"missing ), unterminated subpattern",
        position: Some(0),
    },
    Rejected {
        text: r"(?i)(?m)x(?s)",
        message: r"global flags not at the start of the expression",
        position: Some(9),
    },
    Rejected {
        text: r"x(?i)",
        message: r"global flags not at the start of the expression",
        position: Some(1),
    },
    Rejected {
        text: r"(?x) a (?i)",
        message: r"global flags not at the start of the expression",
        position: Some(7),
    },
    Rejected {
        text: r"(?P<1a>x)",
        message: r"bad character in group name '1a'",
        position: Some(4),
    },
    Rejected {
        text: r"(?P<a-b>x)",
        message: r"bad character in group name 'a-b'",
        position: Some(4),
    },
    Rejected {
        text: r"(?>a)(",
        message: r"missing ), unterminated subpattern",
        position: Some(5),
    },
];

/// Replacements Python rejects for the pattern `(a)`.
const INVALID_REPLACEMENTS: &[Rejected] = &[
    Rejected {
        text: r"\g<a'>",
        message: r#"bad character in group name "a'""#,
        position: Some(3),
    },
    Rejected {
        text: r"\g",
        message: r"missing <",
        position: Some(2),
    },
    Rejected {
        text: r"\g<",
        message: r"missing group name",
        position: Some(3),
    },
    Rejected {
        text: r"\g<1",
        message: r"missing >, unterminated name",
        position: Some(3),
    },
    Rejected {
        text: r"\g<a-b>",
        message: r"bad character in group name 'a-b'",
        position: Some(3),
    },
    Rejected {
        text: r"\g<-1>",
        message: r"bad character in group name '-1'",
        position: Some(3),
    },
    Rejected {
        text: r"\g<9>",
        message: r"invalid group reference 9",
        position: Some(3),
    },
    Rejected {
        text: r"\g<001073741823>",
        message: r"invalid group reference 1073741823",
        position: Some(3),
    },
    Rejected {
        text: r"\g<0099999999999999999999999>",
        message: r"invalid group reference 99999999999999999999999",
        position: Some(3),
    },
    Rejected {
        text: r"\9",
        message: r"invalid group reference 9",
        position: Some(1),
    },
    Rejected {
        text: r"\99",
        message: r"invalid group reference 99",
        position: Some(1),
    },
    Rejected {
        text: r"\400",
        message: r"octal escape value \400 outside of range 0-0o377",
        position: Some(0),
    },
    Rejected {
        text: r"\777",
        message: r"octal escape value \777 outside of range 0-0o377",
        position: Some(0),
    },
    Rejected {
        text: r"\q",
        message: r"bad escape \q",
        position: Some(0),
    },
    Rejected {
        text: r"\",
        message: r"bad escape (end of pattern)",
        position: Some(0),
    },
    Rejected {
        text: r"\1\2",
        message: r"invalid group reference 2",
        position: Some(3),
    },
    Rejected {
        text: r"\x41",
        message: r"bad escape \x",
        position: Some(0),
    },
    Rejected {
        text: r"\N{X}",
        message: r"bad escape \N",
        position: Some(0),
    },
];

/// Checks that a pattern Python rejects is invalid with Python's message and
/// place, also where it holds a construct the gateway refuses: the
/// differential holds only that both sides reject it.
#[test]
fn a_pattern_python_rejects_is_invalid_where_python_says() {
    let wrong: Vec<String> = INVALID_PATTERNS
        .iter()
        .filter_map(|rejected| {
            let compiled = Pattern::new(rejected.text, Flags::default());
            let said = matches!(
                &compiled,
                Err(CompileError::Invalid { message, position, .. })
                    if message == rejected.message && *position == rejected.position
            );
            (!said).then(|| format!("{:?}: {compiled:?}", rejected.text))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Checks that a replacement Python rejects is invalid with Python's message
/// and place, and that a name the pattern does not have is told apart.
#[test]
fn a_replacement_python_rejects_is_invalid_where_python_says() -> TestResult {
    let pattern = Pattern::new("(a)", Flags::default())?;
    let wrong: Vec<String> = INVALID_REPLACEMENTS
        .iter()
        .filter_map(|rejected| {
            let read = Replacement::new(rejected.text, &pattern);
            let said = matches!(
                &read,
                Err(InvalidReplacementError::Invalid { message, position, .. })
                    if message == rejected.message && *position == rejected.position
            );
            (!said).then(|| format!("{:?}: {read:?}", rejected.text))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
    let unknown = Replacement::new(r"\g<nope>", &pattern);
    assert!(
        matches!(&unknown, Err(InvalidReplacementError::UnknownGroup { name }) if name == "nope"),
        "{unknown:?}"
    );
    Ok(())
}

/// The `ValueError` Python's `int` raises for a run of 4,301 digits.
const PAST_INT: &str = "Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit";

/// Checks that a number of a pattern longer than Python's `int` reads is its
/// `ValueError`, at the step Python reads it: a count at the limit reads, a
/// zero counts as a digit, the first count is checked before the second is
/// read, a brace that does not close is no count, a condition is read before
/// it is checked, and a named character before the number is refused. The
/// hints of a pattern raise the same error, before a hint the parse reached.
#[test_case(&format!("a{{{}}}", "1".repeat(4_300)), Some("the repetition number is too large"); "a count at the limit")]
#[test_case(&format!("a{{{}}}", "1".repeat(4_301)), Some(PAST_INT); "a count past the limit")]
#[test_case(&format!("[[a]a{{{}}}", "1".repeat(4_301)), Some(PAST_INT); "a count past the limit after a hint")]
#[test_case(&format!("a{{{}1}}", "0".repeat(4_300)), Some(PAST_INT); "zeros before a count")]
#[test_case(&format!("a{{99999999999,{}}}", "1".repeat(4_301)), Some("the repetition number is too large"); "a first count past its range")]
#[test_case(&format!("a{{5,{}}}", "1".repeat(4_301)), Some(PAST_INT); "a second count past the limit")]
#[test_case(&format!("a{{{},", "1".repeat(4_301)), None; "a brace that does not close")]
#[test_case(&format!("(a)(?({})a)", "1".repeat(4_301)), Some(PAST_INT); "a condition past the limit")]
#[test_case(&format!("(?({}0)a)", "0".repeat(4_300)), Some(PAST_INT); "a condition of zeros")]
#[test_case(&format!(r"\N{{LATIN SMALL LETTER A}}a{{{}}}", "1".repeat(4_301)), Some("unsupported construct: named character"); "after a named character")]
fn a_number_past_the_limit_of_int_raises_as_python_does(pattern: &str, error: Option<&str>) {
    let compiled = Pattern::new(pattern, Flags::default());
    let said = compiled.as_ref().err().map(ToString::to_string);
    assert_eq!(said.as_deref(), error);
    assert_eq!(
        matches!(compiled, Err(CompileError::Digits(4_301))),
        error == Some(PAST_INT)
    );
    assert_eq!(
        matches!(re::hints(pattern), Err(CompileError::Digits(4_301))),
        error == Some(PAST_INT)
    );
}

/// Checks that a group number of a replacement longer than Python's `int`
/// reads is its `ValueError`.
#[test]
fn a_group_number_past_the_limit_of_int_raises_as_python_does() -> TestResult {
    let pattern = Pattern::new("(a)", Flags::default())?;
    let read = Replacement::new(&format!(r"\g<{}>", "1".repeat(4_301)), &pattern);
    assert!(
        matches!(&read, Err(InvalidReplacementError::Digits(4_301))),
        "{read:?}"
    );
    let said = read.err().map(|error| error.to_string());
    assert_eq!(said.as_deref(), Some(PAST_INT));
    Ok(())
}

/// Checks that Python's error names the line and the column of its place
/// where the pattern or the replacement holds a newline, and only there.
#[test_case("a\n(", "missing ), unterminated subpattern at position 2 (line 2, column 1)"; "pattern")]
#[test_case("(?x)\n  [b-a]", "bad character range b-a at position 8 (line 2, column 4)"; "verbose pattern")]
#[test_case("\n\\", "bad escape (end of pattern) at position 1 (line 2, column 1)"; "end of pattern")]
#[test_case("(a)\n(?(2)b)", "invalid group reference 2 at position 7 (line 2, column 4)"; "group reference")]
#[test_case("a(", "missing ), unterminated subpattern at position 1"; "one line")]
fn an_error_in_a_pattern_of_several_lines_names_the_line(pattern: &str, error: &str) {
    let compiled = Pattern::new(pattern, Flags::default());
    let said = compiled.as_ref().err().map(ToString::to_string);
    assert_eq!(said.as_deref(), Some(error), "{compiled:?}");
}

/// Checks that Python's error names the line and the column of its place in
/// a replacement that holds a newline.
#[test_case("x\n\\g<", "missing group name at position 5 (line 2, column 4)"; "missing name")]
#[test_case("\\9\n", "invalid group reference 9 at position 1 (line 1, column 2)"; "first line")]
fn an_error_in_a_replacement_of_several_lines_names_the_line(
    replacement: &str,
    error: &str,
) -> TestResult {
    let pattern = Pattern::new("(a)", Flags::default())?;
    let read = Replacement::new(replacement, &pattern);
    let said = read.as_ref().err().map(ToString::to_string);
    assert_eq!(said.as_deref(), Some(error), "{read:?}");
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

/// Checks that a pattern the backtracking engine would rewrite by a rule of
/// its own matches as Python's does: each row is a pattern that runs on that
/// engine, a text, and the spans of the match and of group 1 of each match,
/// as CPython 3.14 finds them. The rows are a repeat of a repeat, which the
/// engine would read as one optional round, and a lazy repeat between
/// repeats of one item, which it would move into an optional group with the
/// repeat after it; the last row of the first kind spells the star as a
/// counted repeat and runs it over a newline. A pull request's run of the
/// differential does not draw these patterns at its count, so the rows stand
/// here.
#[test_case(r"(a+?)*a(?=)", "aaaa", &[(0..4, Some(2..3))]; "lazy repeat in a group under a star")]
#[test_case(r"(a+?)*?b(?=)", "aaab", &[(0..4, Some(2..3))]; "lazy repeat in a group under a lazy star")]
#[test_case(r"(a+?)*b|(?=x)", "aaab", &[(0..4, Some(2..3))]; "lazy repeat beside a lookahead")]
#[test_case(r"(?:a+?)*a(?=)", "aaab", &[(0..3, None)]; "lazy repeat in a group that does not capture")]
#[test_case(r"(?s)(.+?){0,}.(?=)", "ab\ncd", &[(0..5, Some(3..4))]; "counted star over a newline")]
#[test_case(r"a{2,}b*?a*(?=)", "aab", &[(0..2, None)]; "lazy repeat between repeats")]
#[test_case(r"(b+.*?b*)(?=)", "bab", &[(0..1, Some(0..1)), (2..3, Some(2..3))]; "lazy repeat between repeats in a group")]
fn a_pattern_the_engine_would_rewrite_matches_as_python_does(
    pattern: &str,
    text: &str,
    expected: &[(Range<usize>, Option<Range<usize>>)],
) -> TestResult {
    let pattern = Pattern::new(pattern, Flags::default())?;
    let found: Vec<_> = pattern
        .try_finditer(text)
        .map(|found| found.map(|found| (found.range(), found.span(1))))
        .collect::<Result<_, _>>()?;
    assert_eq!(found, expected);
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
/// round leaves untried. A search that runs out is an error of every
/// fallible operation, and ends the fallible iterator; one round short of it
/// is answered.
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
    assert!(pattern.try_search(&exhausted).is_err());
    assert!(pattern.try_match_start(&exhausted).is_err());
    assert!(pattern.try_findall(&exhausted).is_err());
    assert!(pattern.try_split(&exhausted).is_err());
    let replacement = Replacement::new("x", &pattern)?;
    assert!(pattern.try_sub(&replacement, &exhausted).is_err());
    assert!(pattern.try_sub_with(&exhausted, |_| "x").is_err());
    let mut matches = pattern.try_finditer(&exhausted);
    assert!(matches!(matches.next(), Some(Err(_))));
    assert!(matches.next().is_none());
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

/// Checks when the whole text answers a line search. A match spanning two
/// lines or missing an assertion still requires a search of the lines.
#[test_case("quarterly", Some(true), Some(false); "literal")]
#[test_case(r"^gamma quarterly delta$", None, Some(false); "anchors")]
#[test_case(r"\bquarterly\b", None, Some(false); "word boundaries")]
#[test_case(r"foo(?=bar)", None, Some(false); "lookahead")]
#[test_case(r"(?<=foo)bar", None, Some(false); "lookbehind")]
#[test_case(r"(a)\1", None, None; "backreference")]
#[test_case(r"^$", None, None; "empty match")]
#[test_case(r"beta\sgamma", None, Some(false); "space across lines")]
#[test_case(r"beta[^a]gamma", None, Some(false); "negation across lines")]
#[test_case(r"beta[\x00-\x20]gamma", None, Some(false); "range across lines")]
#[test_case(r"(?s)beta.gamma", None, Some(false); "dot across lines")]
#[test_case(r"beta.gamma", Some(false), Some(false); "dot without dotall")]
#[test_case(r"alpha[^\n]+beta", Some(true), Some(false); "negated newline")]
#[test_case(r"gamma\s*delta", Some(false), Some(false); "optional space")]
#[test_case(r"quarter[l-y]+", Some(true), Some(false); "single-line range")]
fn a_whole_file_can_decide_a_line_search(
    pattern: &str,
    present: Option<bool>,
    absent: Option<bool>,
) -> TestResult {
    let search = LineSearch::new(Pattern::new(pattern, Flags::default())?);
    assert_eq!(
        search.text_match("alpha beta\ngamma quarterly delta\nfoobar\n"),
        present
    );
    assert_eq!(search.text_match("one two\nthree four\n"), absent);
    Ok(())
}

/// Checks what the line filter changes in the search of a line: none of the
/// answers, but where the backtracking engine runs out of its stack. A line
/// the filter passes over is answered without the engine; a line it hits is
/// searched with the pattern itself, which may run out; and a pattern with a
/// backreference, or whose filter is past the size limit, is searched
/// without one. `None` stands for a `SearchError`.
#[test_case(r"(?:(?=a)a)*b", "a", "", None, Some(false); "a line the filter passes over")]
#[test_case(r"(?:(?=a)a)*b", "a", "b", None, None; "a line the filter hits")]
#[test_case(r"(?:(a)\1)*b", "aa", "", None, None; "a backreference")]
#[test_case(r"(?:\w{1,255}(?=a)){1,50}", "a", "", Some(true), Some(true); "a filter past the size limit")]
fn the_line_filter_answers_where_the_pattern_alone_runs_out(
    pattern: &str,
    round: &str,
    end: &str,
    alone: Option<bool>,
    filtered: Option<bool>,
) -> TestResult {
    let search = LineSearch::new(Pattern::new(pattern, Flags::default())?);
    let line = round.repeat(1_000_000) + end;
    assert_eq!(search.pattern().try_is_match(&line).ok(), alone);
    assert_eq!(search.try_is_match(&line).ok(), filtered);
    Ok(())
}

/// Checks that a search the backtracking engine takes long over calls its
/// caller's check between rounds and answers as one search does, and that a
/// check that fails ends it: the filter keeps a run of `a`, and the pattern
/// tries each way to split the run before the look-behind fails.
#[test]
fn a_long_search_of_a_line_calls_the_check_between_rounds() -> TestResult {
    let search = LineSearch::new(Pattern::new(STUCK, Flags::default())?);
    let line = "a".repeat(STUCK_RUN);
    let mut checks = 0;
    let found = search.try_is_match_checking(&line, || {
        checks += 1;
        Ok::<(), Infallible>(())
    });
    assert!(matches!(found, Ok(Ok(false))), "{found:?}");
    assert!(checks > 0);
    let endless = "a".repeat(40);
    let stopped = search.try_is_match_checking(&endless, || Err("stopped"));
    assert!(matches!(stopped, Err("stopped")), "{stopped:?}");
    Ok(())
}

/// Checks that the search of a line reads a `$` outside the multiline flag
/// as Python does, before a newline that ends the line as well as at its
/// end. The line filter reads that `$` as the end of the text alone, so a
/// line that ends in a newline is searched without it.
#[test_case("proof.", true; "a line with no newline")]
#[test_case("x proof.\n", true; "a line that ends in a newline")]
#[test_case("proof.\nx", false; "a newline inside the line")]
#[test_case("proof.\n\n", false; "two newlines at the end")]
fn the_search_of_a_line_reads_a_dollar_as_python_does(line: &str, found: bool) -> TestResult {
    let search = LineSearch::new(Pattern::new(r"\bproof\.$", Flags::default())?);
    assert_eq!(search.try_is_match(line)?, found);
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
        support::ran(Pattern::new(&text, flags));
        support::ran(re::warnings(&text, flags));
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
            support::ran(pattern.sub(&replacement, &text.concat()));
        }
    }

    /// Checks that the operations of a pattern agree with each other: a
    /// search finds a match where `is_match` says there is one, and so does
    /// the search of a line through its filter; a match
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
        let search = LineSearch::new(Pattern::new(pattern.as_str(), flags).map_err(|error| TestCaseError::fail(error.to_string()))?);
        prop_assert_eq!(search.try_is_match(&text).ok(), Some(pattern.is_match(&text)));
        let any_line = wiki_pytext::text::split_lines(&text).any(|line| pattern.is_match(line));
        if let Some(exact) = search.text_match(&text) {
            prop_assert_eq!(exact, any_line);
        }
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
