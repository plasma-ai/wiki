//! Patterns for index rows, Markdown and YAML frontmatter.
//!
//! Fixed patterns compile on first use. Patterns built from keys use
//! bounded, shared caches. [`FENCE_OPEN`], [`CODE_SPAN`] and
//! [`ESCAPED_WIKILINK`] use byte scanners to avoid backtracking.
//!
//! Line patterns operate on a single line. Patterns for entire frontmatter
//! blocks use multiline anchors and avoid lookarounds. A bare `$` outside
//! multiline mode can require backtracking on input with embedded newlines.
//!
//! [`IMPLICIT_BOOL`] through [`IMPLICIT_YAML`] follow PyYAML's resolver order.
//! They allow a single trailing LF but no internal line breaks.
//! [`TIMESTAMP_REGEXP`] captures the parts of a timestamp, and
//! [`NON_PRINTABLE`] checks the stream.

use std::sync::Arc;
use std::sync::LazyLock;

use wiki_pytext::re;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

use crate::patterns::store::Store;

mod scanner;
mod store;

pub use crate::patterns::scanner::CODE_SPAN;
pub use crate::patterns::scanner::CodeSpan;
pub use crate::patterns::scanner::CodeSpans;
pub use crate::patterns::scanner::ESCAPED_WIKILINK;
pub use crate::patterns::scanner::EscapedWikilink;
pub use crate::patterns::scanner::FENCE_OPEN;
pub use crate::patterns::scanner::FenceOpen;

/// Line anchors within a whole frontmatter block.
const MULTILINE: Flags = Flags {
    ignore_case: false,
    multiline: true,
    dot_all: false,
    verbose: false,
};

/// PyYAML's multiline pattern definitions ignore formatting whitespace.
const VERBOSE: Flags = Flags {
    ignore_case: false,
    multiline: false,
    dot_all: false,
    verbose: true,
};

/// One index row, capturing its target, label and optional description.
pub static LINK_ROW: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^\[\[(.+?)\|(.+?)\]\](?::\s*(.*))?$", Flags::default()));

/// A Git conflict opener or closer with at least seven marks, followed
/// by a space or the end of the line. Shorter markers need a complete
/// group, as checked by [`crate::conflict_marker_lines`].
pub static CONFLICT_MARKER: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(<{7,}|>{7,})( |$)", Flags::default()));

/// A region comment, capturing the action, directive name and extra words.
pub static REGION_DIRECTIVE: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"<!--\s+(start|end):\s+([a-z0-9]+(?:-[a-z0-9]+)*)((?:\s+[a-z0-9]+(?:-[a-z0-9]+)*)*)\s+-->",
        Flags::default(),
    )
});

/// A word character followed by a hyphen at the end of a line.
pub static HYPHEN_DANGLE: LazyLock<Pattern> = LazyLock::new(|| compiled(r"\w-$", Flags::default()));

/// A word character.
pub static WORD_START: LazyLock<Pattern> = LazyLock::new(|| compiled(r"\w", Flags::default()));

/// A conjunction after a suspended hyphen, as in `twenty- or thirty-fold`.
pub static SUSPENDED_HYPHEN: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"(?:and|n?or) ", Flags::default()));

/// The marker of a list item, a bullet or a number, and the space after it.
pub static LIST_MARKER: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"(?:[-+*]|\d+[.)]) ", Flags::default()));

/// The bullet of a list item and the space after it.
pub static BULLET: LazyLock<Pattern> = LazyLock::new(|| compiled(r"[-+*] ", Flags::default()));

/// A thematic break repeats `*`, `-` or `_` at least three times, with
/// optional spaces or tabs between marks.
pub static THEMATIC_BREAK: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"\*(?:[ \t]*\*){2,}|-(?:[ \t]*-){2,}|_(?:[ \t]*_){2,}",
        Flags::default(),
    )
});

/// A key and block scalar header on one line.
pub static SCALAR_HEADER: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\w+:\s*[|>][-+0-9]*", Flags::default()));

