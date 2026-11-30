//! Tests for the `_probe` command.

use std::fs;
use std::fs::File;

use insta::assert_snapshot;

use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks the long help of the probe. The help of the root does not list the
/// command, which is for a harness.
#[test]
fn help_describes_the_probe() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["_probe", "--help"])?, @"
    Answer for single functions of the engine, for a differential harness

    Reads one request from each line of stdin, a JSON object that names a function and its arguments, and writes one line of JSON for it to stdout: what the function returned, or why the request is not one the probe takes. The answer to a request is written before the next request is read.

    Usage: wiki _probe [OPTIONS]

    Options:
          --list
              List the functions the probe answers for and read no request

      -h, --help
              Print help (see a summary with '-h')

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages
    ");
    Ok(())
}

/// Checks that `--list` names every function the probe answers for, each
/// with the Rust path of what it answers from, and reads no request.
#[test]
fn list_names_every_function_with_its_rust_path() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["_probe", "--list"])?, @r#"
    {"name":"format_link","rust":"wiki_format::index::format_link"}
    {"name":"WHITESPACE","rust":"wiki_pytext::unicode::WHITESPACE"}
    {"name":"LINE_BREAK","rust":"wiki_pytext::unicode::LINE_BREAK"}
    {"name":"PRINTABLE","rust":"wiki_pytext::unicode::PRINTABLE"}
    {"name":"ALPHA","rust":"wiki_pytext::unicode::ALPHA"}
    {"name":"ALNUM","rust":"wiki_pytext::unicode::ALNUM"}
    {"name":"DECIMAL","rust":"wiki_pytext::unicode::DECIMAL"}
    {"name":"IDENTIFIER_START","rust":"wiki_pytext::unicode::IDENTIFIER_START"}
    {"name":"IDENTIFIER_CONTINUE","rust":"wiki_pytext::unicode::IDENTIFIER_CONTINUE"}
    {"name":"CASED","rust":"wiki_pytext::unicode::CASED"}
    {"name":"CASE_IGNORABLE","rust":"wiki_pytext::unicode::CASE_IGNORABLE"}
    {"name":"LOWER","rust":"wiki_pytext::unicode::LOWER"}
    {"name":"CASEFOLD","rust":"wiki_pytext::unicode::CASEFOLD"}
    {"name":"DECIMAL_VALUE","rust":"wiki_pytext::unicode::DECIMAL_VALUE"}
    {"name":"RE_LOWER","rust":"wiki_pytext::unicode::RE_LOWER"}
    {"name":"RE_UPPER","rust":"wiki_pytext::unicode::RE_UPPER"}
    {"name":"RE_CASES","rust":"wiki_pytext::unicode::RE_CASES"}
    {"name":"nfc","rust":"wiki_pytext::unicode::nfc"}
    {"name":"re_search","rust":"wiki_pytext::re::pattern::Pattern::search"}
    {"name":"re_match","rust":"wiki_pytext::re::pattern::Pattern::match_start"}
    {"name":"re_fullmatch","rust":"wiki_pytext::re::pattern::Pattern::fullmatch"}
    {"name":"re_finditer","rust":"wiki_pytext::re::pattern::Pattern::finditer"}
    {"name":"re_findall","rust":"wiki_pytext::re::pattern::Pattern::findall"}
    {"name":"re_split","rust":"wiki_pytext::re::pattern::Pattern::split"}
    {"name":"re_sub","rust":"wiki_pytext::re::pattern::Pattern::sub"}
    {"name":"re_escape","rust":"wiki_pytext::re::pattern::escape"}
    {"name":"regex_verdict","rust":"wiki_pytext::re::pattern::Pattern::new"}
    {"name":"split_lines","rust":"wiki_pytext::text::split_lines"}
    {"name":"str_strip","rust":"wiki_pytext::text::strip"}
    {"name":"str_lstrip","rust":"wiki_pytext::text::lstrip"}
    {"name":"str_rstrip","rust":"wiki_pytext::text::rstrip"}
    {"name":"str_split","rust":"wiki_pytext::text::split"}
    {"name":"str_splitlines","rust":"wiki_pytext::text::splitlines"}
    {"name":"str_expandtabs","rust":"wiki_pytext::text::expandtabs"}
    {"name":"str_lower","rust":"wiki_pytext::text::lower"}
    {"name":"str_casefold","rust":"wiki_pytext::text::casefold"}
    {"name":"str_isalpha","rust":"wiki_pytext::text::isalpha"}
    {"name":"str_isalnum","rust":"wiki_pytext::text::isalnum"}
    {"name":"str_isidentifier","rust":"wiki_pytext::text::isidentifier"}
    {"name":"str_isprintable","rust":"wiki_pytext::text::isprintable"}
    {"name":"textwrap_dedent","rust":"wiki_pytext::text::dedent"}
    {"name":"str_len","rust":"wiki_pytext::text::len"}
    {"name":"str_slice","rust":"wiki_pytext::text::offset"}
    {"name":"py_repr","rust":"wiki_pytext::repr::py_repr"}
    {"name":"read_text","rust":"wiki_pytext::codec::decode_utf8"}
    {"name":"decode_replace","rust":"alloc::string::String::from_utf8_lossy"}
    {"name":"os_strerror","rust":"wiki_pytext::codec::strerror"}
    {"name":"os_error","rust":"wiki_pytext::codec::OSError"}
    {"name":"format_words","rust":"wiki_pytext::float::format_words"}
    {"name":"float_repr","rust":"wiki_pytext::float::py_float_repr"}
    {"name":"float_format_1f","rust":"wiki_pytext::float::format_one_decimal"}
    {"name":"strict_loads","rust":"wiki_pytext::json::strict_loads"}
    {"name":"json_repr","rust":"wiki_pytext::json::Value::py_repr"}
    {"name":"json_dumps","rust":"wiki_pytext::json::write::dumps"}
    {"name":"yaml_events","rust":"wiki_yaml::reader::Reader<'_>"}
    "#);
    Ok(())
}

