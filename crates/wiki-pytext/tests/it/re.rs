//! Tests for Python patterns, capture spans and line searches.

use std::ops::Range;
use std::thread;

use anyhow::Context as _;
use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::re;
use wiki_pytext::re::CompileError;
use wiki_pytext::re::Construct;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Hint;
use wiki_pytext::re::InvalidReplacementError;
use wiki_pytext::re::LineSearch;
use wiki_pytext::re::Pattern;
use wiki_pytext::re::Replacement;

use crate::support::TestResult;

/// Checks that lookbehind and backreferences preserve byte positions and absent groups.
#[test]
fn named_captures_point_into_the_original_utf8() -> TestResult {
    let pattern = Pattern::new(
        r"(?<=:)(?P<word>\w+)-(?P=word)(?P<punct>!)?",
        Flags::default(),
    )?;
    assert_eq!(
        pattern.group_names().collect::<Vec<_>>(),
        [("word", 1), ("punct", 2)]
    );
    let text = "é:猫-猫 :a-a! :x-y";
    let matches: Vec<_> = pattern
        .finditer(text)
        .map(|found| {
            (
                found.range(),
                found.name("word"),
                found.span(1),
                found.name("punct"),
            )
        })
        .collect();
    assert_eq!(
        matches,
        [
            (3..10, Some("猫"), Some(3..6), None),
            (12..16, Some("a"), Some(12..13), Some("!")),
        ]
    );
    Ok(())
}

/// Checks that a replacement expands captures from each match and decodes its own escapes.
#[test_case(r"[\g<clé>:\2/\g<0>]", "é! + é", "[é:!/é!] + [é:/é]"; "named optional and whole match")]
#[test_case(r"\g<1>0\1", "é", "é0é"; "digit after an explicit group number")]
#[test_case(r"\101\377\011\08", "é", "Aÿ\t\x008"; "three octal digits and leading zero")]
#[test_case(r"\a\b\f\n\r\t\v\\\-", "é", "\x07\x08\x0c\n\r\t\x0b\\\\-"; "controls backslash and literal punctuation")]
fn replacements_expand_groups_and_escapes(
    template: &str,
    text: &str,
    expected: &str,
) -> TestResult {
    let pattern = Pattern::new("(?P<clé>é)([!?])?", Flags::default())?;
    let replacement = Replacement::new(template, &pattern)?;
    assert_eq!(pattern.try_sub(&replacement, text)?, expected);
    Ok(())
}

/// Checks that replacement syntax errors locate the bad escape or group in the template.
#[test_case(r"\g", "missing < at position 2"; "missing opening bracket")]
#[test_case("é\n\\g<", "missing group name at position 5 (line 2, column 4)"; "missing group after newline")]
#[test_case(r"\g<1", "missing >, unterminated name at position 3"; "missing closing bracket")]
#[test_case(r"\g<a-b>", "bad character in group name 'a-b' at position 3"; "invalid identifier")]
#[test_case(r"\g<007>", "invalid group reference 7 at position 3"; "explicit missing group")]
#[test_case(r"\12", "invalid group reference 12 at position 1"; "two digits are a group number")]
#[test_case(r"\g<0099999999999999999999999>", "invalid group reference 99999999999999999999999 at position 3"; "group beyond machine word")]
#[test_case(r"\400", r"octal escape value \400 outside of range 0-0o377 at position 0"; "octal overflow")]
#[test_case(r"\x41", r"bad escape \x at position 0"; "hex escapes only in patterns")]
#[test_case(r"\", "bad escape (end of pattern) at position 0"; "incomplete escape")]
fn invalid_replacements_use_python_locations(template: &str, expected: &str) -> TestResult {
    let pattern = Pattern::new("(a)", Flags::default())?;
    let error = Replacement::new(template, &pattern).expect_err("invalid replacement");
    assert_eq!(error.to_string(), expected);
    assert!(matches!(error, InvalidReplacementError::Invalid { .. }));
    Ok(())
}

/// Checks that an unknown name and an oversized group number have distinct errors.
#[test]
fn replacement_references_require_a_known_group() -> TestResult {
    let pattern = Pattern::new("(?P<word>a)!", Flags::default())?;
    let unknown = Replacement::new(r"\g<other>", &pattern).unwrap_err();
    assert!(matches!(unknown, InvalidReplacementError::UnknownGroup { name } if name == "other"));

    let zeros = "0".repeat(4_299);
    let valid = Replacement::new(&format!(r"\g<{zeros}1>"), &pattern)?;
    assert_eq!(pattern.try_sub(&valid, "a!")?, "a");
    assert!(matches!(
        Replacement::new(&format!(r"\g<{zeros}01>"), &pattern),
        Err(InvalidReplacementError::Digits(4_301))
    ));
    Ok(())
}

