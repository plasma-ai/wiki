//! The patterns of the page format.
//!
//! Each item stands for one pattern text v1 hands to `re`, under the name
//! the format map of the v1 comparison gives the text, and finds what `re`
//! finds with it.
//! A pattern v1 holds whole is a static, compiled through the regex gateway
//! from v1's text when it is first used; three that look around the text they
//! match are hand scanners. A pattern v1 builds for a key is built by a
//! function, which keeps what it builds. A piece, a text v1 runs only inside
//! other patterns, is a `const` text or a function that builds one for a key.
//!
//! The last statics are a strict YAML reader's own. v1 reads a block through
//! PyYAML, and these hold that loader's texts: the patterns that resolve a
//! scalar with no tag to one, [`IMPLICIT_BOOL`] to [`IMPLICIT_YAML`] in the
//! loader's order, [`TIMESTAMP_REGEXP`], by which it builds a timestamp, and
//! [`NON_PRINTABLE`], the characters its reader refuses.
//!
//! A pattern that holds a lookaround or a `$` outside the multiline flag
//! states which text v1 runs it on: the gateway runs it on the backtracking
//! engine where the text has more than one line.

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

/// The flags of the patterns that v1 runs over a whole block, line by line.
const MULTILINE: Flags = Flags {
    ignore_case: false,
    multiline: true,
    dot_all: false,
    verbose: false,
};

/// The flags of the patterns the strict reader's loader writes across lines,
/// with white space that stands for nothing.
const VERBOSE: Flags = Flags {
    ignore_case: false,
    multiline: false,
    dot_all: false,
    verbose: true,
};

/// A link row of an index: its target, its label and its description. v1
/// runs it on one line.
pub static LINK_ROW: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^\[\[(.+?)\|(.+?)\]\](?::\s*(.*))?$", Flags::default()));

/// A line git's merge opens or closes a conflict with: seven `<` or `>` or
/// more, which git's `conflict-marker-size` lengthens, then a space or the
/// end of the line. v1 runs it on one line.
pub static CONFLICT_MARKER: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(<{7,}|>{7,})( |$)", Flags::default()));

/// The comment that opens or closes a region of an index: the word, the
/// region's name, and the names after it.
pub static REGION_DIRECTIVE: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"<!--\s+(start|end):\s+([a-z0-9]+(?:-[a-z0-9]+)*)((?:\s+[a-z0-9]+(?:-[a-z0-9]+)*)*)\s+-->",
        Flags::default(),
    )
});

/// A word character and the hyphen that ends a line after it. v1 runs it on
/// one line.
pub static HYPHEN_DANGLE: LazyLock<Pattern> = LazyLock::new(|| compiled(r"\w-$", Flags::default()));

/// A word character.
pub static WORD_START: LazyLock<Pattern> = LazyLock::new(|| compiled(r"\w", Flags::default()));

/// `and`, `or` or `nor` and a space: the words after a hyphen that leaves
/// its word to a later one.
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

/// A key whose value is a block scalar: the key, its colon and the header.
pub static SCALAR_HEADER: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\w+:\s*[|>][-+0-9]*", Flags::default()));

/// A character a value is written double-quoted for, with an escape: the
/// controls but the tab, the line separators and the noncharacters U+FFFE
/// and U+FFFF. Its range of surrogates matches nothing in a Rust string.
pub static ESCAPED_CHARS: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"[\x00-\x08\x0a-\x1f\x7f-\x9f\u2028\u2029\ud800-\udfff\ufffe\uffff]",
        Flags::default(),
    )
});

/// A character a double-quoted field holds only as damage: the C0 controls,
/// the DEL, and the line breaks NEL, LS and PS.
pub static FIELD_CONTROLS: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[\x00-\x1f\x7f\x85\u2028\u2029]", Flags::default()));

/// A character authored content holds only as damage: the C0 controls but
/// the tab and the line break, and the DEL.
pub static CONTENT_CONTROLS: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[\x00-\x08\x0b-\x1f\x7f]", Flags::default()));

/// The key line of a field under the line grammar: a key at column 0, quoted
/// or bare, after node properties, and its colon. v1 runs it on one line.
pub static KEY_LINE: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r#"^(?:[&!]\S*[ \t]+)*(?:"([\w.-]+)"|\'([\w.-]+)\'|([\w.-]+))[ \t]*:(?:[ \t]|$)"#,
        Flags::default(),
    )
});

/// The lines a field runs on below its key line under the line grammar:
/// indented lines, blank lines, sequence items at column 0 and comments.
pub const FIELD_EXTENT: &str = r"(?:[ \t]+.*\n|[ \t]*\n|-(?:[ \t].*)?\n|#.*\n)*";