/// Checks that each request gets the value its function returns, on a line
/// of its own and in the order of the requests: a text for a text, the code
/// points a set holds as ranges, those a mapping holds with what each maps
/// to, and the events of a YAML text up to the tag that is no UTF-8.
#[test]
fn each_request_is_answered_with_what_its_function_returns() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "format_link", "args": {"target": "a/b", "label": "b", "description": ""}}"#,
        r#"{"name": "WHITESPACE", "args": {"first": 0, "last": 160}}"#,
        r#"{"name": "DECIMAL_VALUE", "args": {"first": 55, "last": 1633}}"#,
        r#"{"name": "RE_CASES", "args": {"first": 0, "last": 200}}"#,
        r#"{"name": "LOWER", "args": {"first": 304, "last": 304}}"#,
        r#"{"name": "nfc", "args": {"text": "e\u0301"}}"#,
        r#"{"name": "yaml_events", "args": {"text": "a: !<%C0%80> [b]"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":"[[a/b|b]]: ..."}
    {"returned":[[9,13],[28,32],[133,133],[160,160]]}
    {"returned":[[55,[7]],[56,[8]],[57,[9]],[1632,[0]],[1633,[1]]]}
    {"returned":[[105,[305]],[115,[383]],[181,[956]]]}
    {"returned":[[304,[105,775]]]}
    {"returned":"é"}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[0,0,0],false,null,null],["MappingStartEvent",[0,0,0],[0,0,0],null,null,true,false],["ScalarEvent",[0,0,0],[1,0,1],null,null,[true,false],"","a"],["UnicodeDecodeError",[192,128],0,1]]}
    "#);
    Ok(())
}