/// Checks that an anchored search can retry a longer alternative at the same position.
#[test]
fn full_match_retries_an_alternative() -> TestResult {
    let pattern = Pattern::new("a|ab", Flags::default())?;
    assert_eq!(pattern.search("ab").context("search")?.as_str(), "a");
    assert_eq!(pattern.match_start("ab").context("prefix")?.as_str(), "a");
    assert_eq!(
        pattern.fullmatch("ab").context("full match")?.as_str(),
        "ab"
    );
    assert_eq!(pattern.search("xab").context("later match")?.range(), 1..2);
    assert!(pattern.match_start("xab").is_none());
    Ok(())
}

/// Checks that iteration follows Python's match order and keeps the last participating capture.
#[test_case(".*?", "é", &[(0..0, None), (0..2, None), (2..2, None)]; "nonempty match immediately after empty")]
#[test_case(r"\B", "", &[(0..0, None)]; "empty text has a nonboundary")]
#[test_case("(a*)?", "", &[(0..0, Some(0..0))]; "empty capture participates once")]
#[test_case("(a+)*", "aaa", &[(0..3, Some(0..3)), (3..3, None)]; "no participation at end")]
#[test_case(r"(?i)(?-i:(a)\1)", "aa aA AA", &[(0..2, Some(0..1))]; "backreference outside ignore case")]
#[test_case(r"\ba\b|\bab\b", "ab é a", &[(0..2, None), (6..7, None)]; "shared boundaries retry a longer alternative")]
#[test_case(r"\Baa\B|\Bbb\B", "aaa xbbx", &[(5..7, None)]; "shared nonboundaries")]
#[test_case(r"(a+?)*a(?=)", "aaaa", &[(0..4, Some(2..3))]; "lazy repeat under star")]
#[test_case(r"(a+?)*?b(?=)", "aaab", &[(0..4, Some(2..3))]; "lazy repeat under lazy star")]
#[test_case(r"(a+?)*b|(?=x)", "aaab", &[(0..4, Some(2..3))]; "repeat beside lookahead")]
#[test_case(r"(?:a+?)*a(?=)", "aaab", &[(0..3, None)]; "noncapturing repeat")]
#[test_case(r"(?s)(.+?){0,}.(?=)", "ab\ncd", &[(0..5, Some(3..4))]; "counted star over newline")]
#[test_case(r"a{2,}b*?a*(?=)", "aab", &[(0..2, None)]; "lazy repeat between repeats")]
#[test_case(r"(b+.*?b*)(?=)", "bab", &[(0..1, Some(0..1)), (2..3, Some(2..3))]; "lazy repeat inside capture")]
fn iteration_keeps_the_last_capture(
    source: &str,
    text: &str,
    expected: &[(Range<usize>, Option<Range<usize>>)],
) -> TestResult {
    let pattern = Pattern::new(source, Flags::default())?;
    let found: Vec<_> = pattern
        .finditer(text)
        .map(|m| (m.range(), m.span(1)))
        .collect();
    assert_eq!(found, expected);
    Ok(())
}