/// The lines a field with a value on its key line runs on below it: those of
/// [`FIELD_EXTENT`] but the sequence items.
pub const VALUED_EXTENT: &str = r"(?:[ \t]+.*\n|[ \t]*\n|#.*\n)*";

/// A bracket or an underscore that a formatter escaped with a backslash.
pub static FORMATTER_ESCAPE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\\([\[\]_])", Flags::default()));

/// A heading of the first level.
pub static H1_LINE: LazyLock<Pattern> = LazyLock::new(|| compiled(r"^#\s", Flags::default()));

/// The node properties that open a value, each with the white space after
/// it.
pub static PROPERTIES_THEN_SPACE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:[&!]\S*\s+)+", Flags::default()));

/// The header of a block scalar, with a comment after it: its indicators,
/// and the indentation digit among them.
pub static BLOCK_HEADER: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"([|>][-+]?([0-9])?[-+]?)(?:[ \t]+#.*)?", Flags::default()));

/// The run of byte order marks at the start of a line.
pub static LINE_BOM: LazyLock<Pattern> = LazyLock::new(|| compiled(r"^\ufeff+", MULTILINE));

/// A key as the line grammar spells it bare.
pub static GRAMMAR_KEY: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[\w.-]+", Flags::default()));

/// The node properties that open a value, each with the white space or the
/// end after it. v1 runs it on one line, or a part of one.
pub static PROPERTIES_THEN_SPACE_OR_END: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:[&!]\S*(?:\s+|$))+", Flags::default()));

/// A line a key opens: text up to a colon, and a blank or the end after it.
/// v1 runs it on one line.
pub static KEYED_LINE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:\S.*?)?:(?:[ \t]|$)", Flags::default()));

/// A line a sequence item opens. v1 runs it on one line.
pub static ITEM_LINE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"-(?:[ \t]|$)", Flags::default()));

/// A comment after text.
pub static COMMENT_AFTER_TEXT: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\S[ \t]+#", Flags::default()));

/// How any key is spelled where a line opens one: double-quoted,
/// single-quoted or bare.
pub const KEY_OPENER: &str = r#"(?:"[^"]*"|\'[^\']*\'|[\w.-]+)"#;

/// Returns how `key` is spelled where a line is known to open it: as itself,
/// quoted or bare, or as any quoted text, however its quotes decode.
pub fn key_opener(key: &str) -> String {
    let spelled = re::escape(key);
    format!(r#"(?:"{spelled}"|\'{spelled}\'|{spelled}|"(?:[^"\\]|\\.)*"|\'(?:[^\']|\'\')*\')"#)
}

/// Returns the pattern of a line that opens the key `key`, or any key where
/// `key` is `None`, up to the blanks after its colon. v1 runs it on one
/// line.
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

/// The node properties that open a value, each with the blanks after it.
pub static PROPERTIES_THEN_BLANK: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:[&!]\S*[ \t]+)+", Flags::default()));

/// An escape of a double-quoted scalar: of eight hex digits, of four, of
/// two, or of one character.
pub static DOUBLE_QUOTED_ESCAPE: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"\\(?:U([0-9a-fA-F]{8})|u([0-9a-fA-F]{4})|x([0-9a-fA-F]{2})|(.))",
        Flags::default(),
    )
});

/// The node properties after a key's colon, with the white space around
/// them.
pub static PROPERTIES_RUN: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\s*((?:[&!]\S*\s*)+)", Flags::default()));

/// The markers of the sequence items that open a line.
pub static ITEM_MARKERS: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:-[ \t]+)+", Flags::default()));

/// The key that opens a line, up to the blanks after its colon, as a value
/// is read after it. v1 runs it on one line.
pub static KEY_PREFIX: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r#"^(?:"[^"]*"|\'[^\']*\'|[^\s#"\'][^:]*)[ \t]*:(?:[ \t]+|$)"#,
        Flags::default(),
    )
});

/// The header of a block scalar alone.
pub static BARE_BLOCK_HEADER: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[|>][-+0-9]*", Flags::default()));

/// The comment that ends a value, from a `#` at its start or after white
/// space. v1 runs it on a part of one line.
pub static COMMENT_TAIL: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"(?:^|\s)(#.*)$", Flags::default()));

/// A comment after blanks.
pub static COMMENT_LINE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[ \t]*#", Flags::default()));

/// The marker that ends a document, with a comment or blanks after it.
pub static DOCUMENT_END: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"\.\.\.(?:[ \t]+#.*)?[ \t]*", Flags::default()));