/// Checks that the events of a YAML text are each listed as the oracle's
/// loader lists them, with code-point indexes past a byte order mark, and
/// that an error, or a tag or directive prefix that is no UTF-8, ends the
/// list in place of the event the reader does not give.
#[test]
fn yaml_events_are_listed_as_the_oracles_loader_lists_them() -> TestResult {
    let sandbox = Sandbox::new()?;
    let texts = [
        r#"%YAML 1.1\n%TAG !e! tag:e,2000:\n--- !e!x &a\n- *a\n- 'q'\n- \"\\x41\"\n- |\n  l\n- >\n  f\n- {k: [v]}\n...\n"#,
        r#"\ufeff\u00e9: \u0001"#,
        r#"a: [b"#,
        r#"%YAML 1.3\n---\n"#,
        r#"%TAG !e! tag:%C0%80\n--- a\n"#,
        r#"!<%C0%80> [a]"#,
        r#"!<%C0%80> {a: b}"#,
    ];
    let requests: Vec<String> = texts
        .iter()
        .map(|text| format!(r#"{{"name": "yaml_events", "args": {{"text": "{text}"}}}}"#))
        .collect();
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[34,2,3],true,[1,1],[["!e!","tag:e,2000:"]]],["SequenceStartEvent",[35,2,4],[43,3,0],"a","tag:e,2000:x",false,false],["AliasEvent",[45,3,2],[47,3,4],"a"],["ScalarEvent",[50,4,2],[53,4,5],null,null,[false,true],"'","q"],["ScalarEvent",[56,5,2],[62,5,8],null,null,[false,true],"\"","A"],["ScalarEvent",[65,6,2],[71,8,0],null,null,[false,true],"|","l\n"],["ScalarEvent",[73,8,2],[79,10,0],null,null,[false,true],">","f\n"],["MappingStartEvent",[81,10,2],[82,10,3],null,null,true,true],["ScalarEvent",[82,10,3],[83,10,4],null,null,[true,false],"","k"],["SequenceStartEvent",[85,10,6],[86,10,7],null,null,true,true],["ScalarEvent",[86,10,7],[87,10,8],null,null,[true,false],"","v"],["SequenceEndEvent",[87,10,8],[88,10,9]],["MappingEndEvent",[88,10,9],[89,10,10]],["SequenceEndEvent",[90,11,0],[90,11,0]],["DocumentEndEvent",[90,11,0],[93,11,3],true],["StreamEndEvent",[94,12,0],[94,12,0]]]}
    {"returned":[["ReaderError","control characters are not allowed",7,1]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[0,0,0],false,null,null],["MappingStartEvent",[0,0,0],[0,0,0],null,null,true,false],["ScalarEvent",[0,0,0],[1,0,1],null,null,[true,false],"","a"],["SequenceStartEvent",[3,0,3],[4,0,4],null,null,true,true],["ScalarEvent",[4,0,4],[5,0,5],null,null,[true,false],"","b"],["ParserError","did not find expected ',' or ']'",[5,1,0],"while parsing a flow sequence",[3,0,3]]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["ParserError","found incompatible YAML document",[0,0,0],null,null]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["UnicodeDecodeError",[116,97,103,58,192,128],4,5]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[0,0,0],false,null,null],["UnicodeDecodeError",[192,128],0,1]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[0,0,0],false,null,null],["UnicodeDecodeError",[192,128],0,1]]}
    "#);
    Ok(())
}