/// Checks that classes and scoped flags use Python's character rules.
#[test_case(r"\w+", "²٣e\u{301}", &["²٣e"]; "word includes superscript but not combining mark")]
#[test_case(r"\d+", "²٣e\u{301}", &["٣"]; "decimal digit only")]
#[test_case(r"[^\D\S]", "٠ 9", &[]; "intersection of digits and spaces")]
#[test_case(r"\s+", "a\x1cb\u{3000}", &["\x1c", "\u{3000}"]; "python whitespace")]
#[test_case(r"(?i)[a-z]+", "İıſKßA", &["İıſK", "A"]; "unicode case variants in range")]
#[test_case(r"(?i)[d-pa-ka-kA-K]+", "İıſKAPq", &["İı", "KAP"]; "overlapping and duplicate ranges")]
#[test_case(r"(?i)straße", "Straße STRASSE STRAẞE", &["Straße", "STRAẞE"]; "case insensitive without expansion")]
#[test_case(r"(?i:k)(?-i:i)", "Ki KI Ki ki", &["Ki", "Ki", "ki"]; "flag scope")]
#[test_case(r"(?x) a \x20 b \# # tail", "a b#", &["a b#"]; "escaped comment in verbose mode")]
#[test_case(r"(?m)^a.$", "ab\nac\nad", &["ab", "ac", "ad"]; "multiline anchors")]
#[test_case(r"(?m)\A\101{1}", "A\nA", &["A"]; "absolute start and octal literal")]
#[test_case(r"\377[\b]", "ÿ\x08ÿa", &["ÿ\x08"]; "backspace inside class")]
#[test_case(r"(?i)[\U00010400-\U00010402]+", "𐐀𐐩𐐃", &["𐐀𐐩"]; "supplementary case pairs")]
#[test_case(r"\w+\z", "é\n", &[]; "strict end after final newline")]
fn python_classes_and_flags(source: &str, text: &str, expected: &[&str]) -> TestResult {
    let pattern = Pattern::new(source, Flags::default())?;
    assert_eq!(pattern.findall(text), expected);
    Ok(())
}

/// Checks that one pattern can be shared across lines with different word and end boundaries.
#[test]
fn threads_share_one_pattern_across_line_endings() -> TestResult {
    let pattern = Pattern::new(r"\b(\w+)$", Flags::default())?;
    thread::scope(|scope| {
        for (line, expected) in [
            ("# Heading", Some("Heading")),
            ("## n²", Some("n²")),
            ("# no!", None),
            ("first\né\n", Some("é")),
            ("first\nlast\n\n", None),
        ] {
            let pattern = &pattern;
            scope.spawn(move || {
                assert_eq!(
                    pattern.search(line).and_then(|found| found.get(1)),
                    expected,
                    "{line:?}"
                );
            });
        }
    });
    Ok(())
}

/// Checks that syntax errors win over unsupported constructs and count positions in code points.
#[test_case("é\n🙂[b-a]", "bad character range b-a at position 4 (line 2, column 3)"; "unicode multiline")]
#[test_case("(?>a)(", "missing ), unterminated subpattern at position 5"; "syntax after atomic group")]
#[test_case(r"\", "bad escape (end of pattern) at position 0"; "dangling escape")]
#[test_case(r"\q", r"bad escape \q at position 0"; "unknown escape")]
#[test_case(r"[\q]", r"bad escape \q at position 1"; "unknown class escape")]
#[test_case(r"\400", r"octal escape value \400 outside of range 0-0o377 at position 0"; "octal outside class")]
#[test_case("(?(0)a)", "bad group number at position 3"; "zero group condition")]
#[test_case("(?(missing)a)", "unknown group name 'missing' at position 3"; "unknown group condition")]
#[test_case("(a)\n(?(2)b)", "invalid group reference 2 at position 7 (line 2, column 4)"; "invalid conditional reference")]
#[test_case(r"(?(099999999999999999999999)b)", "invalid group reference 99999999999999999999999 at position 3"; "reference beyond machine word")]
#[test_case(r"(?P<n>a)(?(n)b|c|d)", "conditional backref with more than two branches at position 16"; "third conditional branch")]
#[test_case(r"\1(a)", "invalid group reference 1 at position 1"; "forward reference")]
#[test_case(r"(a\1)", "cannot refer to an open group at position 2"; "open group")]
#[test_case(r"(?<=(a)\1)", "cannot refer to group defined in the same lookbehind subpattern at position 9"; "local lookbehind group")]
#[test_case(r"(?P<a>a)(?P<a>b)", "redefinition of group name 'a' as group 2; was group 1 at position 12"; "duplicate name")]
#[test_case(r"(?P<a\b>x)", r"bad character in group name 'a\\b' at position 4"; "name quoting")]
#[test_case("(?P<>x)", "missing group name at position 4"; "empty group name")]
#[test_case("(?P", "unexpected end of pattern at position 3"; "incomplete named group")]
#[test_case("(?P>", "unknown extension ?P> at position 1"; "unknown group syntax")]
#[test_case("(?<", "unexpected end of pattern at position 3"; "incomplete lookbehind")]
#[test_case(r"(?<x", "unknown extension ?<x at position 1"; "unknown extension")]
#[test_case("(?i-", "missing flag at position 4"; "missing flag after minus")]
#[test_case("(?-a:b)", "bad inline flags: cannot turn off flags 'a', 'u' and 'L' at position 4"; "scoped ascii removal")]
#[test_case(r"(?au:a)", "bad inline flags: flags 'a', 'u' and 'L' are incompatible at position 4"; "conflicting flags")]
#[test_case(r"(?i-i:a)", "bad inline flags: flag turned on and off at position 5"; "same flag twice")]
#[test_case(r"(?x) a (?i)", "global flags not at the start of the expression at position 7"; "late flag in verbose mode")]
#[test_case(r"(?L)a", "bad inline flags: cannot use 'L' flag with a str pattern at position 3"; "locale flag on text")]
#[test_case(r"[\400]", r"octal escape value \400 outside of range 0-0o377 at position 1"; "octal in class")]
#[test_case(r"\U00110000", r"bad escape \U00110000 at position 0"; "past unicode")]
#[test_case(r"\x4g", r"incomplete escape \x4 at position 0"; "incomplete hex escape")]
#[test_case(r"[\N]", "missing { at position 3"; "malformed named character")]
#[test_case(r"[a-\w]", r"bad character range a-\w at position 1"; "class escape as range endpoint")]
#[test_case(r"[a-", "unterminated character set at position 0"; "unclosed range")]
#[test_case(r"a{2,1}", "min repeat greater than max repeat at position 2"; "reversed counts")]
#[test_case(r"a{4294967295}", "the repetition number is too large"; "repeat at reserved limit")]
#[test_case("^*", "nothing to repeat at position 1"; "repeat of an assertion")]
#[test_case("a**", "multiple repeat at position 2"; "nested quantifier")]
#[test_case("(?<=a{0,70000})", "look-behind requires fixed-width pattern"; "variable width")]
#[test_case("(?<=(?<=a+)a{4294967294}aa)", "looks too much behind"; "outer width checked first")]
#[test_case("(?<=a+)(?<=a{4294967294}aa)", "look-behind requires fixed-width pattern"; "first of two lookbehinds")]
fn invalid_patterns_use_python_locations(source: &str, expected: &str) {
    let error = Pattern::new(source, Flags::default()).expect_err("rejected pattern");
    assert_eq!(error.to_string(), expected);
    assert!(matches!(error, CompileError::Invalid { .. }));
}