/// Returns the pattern of the field of `key` under the line grammar: its key
/// line, with the value on it as group 1, and the lines of [`FIELD_EXTENT`].
/// v1 runs it on a whole block.
///
/// v1's text is `{key_pattern(key)}(.*)\n{FIELD_EXTENT}`. This one writes
/// the lookahead after the colon out, as `([ \t].*|)\n`, which matches what
/// `(?=[ \t]|$)(.*)\n` matches, with the same group 1. With no lookaround
/// a whole block runs on the automaton; the backtracking engine runs out of
/// its stack on a line of about a million characters that opens with `&` or
/// `!`, which v1 reads.
///
/// # Panics
///
/// Panics where `key` is so long, about 514,000 bytes or more, that the
/// pattern built for it is past the gateway's size limit.
pub fn field_extent(key: &str) -> Arc<Pattern> {
    static KEYS: Store = Store::new();
    KEYS.get(key, || {
        compiled(
            &format!(r"{}([ \t].*|)\n{FIELD_EXTENT}", key_colon(key)),
            MULTILINE,
        )
    })
}

/// Returns the pattern of the field of `key` that holds a value on its key
/// line: the key line and the lines of [`VALUED_EXTENT`]. v1 runs it on a
/// whole block.
///
/// v1's text is `{key_pattern(key)}.*\n{VALUED_EXTENT}`. This one writes
/// the lookahead after the colon out, as `(?:[ \t].*|)\n`, for the reason
/// [`field_extent`] gives.
///
/// # Panics
///
/// Panics where `key` is so long, about 514,000 bytes or more, that the
/// pattern built for it is past the gateway's size limit.
pub fn valued_extent(key: &str) -> Arc<Pattern> {
    static KEYS: Store = Store::new();
    KEYS.get(key, || {
        compiled(
            &format!(r"{}(?:[ \t].*|)\n{VALUED_EXTENT}", key_colon(key)),
            MULTILINE,
        )
    })
}

/// Returns the pattern of the line grammar for the key line of `key`, quoted
/// or bare, after node properties, up to its colon, with a blank or the end
/// of the line after it.
///
/// It is the piece of v1's text of each pattern built for a key. Those of
/// this module start with its text up to the colon and spell what follows
/// the colon without the lookahead, each as its doc comment says.
pub fn key_pattern(key: &str) -> String {
    format!(r"{}(?=[ \t]|$)", key_colon(key))
}

/// Returns the key line of `key` up to its colon: the text of
/// [`key_pattern`] without the lookahead after it, which each pattern built
/// for a key starts with.
fn key_colon(key: &str) -> String {
    let spelled = re::escape(key);
    format!(r#"^\ufeff*(?:[&!]\S*[ \t]+)*(?:"{spelled}"|\'{spelled}\'|{spelled})[ \t]*:"#)
}

/// Returns the pattern of the key line of `key`, with the rest of the line
/// after the blanks as group 1. v1 runs it on a whole block.
///
/// v1's text is `{key_pattern(key)}[^\S\n]*(.*)$`. This one writes the
/// lookahead after the colon and the white space after it,
/// `(?=[ \t]|$)[^\S\n]*`, out as `(?:[ \t][^\S\n]*|$)`, which matches what
/// that matches, for the reason [`field_extent`] gives.
///
/// # Panics
///
/// Panics where `key` is so long, about 514,000 bytes or more, that the
/// pattern built for it is past the gateway's size limit.
pub fn key_value(key: &str) -> Arc<Pattern> {
    static KEYS: Store = Store::new();
    KEYS.get(key, || {
        compiled(&format!(r"{}{TO_VALUE}(.*)$", key_colon(key)), MULTILINE)
    })
}

/// What follows the colon of a key line before its value, in a pattern built
/// for a key: a blank and the white space after it, or the end of the line.
const TO_VALUE: &str = r"(?:[ \t][^\S\n]*|$)";

/// The node properties that open a value, each with the blanks or the end
/// after it. v1 runs it on one line.
pub static PROPERTIES_THEN_BLANK_OR_END: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:[&!]\S*(?:[ \t]+|$))+", Flags::default()));

/// The arm of [`plain_body`] that takes a sequence item at column 0.
pub const ITEM_ARM: &str = r"|-(?:[ \t].*)?\n";

/// Returns the pattern of the field of `key` whose value is plain: its key
/// line, with the rest of it after the blanks as group 1, and as group 2 the
/// lines below that continue it, sequence items at column 0 among them where
/// `items` is true. v1 runs it on a whole block.
///
/// v1 writes the white space after the colon as `(?=[ \t]|$)[^\S\n]*`, and
/// this one as [`key_value`] writes it.
///
/// # Panics
///
/// Panics where `key` is so long, about 514,000 bytes or more, that the
/// pattern built for it is past the gateway's size limit.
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

/// Returns the pattern of the field of `key` whose value is a block scalar:
/// its key line, with the indicator, the indicators after it and the rest of
/// the line as groups 1 to 3, and its body as group 4. v1 runs it on a whole
/// block.
///
/// v1 writes the white space after the colon as `(?=[ \t]|$)[^\S\n]*`, and
/// this one as [`key_value`] writes it.
///
/// # Panics
///
/// Panics where `key` is so long, about 514,000 bytes or more, that the
/// pattern built for it is past the gateway's size limit.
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