/// Checks the answers of the pattern functions, in the forms the spec
/// states: a match as the spans of its groups in code points with its named
/// groups, Python's lists, a tuple for each match of a pattern with two
/// groups, Python's error where Python raises, and a refusal of a construct
/// outside the supported set.
#[test]
fn a_pattern_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "re_search", "args": {"pattern": "(?P<w>\\w+)(x)?", "flags": "", "text": "é n²"}}"#,
        r#"{"name": "re_match", "args": {"pattern": "b", "flags": "i", "text": "Ba"}}"#,
        r#"{"name": "re_fullmatch", "args": {"pattern": "a|ab", "flags": "", "text": "ab"}}"#,
        r#"{"name": "re_finditer", "args": {"pattern": "\\b", "flags": "", "text": "a b"}}"#,
        r#"{"name": "re_findall", "args": {"pattern": "(a)(b)?", "flags": "", "text": "aab"}}"#,
        r#"{"name": "re_split", "args": {"pattern": "(-)|x", "flags": "", "text": "a-bxc"}}"#,
        r#"{"name": "re_sub", "args": {"pattern": "x*", "flags": "", "text": "abxd", "repl": "-"}}"#,
        r#"{"name": "re_sub", "args": {"pattern": "a", "flags": "", "text": "a", "repl": "\\g<nope>"}}"#,
        r#"{"name": "re_findall", "args": {"pattern": "^\\w.", "flags": "msx", "text": "ab\ncd"}}"#,
        r#"{"name": "re_sub", "args": {"pattern": "(", "flags": "", "text": "a", "repl": "-"}}"#,
        r#"{"name": "re_sub", "args": {"pattern": "a", "flags": "", "text": "a", "repl": "\\q"}}"#,
        r#"{"name": "re_escape", "args": {"text": "a.b c"}}"#,
        r#"{"name": "re_search", "args": {"pattern": "a**", "flags": "", "text": "a"}}"#,
        r#"{"name": "re_search", "args": {"pattern": "a*+", "flags": "", "text": "a"}}"#,
        r#"{"name": "re_search", "args": {"pattern": "a", "flags": "u", "text": "a"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[[[0,1],[0,1],null],[["w",[0,1]]]]}
    {"returned":[[[0,1]],[]]}
    {"returned":[[[0,2]],[]]}
    {"returned":[[[[0,0]],[]],[[[1,1]],[]],[[[2,2]],[]],[[[3,3]],[]]]}
    {"returned":[{"items":["a",""],"~":"tuple"},{"items":["a","b"],"~":"tuple"}]}
    {"returned":["a","-","b",null,"c"]}
    {"returned":"-a-b--d-"}
    {"raised":"IndexError","text":"unknown group name 'nope'"}
    {"returned":["ab","cd"]}
    {"raised":"PatternError","text":"missing ), unterminated subpattern at position 0"}
    {"raised":"PatternError","text":"bad escape \\q at position 0"}
    {"returned":"a\\.b\\ c"}
    {"raised":"PatternError","text":"multiple repeat at position 2"}
    {"refused":"unsupported construct: possessive quantifier"}
    {"invalid":"the argument for `flags` is not letters of i, m, s and x"}
    "#);
    Ok(())
}

/// Checks the answers about a pattern a user wrote: the lines its hints
/// print, then whether it finds each text and is the whole of it; the hint
/// lines alone, in their order, where Python does not compile the pattern;
/// a refusal of groups nested deeper than the gateway compiles; and one of
/// a text the backtracking engine runs out of its stack on, where Python
/// answers.
#[test]
fn a_users_pattern_is_answered_with_its_hints_and_verdicts() -> TestResult {
    let sandbox = Sandbox::new()?;
    let deep = format!("{}a{}", "(".repeat(21), ")".repeat(21));
    let long = "a".repeat(1_000_000);
    let requests = [
        r#"{"name": "regex_verdict", "args": {"pattern": "[[a]|b", "flags": "i", "texts": ["A", "xb", "ab"]}}"#,
        r#"{"name": "regex_verdict", "args": {"pattern": "[ --a][[a](", "flags": "", "texts": ["a"]}}"#,
        &format!(
            r#"{{"name": "regex_verdict", "args": {{"pattern": "{deep}", "flags": "", "texts": []}}}}"#
        ),
        r#"{"name": "regex_verdict", "args": {"pattern": "a", "flags": "", "texts": "a"}}"#,
        &format!(
            r#"{{"name": "regex_verdict", "args": {{"pattern": "(?:(?=a)a)*b", "flags": "", "texts": ["{long}"]}}}}"#
        ),
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[["An unescaped '[[' opens a character class; match a wikilink with '\\[\\['."],[[true,true],[true,false],[true,false]]]}
    {"returned":[["An unescaped '[[' opens a character class; match a wikilink with '\\[\\['.","A doubled '--', '&&', '~~' or '||' inside a character class is not a set operation; escape each character to match it as written."],null]}
    {"refused":"unsupported construct: groups nested too deep"}
    {"invalid":"the argument for `texts` is not a list of strings"}
    {"refused":"the backtracking engine ran out of its stack: Error executing regex: Max stack size exceeded for backtracking"}
    "#);
    Ok(())
}