/// Checks that the first unsupported construct is identified separately from a syntax error.
#[test_case("(?>a)b*+", "atomic group"; "atomic group before possessive repeat")]
#[test_case("(?>a*+)", "atomic group"; "atomic group containing possessive repeat")]
#[test_case("a*+(?>b)", "possessive quantifier"; "possessive repeat before atomic group")]
#[test_case("(a)(?(1)b|c)", "conditional group"; "conditional")]
#[test_case("(a)(?(1)(?>b)|c)", "conditional group"; "conditional containing atomic group")]
#[test_case(r"(?a)\w", "flag a"; "ascii flag")]
#[test_case(r"[b-\N{LATIN SMALL LETTER A}]", "named character"; "range with named endpoint")]
#[test_case(r"\N{BULLET}(", "named character"; "named character before invalid syntax")]
#[test_case(r"(?i)(a)\1", "backreference under flag i"; "case insensitive reference")]
#[test_case("(a*)*", "repeat of what can match the empty text"; "repeated star")]
#[test_case("(?:a|)+?", "repeat of what can match the empty text"; "lazy repeat with empty alternative")]
#[test_case("(x?){2}", "repeat of what can match the empty text"; "counted optional group")]
fn unsupported_constructs_are_named(source: &str, expected: &str) {
    let error = Pattern::new(source, Flags::default()).expect_err("rejected pattern");
    let CompileError::Unsupported { construct } = error else {
        panic!("expected an unsupported pattern, got {error:?}");
    };
    assert_eq!(construct.to_string(), expected);
}

/// Checks that warnings keep their source order while hints are grouped even for invalid syntax.
#[test]
fn warnings_survive_a_later_syntax_error() -> TestResult {
    let source = "[a&&b][[x][b||c][x~~z][a--b]";
    let warnings: Vec<_> = re::warnings(source, Flags::default())
        .into_iter()
        .map(|warning| warning.to_string())
        .collect();
    assert_eq!(
        warnings,
        [
            "Possible set intersection at position 2",
            "Possible nested set at position 7",
            "Possible set union at position 12",
            "Possible set symmetric difference at position 18",
            "Possible set difference at position 24",
        ]
    );
    assert_eq!(re::hints(source)?, [Hint::NestedSet, Hint::SetOperation]);
    Ok(())
}