/// Characters requiring a double-quoted value with escapes.
///
/// Includes controls except tab, line separators, U+FFFE and U+FFFF.
/// The surrogate range cannot match a Rust string.
pub static ESCAPED_CHARS: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"[\x00-\x08\x0a-\x1f\x7f-\x9f\u2028\u2029\ud800-\udfff\ufffe\uffff]",
        Flags::default(),
    )
});

/// C0 controls, DEL, NEL, LS and PS in a double-quoted field.
pub static FIELD_CONTROLS: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[\x00-\x1f\x7f\x85\u2028\u2029]", Flags::default()));

/// C0 controls other than tab and LF, plus DEL, in authored content.
pub static CONTENT_CONTROLS: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[\x00-\x08\x0b-\x1f\x7f]", Flags::default()));

/// A column-zero key, quoted or bare, with optional properties and a colon.
pub static KEY_LINE: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r#"^(?:[&!]\S*[ \t]+)*(?:"([\w.-]+)"|\'([\w.-]+)\'|([\w.-]+))[ \t]*:(?:[ \t]|$)"#,
        Flags::default(),
    )
});

/// Continuations under a key, including indented lines, blank lines,
/// sequence items at column zero and comments.
pub const FIELD_EXTENT: &str = r"(?:[ \t]+.*\n|[ \t]*\n|-(?:[ \t].*)?\n|#.*\n)*";

/// The subset of [`FIELD_EXTENT`] for keys with an inline value.
///
/// Sequence items at column zero cannot continue such a value.
pub const VALUED_EXTENT: &str = r"(?:[ \t]+.*\n|[ \t]*\n|#.*\n)*";

/// A bracket or an underscore that a formatter escaped with a backslash.
pub static FORMATTER_ESCAPE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\\([\[\]_])", Flags::default()));

/// A top-level heading at column zero in an index.
pub static H1_LINE: LazyLock<Pattern> = LazyLock::new(|| compiled(r"^#\s", Flags::default()));

/// Leading node properties, each followed by whitespace.
pub static PROPERTIES_THEN_SPACE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:[&!]\S*\s+)+", Flags::default()));

/// A block scalar header with optional comment, capturing the indicators
/// and the indentation digit.
pub static BLOCK_HEADER: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"([|>][-+]?([0-9])?[-+]?)(?:[ \t]+#.*)?", Flags::default()));

/// The run of byte order marks at the start of a line.
pub static LINE_BOM: LazyLock<Pattern> = LazyLock::new(|| compiled(r"^\ufeff+", MULTILINE));

/// A bare key in the line grammar.
pub static GRAMMAR_KEY: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[\w.-]+", Flags::default()));

/// One anchored match consumes every leading tag and anchor with its trailing whitespace.
pub static PROPERTIES_THEN_SPACE_OR_END: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:[&!]\S*(?:\s+|$))+", Flags::default()));

/// A key and colon followed by a blank or the end of the line.
pub static KEYED_LINE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:\S.*?)?:(?:[ \t]|$)", Flags::default()));

/// A sequence item marker followed by a blank or the end of the line.
pub static ITEM_LINE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"-(?:[ \t]|$)", Flags::default()));

/// A comment after text.
pub static COMMENT_AFTER_TEXT: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\S[ \t]+#", Flags::default()));

/// A double-quoted, single-quoted or bare key at the start of a line.
pub const KEY_OPENER: &str = r#"(?:"[^"]*"|\'[^\']*\'|[\w.-]+)"#;