/// Checks the answers of Python's `str`, `repr` and codec in the forms the
/// spec states: a text, a list or a truth value as Python returns it, the
/// slice of a text in code points, the text of a read of bytes given as
/// integers, Python's error where a read raises, and a refusal of each
/// argument of the wrong type.
#[test]
fn a_text_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "split_lines", "args": {"text": "a\r\nb\fc\n"}}"#,
        r#"{"name": "str_strip", "args": {"text": " \u00a0a b\u3000", "chars": null}}"#,
        r#"{"name": "str_strip", "args": {"text": "xyaxy", "chars": "yx"}}"#,
        r#"{"name": "str_lstrip", "args": {"text": "\u001fa ", "chars": null}}"#,
        r#"{"name": "str_rstrip", "args": {"text": "/a//", "chars": "/"}}"#,
        r#"{"name": "str_split", "args": {"text": " a\u001cb\u0085 c "}}"#,
        r#"{"name": "str_splitlines", "args": {"text": "a\u000bb\r\n\u001dc"}}"#,
        r#"{"name": "str_expandtabs", "args": {"text": "a\tb\n\tc", "tabsize": 4}}"#,
        r#"{"name": "str_lower", "args": {"text": "ΑΣ ΣΑ Σ"}}"#,
        r#"{"name": "str_casefold", "args": {"text": "Straße"}}"#,
        r#"{"name": "str_isalpha", "args": {"text": "é²"}}"#,
        r#"{"name": "str_isalnum", "args": {"text": "é²"}}"#,
        r#"{"name": "str_isidentifier", "args": {"text": "_é1"}}"#,
        r#"{"name": "str_isprintable", "args": {"text": "a\u00a0"}}"#,
        r#"{"name": "textwrap_dedent", "args": {"text": "  a\n \u000b\n  b\n"}}"#,
        r#"{"name": "str_len", "args": {"text": "héllo"}}"#,
        r#"{"name": "str_slice", "args": {"text": "héllo", "start": 1, "stop": 3}}"#,
        r#"{"name": "str_slice", "args": {"text": "héllo", "start": 3, "stop": 1}}"#,
        r#"{"name": "py_repr", "args": {"text": "it's \"q\" \\ \u0007 \u00ad \udbc0\udc00"}}"#,
        r#"{"name": "read_text", "args": {"data": [97, 13, 10, 195, 169, 13]}}"#,
        r#"{"name": "read_text", "args": {"data": [97, 255]}}"#,
        r#"{"name": "read_text", "args": {"data": [97, 240, 159, 65]}}"#,
        r#"{"name": "read_text", "args": {"data": [97, 240, 159, 152]}}"#,
        r#"{"name": "decode_replace", "args": {"data": [97, 240, 159, 65, 255]}}"#,
        r#"{"name": "os_strerror", "args": {"errno": 2}}"#,
        r#"{"name": "os_error", "args": {"errno": 2, "filename": "a b"}}"#,
        r#"{"name": "str_strip", "args": {"text": "a", "chars": 1}}"#,
        r#"{"name": "read_text", "args": {"data": [256]}}"#,
        r#"{"name": "read_text", "args": {"data": 1}}"#,
        r#"{"name": "os_strerror", "args": {"errno": 2147483648}}"#,
        r#"{"name": "str_expandtabs", "args": {"text": "a", "tabsize": -1}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":["a\r","b\fc"]}
    {"returned":"a b"}
    {"returned":"a"}
    {"returned":"a "}
    {"returned":"/a"}
    {"returned":["a","b","c"]}
    {"returned":["a","b","","c"]}
    {"returned":"a   b\n    c"}
    {"returned":"ας σα σ"}
    {"returned":"strasse"}
    {"returned":false}
    {"returned":true}
    {"returned":true}
    {"returned":false}
    {"returned":"a\n\nb\n"}
    {"returned":5}
    {"returned":"él"}
    {"returned":""}
    {"returned":"'it\\'s \"q\" \\\\ \\x07 \\xad \\U00100000'"}
    {"returned":"a\né\n"}
    {"raised":"UnicodeDecodeError","text":"'utf-8' codec can't decode byte 0xff in position 1: invalid start byte"}
    {"raised":"UnicodeDecodeError","text":"'utf-8' codec can't decode bytes in position 1-2: invalid continuation byte"}
    {"raised":"UnicodeDecodeError","text":"'utf-8' codec can't decode bytes in position 1-3: unexpected end of data"}
    {"returned":"a�A�"}
    {"returned":"No such file or directory"}
    {"returned":"[Errno 2] No such file or directory: 'a b'"}
    {"invalid":"the argument for `chars` is not a string or null"}
    {"invalid":"the argument for `data` is not a list of bytes"}
    {"invalid":"the argument for `data` is not a list of bytes"}
    {"invalid":"the argument for `errno` is not an integer of 32 bits"}
    {"invalid":"the argument for `tabsize` is not a count"}
    "#);
    Ok(())
}

