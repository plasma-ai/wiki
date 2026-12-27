//! Settings validation and the JSON representation used by files and commands.

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::json;
use wiki_pytext::json::ParseError;
use wiki_pytext::json::Value;

use crate::support::TestResult;

/// Checks nested object keys after decoding escapes and rejects data that cannot round-trip.
#[test_case(r#"{"outer":{"é":1,"\u00e9":[2]}}"#, ParseError::DuplicateKey("'é'".into()); "escaped duplicate")]
#[test_case("NaN", ParseError::Constant("NaN"); "nan")]
#[test_case("Infinity", ParseError::Constant("Infinity"); "infinity")]
#[test_case("-Infinity", ParseError::Constant("-Infinity"); "negative infinity")]
#[test_case("1e400", ParseError::TooLarge; "exponent overflow")]
#[test_case(&"9".repeat(309), ParseError::TooLarge; "integer outside double range")]
#[test_case(r#"{"a":["\udfff"]}"#, ParseError::LoneSurrogate(0xdfff); "unpaired low surrogate")]
#[test_case(r#"{"\ud800":1,"�":2}"#, ParseError::LoneSurrogate(0xd800); "unpaired high surrogate in a key")]
#[test_case(r#""\\ud83d\ude00""#, ParseError::LoneSurrogate(0xde00); "escaped backslash")]
fn invalid_values_are_refused(input: &str, reason: ParseError) {
    assert_eq!(json::parse(input), Err(reason));
}

/// Checks character positions across lines, escapes and multibyte characters.
#[test_case("{\n\"é\": [-", "line 2 column 7"; "bare minus")]
#[test_case("[1,\r\n x]", "line 2 column 2"; "Windows line endings")]
#[test_case("[\n\"é\", \"🙂\" 2]", "line 2 column 10"; "missing comma")]
#[test_case(r#"{"a":1,}"#, "line 1 column 7"; "trailing comma")]
#[test_case(r#""é\q""#, "line 1 column 3"; "unknown escape")]
#[test_case(r#"["é","🙂\u00"]"#, "line 1 column 8"; "short unicode escape")]
#[test_case("[2.]", "line 1 column 4"; "missing fractional part")]
#[test_case("[1e-]", "line 1 column 5"; "missing exponent")]
fn syntax_errors_locate_the_first_fault(input: &str, position: &str) {
    let error = json::parse(input).expect_err("invalid JSON");
    assert!(error.to_string().contains(position), "{error}");
}

/// A file can be reformatted without changing key order, integer IDs or text.
#[test]
fn file_values_survive_a_round_trip() -> TestResult {
    let value = json::parse(
        r#"{"z":{"é":"\ud83d\ude00\n","a":18446744073709551617},"a":[-0,-0.0,1e-5,1e15,true,null]}"#,
    )?;
    let output = json::pretty(&value);
    assert_eq!(json::parse(&output)?, value);
    assert!(output.contains(r#""a": 18446744073709551617"#), "{output}");
    assert!(output.contains(r#""é": "😀\n""#), "{output}");
    Ok(())
}

/// The depth counts containers, including objects, and skips quoted brackets.
#[test]
fn settings_allow_127_open_containers() -> TestResult {
    let leaf = r#"{"x":"\"[{"}"#;
    let deepest = format!("{}{leaf}{}", "[".repeat(126), "]".repeat(126));
    json::parse(&deepest)?;
    assert_eq!(
        json::parse(&format!("[{deepest}]")),
        Err(ParseError::Nesting)
    );
    Ok(())
}

proptest! {
    /// Checks that escaped keys and values round-trip through UTF-8 files.
    #[test]
    fn files_preserve_unicode_strings(
        key in any::<String>(),
        strings in prop::collection::vec(any::<String>(), 0..8),
    ) {
        let list = Value::List(strings.into_iter().map(Value::Str).collect());
        let value = Value::Dict(vec![(key, list)]);
        let output = json::pretty(&value);
        prop_assert_eq!(json::parse(&output)?, value);
    }

    /// Checks that numeric output preserves every finite value, including signed zero.
    #[test]
    fn finite_numbers_round_trip(bits in any::<u64>()) {
        let number = f64::from_bits(bits);
        prop_assume!(number.is_finite());
        let Value::Float(parsed) = json::parse(&json::pretty(&Value::Float(number)))? else {
            return Err(TestCaseError::fail("a float must remain a float"));
        };
        prop_assert_eq!(parsed.to_bits(), bits);
    }

    /// Checks that parsed integers compare by signed magnitude even beyond a machine word.
    #[test]
    fn signed_integer_order(left: i128, right: i128) {
        let (Value::Int(a), Value::Int(b)) =
            (json::parse(&left.to_string())?, json::parse(&right.to_string())?)
        else {
            return Err(TestCaseError::fail("expected two integers"));
        };
        prop_assert_eq!(a.cmp(&b), left.cmp(&right));
    }
}