/// A digit: the indentation indicator of a block scalar's header.
pub static INDENT_DIGIT: LazyLock<Pattern> = LazyLock::new(|| compiled(r"[0-9]", Flags::default()));

/// What may follow a closing quote on its line: blanks, and a comment.
pub static QUOTE_TAIL: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"[ \t]*(?:#.*)?", Flags::default()));

/// The fence that closes a code block, after at most three spaces. v1 runs
/// it on one line.
pub static FENCE_CLOSE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^ {0,3}(`+|~+)[ \t]*$", Flags::default()));

/// The marker that opens a list item, after at most three spaces. v1 runs it
/// on one line.
pub static LIST_MARKER_LINE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r" {0,3}(?:[-*+]|\d{1,9}[.)])(?:\s|$)", Flags::default()));

/// A heading of the first level, after at most three spaces, with its text
/// as group 1. v1 runs it on one line.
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

/// A plain scalar a strict reader resolves to a boolean: `yes`, `no`, `true`,
/// `false`, `on` or `off`, in lower case, capitalized or in upper case. The
/// resolver runs it on a text with no line break but a last one.
pub static IMPLICIT_BOOL: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"^(?:yes|Yes|YES|no|No|NO
                    |true|True|TRUE|false|False|FALSE
                    |on|On|ON|off|Off|OFF)$",
        VERBOSE,
    )
});

/// A plain scalar a strict reader resolves to a float: digits around a dot,
/// with underscores and a signed exponent, a sexagesimal number that ends in
/// a fraction, an infinity or a NaN. The resolver runs it on a text with no
/// line break but a last one.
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

/// A plain scalar a strict reader resolves to an integer: binary, octal,
/// decimal, hexadecimal or sexagesimal digits, with underscores. The resolver
/// runs it on a text with no line break but a last one.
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

/// A plain scalar a strict reader resolves to the merge key, `<<`. The
/// resolver runs it on a text with no line break but a last one.
pub static IMPLICIT_MERGE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:<<)$", Flags::default()));

/// A plain scalar a strict reader resolves to null: a tilde, `null` in lower
/// case, capitalized or in upper case, or nothing. The resolver runs it on a
/// text with no line break but a last one.
pub static IMPLICIT_NULL: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        r"^(?: ~
                    |null|Null|NULL
                    | )$",
        VERBOSE,
    )
});

/// A plain scalar a strict reader resolves to a timestamp: a date of four,
/// two and two digits, or a date and a time, with a fraction and an offset
/// from UTC. The resolver runs it on a text with no line break but a last
/// one.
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

/// A plain scalar a strict reader resolves to the value key, `=`. The
/// resolver runs it on a text with no line break but a last one.
pub static IMPLICIT_VALUE: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:=)$", Flags::default()));

/// A scalar a strict reader resolves to a key of YAML itself: `!`, `&` or `*`,
/// which only a quoted scalar under the non-specific tag `!` can hold. The
/// resolver runs it on a text with no line break but a last one.
pub static IMPLICIT_YAML: LazyLock<Pattern> =
    LazyLock::new(|| compiled(r"^(?:!|&|\*)$", Flags::default()));

/// The parts of a timestamp, each a named group: the year, the month and the
/// day, and where a time follows, its hour, minute and second, the digits of
/// its fraction, and its offset from UTC as `Z` or a sign, hours and minutes.
/// The loader runs it on a text [`IMPLICIT_TIMESTAMP`] takes.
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

/// A character a strict reader allows in no stream: a control character
/// but the tab, the line feed and the carriage return, a lone surrogate, and
/// U+FFFE and U+FFFF. The loader's own reader holds the class, and v1
/// searches a whole body with it for the first such character.
pub static NON_PRINTABLE: LazyLock<Pattern> = LazyLock::new(|| {
    compiled(
        "[^\t\n\r -~\u{85}\u{a0}-\u{d7ff}\u{e000}-\u{fffd}\u{10000}-\u{10ffff}]",
        Flags::default(),
    )
});

/// Compiles a pattern of the page format.
///
/// # Panics
///
/// Panics where the gateway does not compile `text`. A static's text is v1's
/// or its loader's, which the function differential holds the gateway to. A
/// key enters a pattern only through [`re::escape`], as literal text, so a
/// pattern built for a key compiles unless the key is so long, about 514,000
/// bytes or more, that the automaton built for it is past the gateway's size
/// limit.
fn compiled(text: &str, flags: Flags) -> Pattern {
    Pattern::new(text, flags).expect("the gateway should compile a pattern of the page format")
}