/// Checks the answers of Python's `json` and float text in the forms the
/// spec states: a value v1's strict reader reads, with an integer past 64
/// bits, as JSON text; each refusal in v1's order and words and a syntax
/// error in the scanner's; the `repr` of what `json.loads` reads; the text
/// `json.dumps` writes under two sets of options; a float given as
/// `float.hex` writes it; and a refusal of each argument of the wrong type.
#[test]
fn a_json_or_float_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "strict_loads", "args": {"text": "{\"a\": [1, 2.5, -0, -0.0, 1e16, 123456789012345678901234567890]}"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "[NaN]"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "{\"a\": 1, \"a\": 2}"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "[\"\\ud800\", 1e400]"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "[\"\\ud800\"]"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "[1,]"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "\"é\\x\""}}"#,
        r#"{"name": "json_repr", "args": {"text": "[NaN, -Infinity, 1e400, -0.0, {\"a\": 1, \"a\": true}, null]"}}"#,
        r#"{"name": "json_dumps", "args": {"text": "{\"b\": [1.5, \"é😀\\u007f\"], \"a\": {}}", "indent": 2, "sort_keys": true, "ensure_ascii": true}}"#,
        r#"{"name": "json_dumps", "args": {"text": "{\"b\": [1.5, \"é😀\"], \"a\": {}}", "indent": null, "sort_keys": false, "ensure_ascii": false}}"#,
        r#"{"name": "float_repr", "args": {"value": "0x1.0000000000000p-17"}}"#,
        r#"{"name": "float_repr", "args": {"value": "-0x0.0p+0"}}"#,
        r#"{"name": "float_repr", "args": {"value": "0x0.0000000000001p-1022"}}"#,
        r#"{"name": "float_repr", "args": {"value": "-inf"}}"#,
        r#"{"name": "float_format_1f", "args": {"value": "0x1.4000000000000p+0"}}"#,
        r#"{"name": "float_format_1f", "args": {"value": "nan"}}"#,
        r#"{"name": "format_words", "args": {"count": 1050}}"#,
        r#"{"name": "format_words", "args": {"count": 999950}}"#,
        r#"{"name": "format_words", "args": {"count": 18446744073709551615}}"#,
        r#"{"name": "float_repr", "args": {"value": 1.5}}"#,
        r#"{"name": "float_repr", "args": {"value": "0x1.8p+1"}}"#,
        r#"{"name": "float_repr", "args": {"value": "0x0.0000000000001p+0"}}"#,
        r#"{"name": "json_dumps", "args": {"text": "1", "indent": -1, "sort_keys": true, "ensure_ascii": true}}"#,
        r#"{"name": "json_dumps", "args": {"text": "1", "indent": null, "sort_keys": "yes", "ensure_ascii": true}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":{"~": "map", "items": [["a", [1, 2.5, 0, -0.0, 1e+16, 123456789012345678901234567890]]]}}
    {"raised":"ValueError","text":"NaN is not a JSON number"}
    {"raised":"ValueError","text":"duplicate key 'a'"}
    {"raised":"ValueError","text":"number too large to represent"}
    {"raised":"ValueError","text":"lone surrogate '\\ud800' in a string"}
    {"raised":"JSONDecodeError","text":"Illegal trailing comma before end of array: line 1 column 3 (char 2)"}
    {"raised":"JSONDecodeError","text":"Invalid \\escape: line 1 column 3 (char 2)"}
    {"returned":"[nan, -inf, inf, -0.0, {'a': True}, None]"}
    {"returned":"{\n  \"a\": {},\n  \"b\": [\n    1.5,\n    \"\\u00e9\\ud83d\\ude00\\u007f\"\n  ]\n}"}
    {"returned":"{\"b\": [1.5, \"é😀\"], \"a\": {}}"}
    {"returned":"7.62939453125e-06"}
    {"returned":"-0.0"}
    {"returned":"5e-324"}
    {"returned":"-inf"}
    {"returned":"1.2"}
    {"returned":"nan"}
    {"returned":"1.1k"}
    {"returned":"1.0m"}
    {"returned":"18446744.0t"}
    {"invalid":"the argument for `value` is not a double as float.hex writes it"}
    {"invalid":"the argument for `value` is not a double as float.hex writes it"}
    {"invalid":"the argument for `value` is not a double as float.hex writes it"}
    {"invalid":"the argument for `indent` is not a count or null"}
    {"invalid":"the argument for `sort_keys` is not a boolean"}
    "#);
    Ok(())
}

