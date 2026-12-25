//! Tests for strict settings, plain JSON files and Python's JSON writer.

use std::thread;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::json;
use wiki_pytext::json::Constant;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::LoadError;
use wiki_pytext::json::StrictLoadError;
use wiki_pytext::json::Value;

use crate::support::TestResult;

/// Checks that replacing a duplicate key discards its invalid value and keeps its first place.
#[test]
fn escaped_duplicate_keys_replace_only_the_value() -> TestResult {
    let input = r#"{"outer":{"é":"\ud800","a":true,"\u00e9":[2]}}"#;
    assert_eq!(
        json::strict_loads(input),
        Err(StrictLoadError::DuplicateKey("'é'".into()))
    );
    let value = json::loads(input)?;
    assert_eq!(value.py_repr(), "{'outer': {'é': [2], 'a': True}}");
    assert_eq!(
        json::dumps(&value, DumpOptions::default()),
        r#"{"outer": {"\u00e9": [2], "a": true}}"#
    );
    Ok(())
}

/// Checks that strict parsing rejects constants and overflow while plain parsing keeps the value.
#[test_case("NaN", StrictLoadError::Constant(Constant::NaN), "NaN"; "nan")]
#[test_case("Infinity", StrictLoadError::Constant(Constant::Infinity), "Infinity"; "infinity")]
#[test_case("-Infinity", StrictLoadError::Constant(Constant::NegativeInfinity), "-Infinity"; "negative infinity")]
#[test_case("1e400", StrictLoadError::TooLarge, "Infinity"; "exponent overflow")]
#[test_case(&"9".repeat(309), StrictLoadError::TooLarge, &"9".repeat(309); "integer outside double range")]
fn settings_require_finite_numbers(
    input: &str,
    refusal: StrictLoadError,
    plain: &str,
) -> TestResult {
    assert_eq!(json::strict_loads(input), Err(refusal));
    assert_eq!(
        json::dumps(&json::loads(input)?, DumpOptions::default()),
        plain
    );
    Ok(())
}

/// Checks that the strict reader reports a duplicate at object close and a surrogate at document end.
#[test_case(r#"{"k":1,"k":2,"x":NaN}"#, StrictLoadError::Constant(Constant::NaN); "constant inside the same object")]
#[test_case(r#"[{"k":1,"k":2}, NaN]"#, StrictLoadError::DuplicateKey("'k'".into()); "constant after object close")]
#[test_case(r#"["\ud800",{"k":1,"k":2}]"#, StrictLoadError::DuplicateKey("'k'".into()); "surrogate before duplicate")]
#[test_case(r#"{"\ud800":1,"\uD800":2}"#, StrictLoadError::DuplicateKey(r"'\ud800'".into()); "surrogate in duplicate key")]
#[test_case(r#"{"\ud800":1,"�":2}"#, StrictLoadError::LoneSurrogate(0xd800); "surrogate and replacement character are distinct")]
fn strict_errors_follow_document_order(input: &str, expected: StrictLoadError) {
    assert_eq!(json::strict_loads(input), Err(expected));
}