/// Checks that only a complete number counts toward Python's digit limit, including initial zeros.
#[test]
fn numeric_errors_precede_hints_and_group_validation() -> TestResult {
    let zeros = "0".repeat(4_300);
    let count = format!("{zeros}1");
    let at_limit = format!("a{{{zeros}}}");
    assert!(
        Pattern::new(&at_limit, Flags::default())?
            .fullmatch("")
            .is_some()
    );
    for source in [
        format!("[[a]a{{{count}}}"),
        format!("a{{5,{count}}}"),
        format!("(a)(?({count})a)"),
    ] {
        let error = Pattern::new(&source, Flags::default()).unwrap_err();
        assert!(matches!(error, CompileError::Digits(4_301)), "{error:?}");
        assert!(matches!(
            re::hints(&source),
            Err(CompileError::Digits(4_301))
        ));
    }
    let too_large = format!("a{{99999999999,{count}}}");
    let error = Pattern::new(&too_large, Flags::default()).unwrap_err();
    assert_eq!(error.to_string(), "the repetition number is too large");
    let unfinished = format!("a{{{count},");
    assert!(Pattern::new(&unfinished, Flags::default())?.is_match(&unfinished));
    Ok(())
}

/// Checks that twenty nested optional alternatives still match and the next level is refused.
#[test_case(r"\b"; "word boundary")]
#[test_case("$"; "end of line")]
fn nested_groups_compile_to_depth_twenty(leaf: &str) -> TestResult {
    let group = format!("{}{}{}", "(".repeat(20), leaf, "|y)?".repeat(20));
    let pattern = Pattern::new(&format!("{group}|z"), Flags::default())?;
    assert!(pattern.try_fullmatch("y")?.is_some());
    assert!(pattern.try_search("é y\ny\n")?.is_some());
    let error = Pattern::new(&format!("({group}|y)?|z"), Flags::default()).expect_err("depth 21");
    assert_eq!(
        error.to_string(),
        "unsupported construct: groups nested too deep"
    );
    Ok(())
}

/// Checks that nesting and other unsupported syntax are reported in source order.
#[test]
fn nesting_is_reported_where_the_group_opens() {
    let deep = format!("{}a*+{}", "(".repeat(21), ")".repeat(21));
    assert!(matches!(
        Pattern::new(&deep, Flags::default()),
        Err(CompileError::Unsupported {
            construct: Construct::Nesting
        })
    ));
    assert!(matches!(
        Pattern::new(&format!("(?>x){deep}"), Flags::default()),
        Err(CompileError::Unsupported {
            construct: Construct::AtomicGroup
        })
    ));
}

/// Checks that syntax and warnings beyond the compile limit survive until the parser's own limit.
#[test]
fn parsing_continues_through_a_hundred_levels() -> TestResult {
    let source = format!("{}a{}[[b](", "(".repeat(100), ")".repeat(100));
    assert!(matches!(
        Pattern::new(&source, Flags::default()),
        Err(CompileError::Invalid {
            position: Some(205),
            ..
        })
    ));
    assert_eq!(re::hints(&source)?, [Hint::NestedSet]);
    assert!(matches!(
        Pattern::new(&format!("({source}"), Flags::default()),
        Err(CompileError::Unsupported {
            construct: Construct::Nesting
        })
    ));
    let flat = Pattern::new(&"(a)".repeat(1_000), Flags::default())?;
    assert!(flat.is_match(&"a".repeat(1_000)));
    Ok(())
}

/// Checks that an oversized optimization cannot prevent an otherwise supported search.
#[test]
fn size_limits_apply_to_the_pattern_itself() -> TestResult {
    let pattern = Pattern::new(r"^\w{1,255}$", Flags::default())?;
    assert!(pattern.is_match(&"é".repeat(255)));
    for source in [r"(?:\w{1,255}\b){1,50}", r"(?:\w{1,255}$){1,50}"] {
        let pattern = Pattern::new(source, Flags::default())?;
        assert!(pattern.try_is_match("aaa")?, "{source}");
    }
    let lookahead = Pattern::new(r"(?:\w{1,255}(?=a)){1,50}", Flags::default())?;
    assert!(LineSearch::new(lookahead).try_is_match("aaa")?);
    let error = Pattern::new(r"(?:\w{1,255}){1,50}", Flags::default()).unwrap_err();
    let CompileError::Native(cause) = error else {
        panic!("expected a size error, got {error:?}");
    };
    assert!(cause.to_string().contains("size limit"), "{cause}");
    Ok(())
}