/// Checks that a surrogate, which no character has, is in no table: a span
/// from the last character before the surrogates through the first one after
/// them answers for no code point between the two.
#[test]
fn a_span_across_the_surrogates_holds_none_of_them() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [r#"{"name": "PRINTABLE", "args": {"first": 55291, "last": 57344}}"#];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[[55291,55291]]}
    "#);
    Ok(())
}

/// Checks that a request the probe does not take is answered with the
/// reason, on its own line, and that the probe reads on: a harness pairs
/// each answer with its request by the line.
#[test]
fn a_request_the_probe_does_not_take_is_answered_and_the_next_one_read() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        "no json",
        "",
        r#"["nfc", "a"]"#,
        r#"{"name": "nfc", "args": {"text": "a"}, "more": 1}"#,
        r#"{"name": "no_such_function", "args": {}}"#,
        r#"{"name": "nfc", "args": {}}"#,
        r#"{"name": "nfc", "args": {"text": 1}}"#,
        r#"{"name": "nfc", "args": {"text": "a", "form": "NFD"}}"#,
        r#"{"name": "nfc", "args": {"text": "\ud800"}}"#,
        r#"{"name": "ALPHA", "args": {"first": 0, "last": 1114112}}"#,
        r#"{"name": "nfc", "args": {"text": "a"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"invalid":"the line is no JSON text: expected ident at line 1 column 2"}
    {"invalid":"the line is no JSON text: EOF while parsing a value at line 1 column 0"}
    {"invalid":"the line is no object of a `name` and its `args`"}
    {"invalid":"the line is no object of a `name` and its `args`"}
    {"invalid":"the probe answers for no function named \"no_such_function\""}
    {"invalid":"the request gives no argument for `text`"}
    {"invalid":"the argument for `text` is not a string"}
    {"invalid":"the request gives 2 arguments, and the function takes 1"}
    {"invalid":"the line is no JSON text: unexpected end of hex escape at line 1 column 41"}
    {"invalid":"the argument for `last` is not a code point"}
    {"returned":"a"}
    "#);
    Ok(())
}

/// Runs the probe on `requests`, one line each.
fn probe(sandbox: &Sandbox, requests: &[&str]) -> TestResult<RunOutput> {
    let path = sandbox.work().join("requests");
    fs::write(&path, requests.join("\n") + "\n")?;
    let mut command = sandbox.command(&["_probe"]);
    command.stdin(File::open(path)?);
    sandbox.observe(command)
}