/// Checks that both readers report Python's first syntax error in code points.
#[test_case("", "Expecting value: line 1 column 1 (char 0)"; "empty input")]
#[test_case("{\n\"é\": [-", "Expecting value: line 2 column 7 (char 8)"; "bare minus after multibyte key")]
#[test_case("[1,\r\n x]", "Expecting value: line 2 column 2 (char 6)"; "carriage return before newline")]
#[test_case("{1: 2}", "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"; "unquoted key")]
#[test_case(r#"{"a" 1}"#, "Expecting ':' delimiter: line 1 column 6 (char 5)"; "missing colon")]
#[test_case("[1.5E-]", "Expecting ',' delimiter: line 1 column 5 (char 4)"; "unfinished exponent")]
#[test_case("[\n\"é\", \"🙂\" 2]", "Expecting ',' delimiter: line 2 column 10 (char 11)"; "multibyte characters")]
#[test_case(r#"{"a":1,"\u0061":2,}"#, "Illegal trailing comma before end of object: line 1 column 18 (char 17)"; "syntax before duplicate check")]
#[test_case(r#"["\ud800",]"#, "Illegal trailing comma before end of array: line 1 column 10 (char 9)"; "syntax before surrogate check")]
#[test_case(r#""abc\"#, "Unterminated string starting at: line 1 column 1 (char 0)"; "dangling backslash")]
#[test_case("{\"a\":\n  \"é\n\"}", "Invalid control character at: line 2 column 5 (char 10)"; "raw newline in string")]
#[test_case(r#""é\q""#, r"Invalid \escape: line 1 column 3 (char 2)"; "unknown escape")]
#[test_case(r#"["é","🙂\u00"]"#, r"Invalid \uXXXX escape: line 1 column 9 (char 8)"; "short unicode escape")]
#[test_case(r#""\ud800\u12g4""#, r"Invalid \uXXXX escape: line 1 column 9 (char 8)"; "malformed second surrogate")]
#[test_case(r#""\ud800" x"#, "Extra data: line 1 column 10 (char 9)"; "trailing data before surrogate check")]
#[test_case("\u{feff}[]", "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)"; "byte order mark")]
fn syntax_errors_locate_the_first_fault(input: &str, expected: &str) {
    let strict = json::strict_loads(input).expect_err("invalid settings JSON");
    let plain = json::loads(input).expect_err("invalid JSON");
    assert_eq!(strict.to_string(), expected);
    assert_eq!(plain.to_string(), expected);
    assert!(matches!(strict, StrictLoadError::Syntax(_)));
    assert!(matches!(plain, LoadError::Syntax(_)));
}

/// Checks that escaped code units pair only with a real adjacent low surrogate.
#[test_case(r#""\ud800""#, 0xd800; "unpaired high")]
#[test_case(r#""\udc00""#, 0xdc00; "unpaired low")]
#[test_case(r#""\ud800\ud83d\ude00""#, 0xd800; "high before a valid pair")]
#[test_case(r#""\\ud83d\ude00""#, 0xde00; "escaped backslash")]
#[test_case(r#"{"a":["\udfff"],"\ud800":true}"#, 0xdfff; "first surrogate in nested value")]
fn both_readers_name_the_first_lone_surrogate(input: &str, first: u16) {
    assert_eq!(
        json::strict_loads(input),
        Err(StrictLoadError::LoneSurrogate(first))
    );
    assert_eq!(json::loads(input), Err(LoadError::UnheldSurrogate(first)));
}

/// Checks that both readers preserve escape values and distinguish JSON and Python quoting.
#[test]
fn escaped_strings_decode_before_rendering() -> TestResult {
    let input = r#"[null,true,false,[],{},"\"\\\/\b\f\n\r\t\u0001\u00e9\uD83D\ude00"]"#;
    for value in [json::strict_loads(input)?, json::loads(input)?] {
        assert_eq!(
            value.py_repr(),
            r#"[None, True, False, [], {}, '"\\/\x08\x0c\n\r\t\x01é😀']"#
        );
        assert_eq!(
            json::dumps(&value, DumpOptions::default()),
            r#"[null, true, false, [], {}, "\"\\/\b\f\n\r\t\u0001\u00e9\ud83d\ude00"]"#
        );
    }
    Ok(())
}

/// Checks that file output keeps key order and numeric precision, with sorting only on request.
#[test]
fn files_preserve_nested_keys_and_large_numbers() -> TestResult {
    let value = json::strict_loads(
        r#"{"z":{"é":"😀\n","a":18446744073709551617},"a":[-0,-0.0,1e-5,1e-4,1e15,1e16]}"#,
    )?;
    let file = DumpOptions {
        indent: Some(2),
        ..DumpOptions::default()
    };
    assert_eq!(
        json::dumps(&value, file),
        r#"{
  "z": {
    "\u00e9": "\ud83d\ude00\n",
    "a": 18446744073709551617
  },
  "a": [
    0,
    -0.0,
    1e-05,
    0.0001,
    1000000000000000.0,
    1e+16
  ]
}"#
    );

    let sorted = DumpOptions {
        sort_keys: true,
        ensure_ascii: false,
        ..DumpOptions::default()
    };
    assert_eq!(
        json::dumps(&value, sorted),
        r#"{"a": [0, -0.0, 1e-05, 0.0001, 1000000000000000.0, 1e+16], "z": {"a": 18446744073709551617, "é": "😀\n"}}"#
    );
    Ok(())
}