/// Returns the key pattern for a line known to contain `key`.
///
/// The pattern accepts literal spellings of `key` and any quoted text,
/// since decoding an escape can produce the same key.
pub fn key_opener(key: &str) -> String {
    let spelled = re::escape(key);
    format!(r#"(?:"{spelled}"|\'{spelled}\'|{spelled}|"(?:[^"\\]|\\.)*"|\'(?:[^\']|\'\')*\')"#)
}

/// Returns a pattern for a single line through the blanks after the key's colon.
///
/// Uses [`key_opener`] for a known key and [`KEY_OPENER`] otherwise.
///
/// # Panics
///
/// Panics if the pattern for `key` exceeds the regex engine's size limit.
pub fn keyed_value(key: Option<&str>) -> Arc<Pattern> {
    static ANY: LazyLock<Arc<Pattern>> = LazyLock::new(|| Arc::new(keyed(KEY_OPENER)));
    static KEYS: Store = Store::new();
    match key {
        None => Arc::clone(&ANY),
        Some(key) => KEYS.get(key, || keyed(&key_opener(key))),
    }
}

/// Compiles the pattern [`keyed_value`] builds around a key's `opener`.
fn keyed(opener: &str) -> Pattern {
    compiled(
        &format!(r"^(?:[&!]\S*[ \t]+)*{opener}[ \t]*:(?:[^\S\n]+|$)"),
        Flags::default(),
    )
}

/// Leading node properties, each followed by spaces or tabs.
pub static PROPERTIES_THEN_BLANK: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:[&!]\S*[ \t]+)+", Flags::default()));

/// A double-quoted scalar escape with eight, four or two hex digits,
/// or a single escaped character.
pub static DOUBLE_QUOTED_ESCAPE: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"\\(?:U([0-9a-fA-F]{8})|u([0-9a-fA-F]{4})|x([0-9a-fA-F]{2})|(.))",
        Flags::default(),
    )
});

/// Node properties after a key's colon, including surrounding whitespace.
pub static PROPERTIES_RUN: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\s*((?:[&!]\S*\s*)+)", Flags::default()));

/// The markers of the sequence items that open a line.
pub static ITEM_MARKERS: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:-[ \t]+)+", Flags::default()));

/// A key and the blanks after its colon on a single line.
pub static KEY_PREFIX: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r#"^(?:"[^"]*"|\'[^\']*\'|[^\s#"\'][^:]*)[ \t]*:(?:[ \t]+|$)"#,
        Flags::default(),
    )
});

/// The header of a block scalar alone.
pub static BARE_BLOCK_HEADER: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[|>][-+0-9]*", Flags::default()));

/// A trailing comment starting at the beginning of a value or after whitespace.
pub static COMMENT_TAIL: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"(?:^|\s)(#.*)$", Flags::default()));

/// A comment after blanks.
pub static COMMENT_LINE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[ \t]*#", Flags::default()));