/// Checks that Unicode boundary expansion counts toward the native size limit.
#[test_case(&r"\b\B".repeat(2_048); "consecutive assertions")]
#[test_case(&vec![r"\bword\b"; 2_048].join("|"); "shared boundaries")]
fn expanded_assertions_can_exceed_the_size_limit(source: &str) {
    let error = Pattern::new(source, Flags::default()).expect_err("oversized translation");
    let CompileError::Native(cause) = error else {
        panic!("expected a size error, got {error:?}");
    };
    assert!(cause.to_string().contains("size limit"), "{cause}");
}

/// Checks that counted word alternatives still compile within the size limit.
#[test]
fn counted_word_alternatives_compile() -> TestResult {
    let source = vec![r"\b\w{1,255}"; 64].join("|");
    let pattern = Pattern::new(&source, Flags::default())?;
    assert!(pattern.is_match("é"));
    Ok(())
}

/// Checks that a line search can be cancelled and can still finish the same search later.
#[test_case("", false; "miss")]
#[test_case("! word ", true; "match after backtracking")]
fn cancellation_interrupts_backtracking(suffix: &str, expected: bool) -> TestResult {
    let search = LineSearch::new(Pattern::new(r"(\w+\s?)+(?<!\w)$", Flags::default())?);
    // Every split of the first word fails. Only a final word followed by a space can match.
    let line = format!("{}{suffix}", "a".repeat(18));
    let stopped = search.try_is_match_checking(&line, || Err("cancelled"));
    assert!(matches!(stopped, Err("cancelled")), "{stopped:?}");
    assert_eq!(search.try_is_match(&line)?, expected);
    Ok(())
}

/// Checks that a search error ends iteration and a filtered miss still returns a definite answer.
#[test]
fn exhausted_search_is_distinct_from_no_match() -> TestResult {
    let search = LineSearch::new(Pattern::new(r"(?:(?=a)a)*b", Flags::default())?);
    let mut line = "a".repeat(1_000_000);
    assert!(search.pattern().try_is_match(&line).is_err());
    assert!(!search.try_is_match(&line)?);
    line.push('b');
    assert!(search.try_is_match(&line).is_err());
    let mut matches = search.pattern().try_finditer(&line);
    assert!(matches!(matches.next(), Some(Err(_))));
    assert!(matches.next().is_none());
    assert!(search.pattern().try_fullmatch(&line[1..])?.is_some());
    Ok(())
}

/// Checks that a line filter honors the single optional final newline before which `$` matches.
#[test_case("proof.", true; "line end")]
#[test_case("x proof.\n", true; "one final newline")]
#[test_case("proof.\nx", false; "interior newline")]
#[test_case("proof.\n\n", false; "two final newlines")]
fn dollar_allows_one_final_newline(line: &str, expected: bool) -> TestResult {
    let search = LineSearch::new(Pattern::new(r"\bproof\.$", Flags::default())?);
    assert_eq!(search.try_is_match(line)?, expected);
    Ok(())
}