/// Checks that strict depth is counted before parsing, skipping brackets in strings.
#[test]
fn settings_allow_127_open_containers() -> TestResult {
    let leaf = r#"{"x":"\"[{"}"#;
    let deepest = format!("{}{leaf}{}", "[".repeat(126), "]".repeat(126));
    json::strict_loads(&deepest)?;
    let opens = "[".repeat(128);
    for input in [
        format!("[{deepest}]"),
        format!("!{opens}"),
        format!("][{opens}"),
    ] {
        assert_eq!(
            json::strict_loads(&input),
            Err(StrictLoadError::Nesting),
            "{input}"
        );
    }
    // A leading close takes the count below zero.
    assert!(matches!(
        json::strict_loads(&format!("]{opens}")),
        Err(StrictLoadError::Syntax(_))
    ));
    let unfinished = json::strict_loads(&format!("\"{opens}")).unwrap_err();
    assert_eq!(
        unfinished.to_string(),
        "Unterminated string starting at: line 1 column 1 (char 0)"
    );
    Ok(())
}

/// Checks that a worker can read, render and drop 512 nested arrays and objects on a 2 MiB stack.
#[test]
fn plain_files_allow_512_open_containers() -> TestResult {
    thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| -> TestResult {
            let deepest = format!("{}1{}", r#"{"a": ["#.repeat(256), "]}".repeat(256));
            let value = json::loads(&deepest)?;
            assert_eq!(json::dumps(&value, DumpOptions::default()), deepest);
            assert_eq!(value.py_repr(), deepest.replace('"', "'"));
            assert_eq!(
                json::loads(&format!("[{deepest}]")),
                Err(LoadError::TooDeep)
            );
            Ok(())
        })?
        .join()
        .map_err(|_panic| anyhow::anyhow!("nested JSON worker panicked"))?
}

/// Checks that plain files count digits without the sign and fail on the first limit reached.
#[test]
fn integer_and_depth_errors_follow_input_order() -> TestResult {
    let digits = "9".repeat(4_300);
    let at_limit = format!("-{digits}");
    assert_eq!(json::loads(&at_limit)?.py_repr(), at_limit);
    let large = format!("{at_limit}9");
    assert_eq!(json::strict_loads(&large), Err(StrictLoadError::TooLarge));
    let opens = "[".repeat(513);
    for (input, expected) in [
        (format!("{opens}{large}"), LoadError::TooDeep),
        (format!("[{large},{opens}"), LoadError::Digits(4_301)),
        (format!(r#"["\ud800",{large}]"#), LoadError::Digits(4_301)),
    ] {
        assert_eq!(json::loads(&input), Err(expected));
    }
    assert!(matches!(
        json::loads(&format!("[1 2,{opens}")),
        Err(LoadError::Syntax(_))
    ));
    Ok(())
}

proptest! {
    /// Checks that escaped keys and values survive both readers under each output style.
    #[test]
    fn readers_preserve_unicode_strings(
        key in any::<String>(),
        strings in prop::collection::vec(any::<String>(), 0..8),
        indent in prop::option::of(0..4_usize),
        ensure_ascii: bool,
    ) {
        let list = Value::List(strings.into_iter().map(Value::Str).collect());
        let value = Value::Dict(vec![(key, list)]);
        let options = DumpOptions { indent, ensure_ascii, ..DumpOptions::default() };
        let output = json::dumps(&value, options);
        let strict = json::strict_loads(&output)?;
        prop_assert_eq!(&strict, &value);
        prop_assert_eq!(json::loads(&output)?, value);
    }

    /// Checks that parsed integers compare by signed magnitude even beyond a machine word.
    #[test]
    fn signed_integer_order(left: i128, right: i128) {
        let (Value::Int(a), Value::Int(b)) =
            (json::loads(&left.to_string())?, json::loads(&right.to_string())?)
        else {
            return Err(TestCaseError::fail("expected two integers"));
        };
        prop_assert_eq!(a.cmp(&b), left.cmp(&right));
    }
}