/// The marker that ends a document, with a comment or blanks after it.
pub static DOCUMENT_END: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\.\.\.(?:[ \t]+#.*)?[ \t]*", Flags::default()));

/// Returns a pattern for a key line and its [`FIELD_EXTENT`] within a block.
///
/// Group 1 captures the text after the colon. The expression `([ \t].*|)\n`
/// preserves the capture of `(?=[ \t]|$)(.*)\n` without a lookahead. This
/// keeps the search on the automaton. Backtracking can exhaust its stack
/// on a million-character line starting with `&` or `!`.
///
/// # Panics
///
/// Panics if the compiled pattern exceeds the regex engine's size limit
/// (roughly 514,000 bytes of key text).
pub fn field_extent(key: &str) -> Arc<Pattern> {
    static KEYS: Store = Store::new();
    KEYS.get(key, || {
        compiled(
            &format!(r"{}([ \t].*|)\n{FIELD_EXTENT}", key_colon(key)),
            MULTILINE,
        )
    })
}

/// Returns a pattern for a key with an inline value and its [`VALUED_EXTENT`].
///
/// Uses the same lookahead-free test as [`field_extent`] without capturing
/// the text after the colon.
///
/// # Panics
///
/// Panics if `key` makes the pattern exceed the size limit in [`field_extent`].
pub fn valued_extent(key: &str) -> Arc<Pattern> {
    static KEYS: Store = Store::new();
    KEYS.get(key, || {
        compiled(
            &format!(r"{}(?:[ \t].*|)\n{VALUED_EXTENT}", key_colon(key)),
            MULTILINE,
        )
    })
}

/// Returns the pattern for a quoted or bare key after optional node properties.
///
/// The match ends at the colon and requires a blank or end of line after
/// it. Patterns for whole blocks avoid this lookahead as in [`field_extent`].
pub fn key_pattern(key: &str) -> String {
    format!(r"{}(?=[ \t]|$)", key_colon(key))
}

/// The shared prefix of [`key_pattern`] and the whole-block patterns.
fn key_colon(key: &str) -> String {
    let spelled = re::escape(key);
    format!(r#"^\ufeff*(?:[&!]\S*[ \t]+)*(?:"{spelled}"|\'{spelled}\'|{spelled})[ \t]*:"#)
}

/// Returns a pattern for a key line, capturing its value as group 1.
///
/// The value starts after any whitespace following the colon.
///
/// # Panics
///
/// Panics if `key` makes the pattern exceed the size limit in [`field_extent`].
pub fn key_value(key: &str) -> Arc<Pattern> {
    static KEYS: Store = Store::new();
    KEYS.get(key, || {
        compiled(&format!(r"{}{TO_VALUE}(.*)$", key_colon(key)), MULTILINE)
    })
}

/// Matches `(?=[ \t]|$)[^\S\n]*` after the colon without a lookahead.
/// Whole-block patterns need the automaton as explained in [`field_extent`].
const TO_VALUE: &str = r"(?:[ \t][^\S\n]*|$)";

/// Leading node properties followed by spaces, tabs or the end of the line.
pub static PROPERTIES_THEN_BLANK_OR_END: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:[&!]\S*(?:[ \t]+|$))+", Flags::default()));

/// The arm of [`plain_body`] that takes a sequence item at column 0.
pub const ITEM_ARM: &str = r"|-(?:[ \t].*)?\n";

/// Returns a pattern for a plain field in a frontmatter block.
///
/// Group 1 holds the value on the key line. Group 2 holds continuation
/// lines, including sequence items at column zero when `items` is true.
///
/// # Panics
///
/// Panics if `key` makes the pattern exceed the size limit in [`field_extent`].
pub fn plain_body(key: &str, items: bool) -> Arc<Pattern> {
    static KEYS: Store = Store::new();
    static ITEMS: Store = Store::new();
    let (store, arm) = if items {
        (&ITEMS, ITEM_ARM)
    } else {
        (&KEYS, "")
    };
    store.get(key, || {
        compiled(
            &format!(
                r"{}{TO_VALUE}(.*)\n((?:[ \t]+.*\n|[ \t]*\n|#.*\n{arm})*)",
                key_colon(key)
            ),
            MULTILINE,
        )
    })
}

/// Returns a pattern for a block scalar field in a frontmatter block.
///
/// Groups 1 to 3 hold the style indicator, any other indicators and the
/// rest of the header line. Group 4 holds the body.
///
/// # Panics
///
/// Panics if `key` makes the pattern exceed the size limit in [`field_extent`].
pub fn block_body(key: &str) -> Arc<Pattern> {
    static KEYS: Store = Store::new();
    KEYS.get(key, || {
        compiled(
            &format!(
                r"{}{TO_VALUE}(?:[&!]\S*[ \t]+)*([|>])([-+0-9]*)[^\S\n]*(.*)\n((?:[ \t]+.*\n|[ \t]*\n)*)",
                key_colon(key)
            ),
            MULTILINE,
        )
    })
}

/// A block scalar's indentation digit.
pub static INDENT_DIGIT: LazyLock<Pattern> = LazyLock::new(|| compiled(r"[0-9]", Flags::default()));

/// What may follow a closing quote on its line: blanks, and a comment.
pub static QUOTE_TAIL: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[ \t]*(?:#.*)?", Flags::default()));

/// A possible closing fence with at most three leading spaces.
///
/// The opener determines the required character and minimum length.
pub static FENCE_CLOSE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^ {0,3}(`+|~+)[ \t]*$", Flags::default()));

/// A list marker after at most three spaces, followed by whitespace or
/// the end of the line.
pub static LIST_MARKER_LINE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r" {0,3}(?:[-*+]|\d{1,9}[.)])(?:\s|$)", Flags::default()));

/// A top-level heading after at most three spaces, with its title in group 1.
pub static HEADING: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^ {0,3}# (.+)$", Flags::default()));

/// An HTML comment, across lines.
pub static HTML_COMMENT: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"<!--(?:-?>|.*?-->)",
        Flags {
            dot_all: true,
            ..Flags::default()
        },
    )
});

/// A YAML boolean (`yes`, `no`, `true`, `false`, `on` or `off`) in lowercase,
/// uppercase or with an initial capital.
pub static IMPLICIT_BOOL: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"^(?:yes|Yes|YES|no|No|NO
                    |true|True|TRUE|false|False|FALSE
                    |on|On|ON|off|Off|OFF)$",
        VERBOSE,
    )
});

/// A YAML float, including sexagesimal fractions, infinities and NaN.
pub static IMPLICIT_FLOAT: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"^(?:[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?
                    |\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?
                    |[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*
                    |[-+]?\.(?:inf|Inf|INF)
                    |\.(?:nan|NaN|NAN))$",
        VERBOSE,
    )
});

/// A binary, octal, decimal, hexadecimal or sexagesimal YAML integer.
pub static IMPLICIT_INT: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"^(?:[-+]?0b[0-1_]+
                    |[-+]?0[0-7_]+
                    |[-+]?(?:0|[1-9][0-9_]*)
                    |[-+]?0x[0-9a-fA-F_]+
                    |[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)$",
        VERBOSE,
    )
});

/// The YAML merge key `<<`.
pub static IMPLICIT_MERGE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:<<)$", Flags::default()));

/// A YAML null, spelled `~`, `null`, `Null`, `NULL` or the empty string.
pub static IMPLICIT_NULL: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"^(?: ~
                    |null|Null|NULL
                    | )$",
        VERBOSE,
    )
});

/// A YAML date or date and time with optional fractional seconds and offset.
pub static IMPLICIT_TIMESTAMP: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"^(?:[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]
                    |[0-9][0-9][0-9][0-9] -[0-9][0-9]? -[0-9][0-9]?
                     (?:[Tt]|[ \t]+)[0-9][0-9]?
                     :[0-9][0-9] :[0-9][0-9] (?:\.[0-9]*)?
                     (?:[ \t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?)$",
        VERBOSE,
    )
});

/// The YAML value key `=`.
pub static IMPLICIT_VALUE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:=)$", Flags::default()));

/// A YAML key `!`, `&` or `*`, possible only in a quoted scalar under
/// the non-specific tag `!`.
pub static IMPLICIT_YAML: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:!|&|\*)$", Flags::default()));

/// Named captures for dates and times accepted by [`IMPLICIT_TIMESTAMP`].
///
/// The date has year, month and day. A time adds hour, minute, second,
/// optional fractional digits and an optional UTC offset (`Z` or signed
/// hours with optional minutes).
pub static TIMESTAMP_REGEXP: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"^(?P<year>[0-9][0-9][0-9][0-9])
                -(?P<month>[0-9][0-9]?)
                -(?P<day>[0-9][0-9]?)
                (?:(?:[Tt]|[ \t]+)
                (?P<hour>[0-9][0-9]?)
                :(?P<minute>[0-9][0-9])
                :(?P<second>[0-9][0-9])
                (?:\.(?P<fraction>[0-9]*))?
                (?:[ \t]*(?P<tz>Z|(?P<tz_sign>[-+])(?P<tz_hour>[0-9][0-9]?)
                (?::(?P<tz_minute>[0-9][0-9]))?))?)?$",
        VERBOSE,
    )
});

/// Characters rejected by PyYAML's stream reader.
///
/// Controls other than tab, LF, CR and NEL are forbidden, as are lone
/// surrogates, U+FFFE and U+FFFF.
pub static NON_PRINTABLE: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        "[^\t\n\r -~\u{85}\u{a0}-\u{d7ff}\u{e000}-\u{fffd}\u{10000}-\u{10ffff}]",
        Flags::default(),
    )
});

/// Compiles a fixed pattern or one containing a key escaped by [`re::escape`].
///
/// # Panics
///
/// Panics if the pattern is invalid or exceeds the regex engine's size limit.
fn compiled(text: &str, flags: Flags) -> Pattern {
    Pattern::new(text, flags).expect("the gateway should compile a pattern of the page format")
}