/// Checks that whole-file decisions never mistake a cross-line match for a line match.
#[test_case(r"a(?!)|b{1}", "a\nc", false; "negative lookahead of empty pattern")]
#[test_case(r"a\sb", "a\nb", false; "space across lines")]
#[test_case(r"a[^c]b", "a\nb", false; "negated class across lines")]
#[test_case(r"a[\x00-\x20]b", "a\nb", false; "range across lines")]
#[test_case(r"(?s)a.b", "a\nb", false; "dot all across lines")]
#[test_case(r"a[^\n]+b", "other\na b\n", true; "negated newline")]
#[test_case(r"^b$", "a\nb\nc", true; "anchors inside file")]
#[test_case(r"^$", "a\n", false; "no empty line after final newline")]
#[test_case(r"^$", "a\n\n", true; "internal empty line")]
#[test_case(r"(?<=a)b", "a\nbc", false; "unsatisfied assertion")]
#[test_case(r"(\w)\1", "ab\néé", true; "backreference")]
#[test_case(r"(?i)\bgo\b.{0,16}\bkis\b|\bskip\b.{0,16}\bfox\b", "other\ngo Kıſ", true; "folded literals in one alternative")]
#[test_case(r"planet.{0,8}moon|moon.{0,8}lake", "planet\nmoon", false; "required literals on separate lines")]
#[test_case(r"(?:planet.{0,8}moon|moon.{0,8}lake)?fox", "fox", true; "optional alternatives")]
#[test_case(r"planet.{0,8}moon|(?:never.{1,4}here)?fox", "fox", true; "one arm lacks a required pair")]
#[test_case(r"\bgo.{0,8}west\b|\bcat.{0,8}dog\B", "cat dogs", true; "different trailing boundaries")]
fn whole_file_decisions_agree_with_line_matches(
    source: &str,
    text: &str,
    expected: bool,
) -> TestResult {
    let search = LineSearch::new(Pattern::new(source, Flags::default())?);
    let mut found = false;
    for line in text.split_terminator('\n') {
        found |= search.try_is_match(line)?;
    }
    assert_eq!(found, expected);
    if let Some(answer) = search.text_match(text) {
        assert_eq!(answer, expected);
    }
    Ok(())
}

/// Pattern fragments that exercise Unicode boundaries, assertions and capturing groups.
const PIECES: &[&str] = &[
    "a",
    "é",
    ".",
    r"\w",
    r"\W+",
    r"\d",
    r"\s*",
    r"\b",
    r"\B",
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
    r"\w{1,2}",
    "(?m:$)",
    r"[^\D\S]",
    "[k-mſ]",
    "(a)?",
    "(?<=a{0}b)",
    "(?!b)",
    "a{0}",
    "a??",
    "(?s:.)",
    "(?i:k)",
    r"\Z",
];

/// Pieces that can end in the middle of a token or an expression.
const SYNTAX: &[&str] = &[
    "a", "é", "²", "\n", "\\", "(", ")", "[", "]", "{", "}", "?", "*", "+", "|", "^", "$", "-",
    ",", "0", "1", "<", ">", "=", "!", ":", "#", "i", "m", "s", "u", r"\N{", "(?", "(?P<n>",
    "(?P=n)", r"\101", r"\1", r"\x4", r"\u00e9", "{1,2}", "{,", "(?#", "(?<=", "(?=", "(?!",
    "(?i)", "(?a", "(?-i:", "[^", r"[\b", "-]", r"\-", r"\ ",
];

proptest! {
    /// Checks that incomplete syntax can be diagnosed and warnings point inside the input.
    #[test]
    fn arbitrary_fragments_have_valid_diagnostics(
        pieces in prop::collection::vec(prop::sample::select(SYNTAX), 0..16),
        ignore_case: bool,
        verbose: bool,
    ) {
        let source = pieces.concat();
        let flags = Flags { ignore_case, verbose, ..Flags::default() };
        if let Err(CompileError::Invalid { position: Some(at), .. }) = Pattern::new(&source, flags) {
            prop_assert!(at <= source.chars().count());
        }
        for warning in re::warnings(&source, flags) {
            prop_assert!(warning.position < source.chars().count());
        }
    }

    /// Checks that a redundant always-true assertion leaves spans and per-line results unchanged.
    #[test]
    fn line_filters_and_direct_search_agree(
        pieces in prop::collection::vec(prop::sample::select(PIECES), 1..5),
        text in "[abé²_1 \\n-]{0,12}",
        ignore_case: bool,
        multiline: bool,
        dot_all: bool,
    ) {
        let flags = Flags { ignore_case, multiline, dot_all, ..Flags::default() };
        let source = pieces.concat();
        let compile = |source: &str| Pattern::new(source, flags)
            .map_err(|error| TestCaseError::fail(error.to_string()));
        let direct = compile(&format!("{source}(?=)"))?;
        let search = LineSearch::new(compile(&source)?);
        let spans = |pattern: &Pattern| {
            pattern.finditer(&text)
                .map(|found| (0..=pattern.groups()).map(|group| found.span(group)).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        };
        prop_assert_eq!(spans(search.pattern()), spans(&direct));

        let mut any = false;
        for line in text.split_terminator('\n') {
            let expected = direct.is_match(line);
            prop_assert_eq!(search.try_is_match(line).ok(), Some(expected));
            any |= expected;
        }
        if let Some(answer) = search.text_match(&text) {
            prop_assert_eq!(answer, any);
        }
    }
}
