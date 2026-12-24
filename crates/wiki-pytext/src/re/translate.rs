//! The translator of a pattern: a syntax tree to the text of a native
//! pattern that matches as Python does.
//!
//! Nothing of the Python text is passed through. Every character is written
//! by its number and every class as the ranges it holds, because the two
//! dialects read the same text apart: the native `\w`, `\d`, `\s` and `\b`
//! hold other characters, and a native class reads `&&` and `--` as set
//! operations.

use std::fmt;
use std::fmt::Write as _;
use std::sync::LazyLock;
use std::sync::OnceLock;

use crate::re::parse::At;
use crate::re::parse::Category;
use crate::re::parse::Class;
use crate::re::parse::Member;
use crate::re::parse::Node;
use crate::re::parse::Tree;
use crate::re::pattern::SIZE_LIMIT;
use crate::unicode;
use crate::unicode::CharMap;

/// The last code point.
const LAST: u32 = 0x0010_FFFF;

/// The last code point of the Basic Multilingual Plane. Python's compiler
/// folds the case of a class member up to it ahead of a match and of one
/// past it during the match.
const LAST_BMP: u32 = 0xFFFF;

/// The surrogates: code points a pattern can name and no text holds.
const SURROGATES: (u32, u32) = (0xD800, 0xDFFF);

/// A class no character is in, for what never matches.
const NOTHING: &str = r"[^\x{0}-\x{10FFFF}]";

/// The class of the word characters, as `\b` and `\B` read it.
static WORD: LazyLock<String> = LazyLock::new(|| {
    let mut text = String::new();
    category(Category::Word).write(&mut text);
    text
});

/// The folded spelling of an ASCII letter can include non-ASCII characters.
/// Scan the Unicode case tables just once per letter across native forms.
static FOLDED: [OnceLock<String>; 128] = [const { OnceLock::new() }; 128];

/// How a native pattern spells `\b` and `\B`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Boundary {
    /// As the native boundary of ASCII words, which reads a text as Python
    /// does where every word character of the text is an ASCII one.
    Ascii,
    /// From the word class, with lookarounds, for any text.
    Spelled,
}

/// How a native pattern spells a `$` outside the multiline flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Dollar {
    /// As the end of the text, for a text that does not end in a newline.
    End,
    /// As the end of a line, for a text whose one newline is its last
    /// character.
    Line,
    /// With a lookahead, for any text.
    Spelled,
}

/// A native spelling too large to pass to the compiler.
#[derive(Debug, thiserror::Error)]
#[error("the translated pattern exceeds the size limit of {SIZE_LIMIT} bytes")]
pub(super) struct SizeError;

/// Returns the native pattern of `tree`. An alternation is written inside a
/// group, so the text takes an anchor before or after it as it is.
pub(super) fn translate(
    tree: &Tree,
    boundary: Boundary,
    dollar: Dollar,
) -> Result<String, SizeError> {
    // Each spelled boundary copies the word class four times. A few KiB
    // of assertions alone can exhaust the budget before compilation.
    if boundary == Boundary::Spelled
        && tree.uses.boundaries > 0
        && tree.uses.boundaries > SIZE_LIMIT / WORD.len() / 4
    {
        return Err(SizeError);
    }
    write(tree, ZeroWidth::Written { boundary, dollar })
}

/// Returns the line filter of `tree`: its native pattern with `\b`, `\B` and
/// each lookaround, with what it holds, left out, and a `$` outside the
/// multiline flag written as the end of the text. It matches every text
/// that does not end in a newline and that `tree` matches, and holds no
/// lookaround. An item of no width consumes nothing, so a match of `tree`
/// takes the same path through what is left of it; the anchors are kept,
/// so the automaton refuses a line at an anchor as the pattern does.
pub(super) fn filter(tree: &Tree) -> Result<String, SizeError> {
    write(tree, ZeroWidth::Filter)
}

/// Returns whether a match neither consumes a newline nor depends on its
/// surroundings. The caller separately checks that it consumes some text.
pub(super) fn within_line(node: &Node) -> bool {
    let newline = u32::from('\n');
    match node {
        // A newline has no case variants.
        Node::Literal { code, negated, .. } => (*code == newline) == *negated,
        Node::Any { dot_all } => !dot_all,
        Node::Class(class) => !members(class).contains(newline),
        Node::Group(node) | Node::Repeat { node, .. } => within_line(node),
        Node::Concat(nodes) | Node::Branch(nodes) => nodes.iter().all(within_line),
        Node::At(_) | Node::Look { .. } | Node::Backreference(_) => false,
        Node::Failure => true,
    }
}

/// Returns a whole-text prefilter of `tree` for the automaton: every
/// zero-width assertion (anchors, word boundaries and lookarounds) is left
/// out so the filter matches any text holding a line `tree` matches.
pub(super) fn text_filter(tree: &Tree) -> Result<String, SizeError> {
    write(tree, ZeroWidth::TextFilter)
}

/// Collects required literal runs from alternatives with gaps. A match
/// must contain all the runs of at least one arm. Never descend into an
/// optional item or assertion to infer a required run.
pub(super) fn literal_groups(node: &Node) -> Option<Vec<Vec<String>>> {
    match node {
        Node::Group(node) | Node::Repeat { node, min: 1.., .. } => literal_groups(node),
        Node::Concat(nodes) => nodes.iter().find_map(literal_groups),
        Node::Branch(arms) => arms.iter().map(literals).collect(),
        _ => None,
    }
}

/// Uses the same spelling as the pattern for Unicode and scoped flags.
/// Skip short runs and arms with no repeat, where the automaton is cheap.
fn literals(arm: &Node) -> Option<Vec<String>> {
    let Node::Concat(nodes) = arm else {
        return None;
    };
    if !nodes.iter().any(|node| matches!(node, Node::Repeat { .. })) {
        return None;
    }
    let mut runs = Vec::new();
    for run in nodes.split(|node| !matches!(node, Node::Literal { negated: false, .. })) {
        if run.len() < 2 {
            continue;
        }
        let mut writer = Writer::new(ZeroWidth::TextFilter);
        for node in run {
            writer.node(node).ok()?;
        }
        runs.push(writer.text);
    }
    (runs.len() >= 2).then_some(runs)
}

fn write(tree: &Tree, zero_width: ZeroWidth) -> Result<String, SizeError> {
    let mut writer = Writer::new(zero_width);
    writer.node(&tree.root)?;
    Ok(writer.text)
}

/// What a writer makes of an item of no width.
#[derive(Debug, Clone, Copy)]
enum ZeroWidth {
    /// Writes it, with `\b`, `\B` and a `$` outside the multiline flag in
    /// these spellings.
    Written { boundary: Boundary, dollar: Dollar },
    /// Leaves out `\b`, `\B` and each lookaround, and writes an anchor as
    /// for a text that does not end in a newline.
    Filter,
    /// Leaves out every anchor, boundary and lookaround, for a whole-text
    /// prefilter run before splitting into lines.
    TextFilter,
}

struct Writer {
    text: String,
    zero_width: ZeroWidth,
    /// How many look-behinds hold the node being written.
    look_behinds: usize,
}

impl Writer {
    fn new(zero_width: ZeroWidth) -> Self {
        Self {
            text: String::new(),
            zero_width,
            look_behinds: 0,
        }
    }

    fn node(&mut self, node: &Node) -> Result<(), SizeError> {
        match node {
            Node::Literal {
                code,
                negated,
                ignore_case,
            } => {
                if *negated {
                    literal(*code, *ignore_case)
                        .complement()
                        .write(&mut self.text);
                } else if *ignore_case && let Some(entry) = FOLDED.get(*code as usize) {
                    self.text.push_str(entry.get_or_init(|| {
                        let mut text = String::new();
                        literal(*code, true).write(&mut text);
                        text
                    }));
                } else {
                    literal(*code, *ignore_case).write(&mut self.text);
                }
            }
            Node::Any { dot_all: true } => self.text.push_str(r"[\x{0}-\x{10FFFF}]"),
            Node::Any { dot_all: false } => self.text.push_str(r"[^\x{A}]"),
            Node::Class(class) => members(class).write(&mut self.text),
            Node::At(place) => match (self.zero_width, place) {
                (ZeroWidth::Written { boundary, dollar }, _) => self.at(*place, boundary, dollar),
                (ZeroWidth::Filter, At::Boundary | At::NotBoundary)
                | (ZeroWidth::TextFilter, _) => {}
                (ZeroWidth::Filter, _) => self.at(*place, Boundary::Spelled, Dollar::End),
            },
            Node::Group(node) => {
                self.text.push('(');
                self.node(node)?;
                self.text.push(')');
            }
            Node::Concat(nodes) => {
                for node in nodes {
                    self.node(node)?;
                }
            }
            Node::Branch(nodes) => {
                self.text.push_str("(?:");
                for (index, node) in nodes.iter().enumerate() {
                    if index > 0 {
                        self.text.push('|');
                    }
                    self.node(node)?;
                }
                self.text.push(')');
            }
            Node::Repeat {
                min,
                max,
                lazy,
                node,
            } => self.repeat(*min, *max, *lazy, node)?,
            Node::Look { .. }
                if matches!(self.zero_width, ZeroWidth::Filter | ZeroWidth::TextFilter) => {}
            Node::Look {
                behind,
                negated,
                node,
            } => {
                self.text.push_str(match (behind, negated) {
                    (false, false) => "(?=",
                    (false, true) => "(?!",
                    (true, false) => "(?<=",
                    (true, true) => "(?<!",
                });
                if *behind {
                    self.look_behinds += 1;
                    self.node(node)?;
                    self.look_behinds -= 1;
                } else {
                    self.node(node)?;
                }
                self.text.push(')');
            }
            Node::Backreference(group) => {
                append(&mut self.text, format_args!(r"\{group}"));
            }
            Node::Failure => self.text.push_str(NOTHING),
        }
        if self.text.len() > SIZE_LIMIT {
            return Err(SizeError);
        }
        Ok(())
    }

    /// Writes a repeat. One of at most one round is written as the choice
    /// it is, between the item and nothing: the native engines take no
    /// quantifier on an item of no width, such as a lookaround, and a choice
    /// tries the same things in the same order. Inside a look-behind, one of
    /// no round is written as a negative lookahead of what never matches: a
    /// look-behind needs one width, and Python gives a repeat of no round the
    /// width 0.
    fn repeat(
        &mut self,
        min: u32,
        max: Option<u32>,
        lazy: bool,
        node: &Node,
    ) -> Result<(), SizeError> {
        match (min, max) {
            (1, Some(1)) => self.node(node)?,
            (_, Some(0)) if self.look_behinds > 0 => {
                // The item is never tried, and its groups still count.
                self.text.push_str("(?!");
                self.text.push_str(NOTHING);
                self.node(node)?;
                self.text.push(')');
            }
            (_, Some(max @ (0 | 1))) => {
                self.text.push_str("(?:");
                if max == 0 {
                    // The item is never tried, and its groups still count.
                    self.text.push('|');
                    self.text.push_str(NOTHING);
                    self.node(node)?;
                } else if lazy {
                    self.text.push('|');
                    self.node(node)?;
                } else {
                    self.node(node)?;
                    self.text.push('|');
                }
                self.text.push(')');
            }
            _ => {
                let atom = matches!(
                    node,
                    Node::Literal { .. }
                        | Node::Any { .. }
                        | Node::Class(_)
                        | Node::Group(_)
                        | Node::Branch(_)
                        | Node::Failure
                );
                if atom {
                    self.node(node)?;
                } else {
                    self.text.push_str("(?:");
                    self.node(node)?;
                    self.text.push(')');
                }
                match max {
                    None => {
                        append(&mut self.text, format_args!("{{{min},}}"));
                    }
                    Some(max) => {
                        append(&mut self.text, format_args!("{{{min},{max}}}"));
                    }
                }
                if lazy {
                    self.text.push('?');
                }
            }
        }
        Ok(())
    }

    fn at(&mut self, place: At, boundary: Boundary, dollar: Dollar) {
        match (place, boundary, dollar) {
            (At::StartOfText, _, _) => self.text.push_str(r"\A"),
            (At::StartOfLine, _, _) => self.text.push_str("(?m:^)"),
            (At::EndOfText, _, _) | (At::Dollar, _, Dollar::End) => self.text.push_str(r"\z"),
            (At::EndOfLine, _, _) | (At::Dollar, _, Dollar::Line) => self.text.push_str("(?m:$)"),
            (At::Dollar, _, Dollar::Spelled) => self.text.push_str(r"(?=\x{A}?\z)"),
            (At::Boundary, Boundary::Ascii, _) => self.text.push_str(r"(?-u:\b)"),
            (At::NotBoundary, Boundary::Ascii, _) => self.text.push_str(r"(?-u:\B)"),
            (At::Boundary, Boundary::Spelled, _) => {
                let word = WORD.as_str();
                append(
                    &mut self.text,
                    format_args!("(?:(?<={word})(?!{word})|(?<!{word})(?={word}))"),
                );
            }
            (At::NotBoundary, Boundary::Spelled, _) => {
                let word = WORD.as_str();
                append(
                    &mut self.text,
                    format_args!("(?:(?<={word})(?={word})|(?<!{word})(?!{word}))"),
                );
            }
        }
    }
}

/// A set of code points: ranges in ascending order, no two of which overlap
/// or touch. It may hold surrogates, which are left out when it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CodeSet {
    ranges: Vec<(u32, u32)>,
}

impl CodeSet {
    /// Builds the set of the code points that `ranges` hold, in any order.
    fn new(mut ranges: Vec<(u32, u32)>) -> Self {
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (lo, hi) in ranges {
            match merged.last_mut() {
                Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        Self { ranges: merged }
    }

    fn contains(&self, code: u32) -> bool {
        let index = self.ranges.partition_point(|&(_, hi)| hi < code);
        self.ranges.get(index).is_some_and(|&(lo, _)| lo <= code)
    }

    fn complement(&self) -> Self {
        let mut ranges = Vec::with_capacity(self.ranges.len() + 1);
        let mut next = 0;
        for &(lo, hi) in &self.ranges {
            if lo > next {
                ranges.push((next, lo - 1));
            }
            next = hi + 1;
        }
        if next <= LAST {
            ranges.push((next, LAST));
        }
        Self { ranges }
    }

    /// Returns the set without the code points of `other`.
    fn without(&self, other: &Self) -> Self {
        let mut ranges = Vec::with_capacity(self.ranges.len());
        let mut others = other.ranges.iter().copied().peekable();
        for &(lo, hi) in &self.ranges {
            let mut next = lo;
            while let Some(&(other_lo, other_hi)) = others.peek() {
                if other_lo > hi {
                    break;
                }
                if other_hi >= next {
                    if other_lo > next {
                        ranges.push((next, other_lo - 1));
                    }
                    next = other_hi + 1;
                }
                if other_hi > hi {
                    break;
                }
                others.next();
            }
            if next <= hi {
                ranges.push((next, hi));
            }
        }
        Self { ranges }
    }

    /// Writes the set as a native class, or as one character where it holds
    /// one.
    fn write(&self, text: &mut String) {
        let held = self.without(&Self {
            ranges: vec![SURROGATES],
        });
        match held.ranges[..] {
            [] => text.push_str(NOTHING),
            [(lo, hi)] if lo == hi => {
                append(text, format_args!(r"\x{{{lo:X}}}"));
            }
            _ => {
                text.push('[');
                for &(lo, hi) in &held.ranges {
                    append(text, format_args!(r"\x{{{lo:X}}}"));
                    if hi > lo {
                        append(text, format_args!(r"-\x{{{hi:X}}}"));
                    }
                }
                text.push(']');
            }
        }
    }
}

/// Returns the characters a literal matches: the character, or under the
/// ignore-case flag every character `_sre` compares equal to it.
fn literal(code: u32, ignore_case: bool) -> CodeSet {
    if !(ignore_case && is_cased(code)) {
        return CodeSet::new(vec![(code, code)]);
    }
    let lowered = lower(code);
    let mut folded = vec![(lowered, lowered)];
    folded.extend(cases(lowered));
    unfolded(&CodeSet::new(folded))
}

/// Returns the characters a class matches.
///
/// Under the ignore-case flag this is what `_optimize_charset` of Python's
/// compiler builds and `_sre` then reads. A class with no cased member
/// matches as written. Any other class matches a character whose lower case
/// it holds, where it holds: the lower case of each member up to the end of
/// the Basic Multilingual Plane, with the other cases of that lower case; a
/// range that passes that end whole, which also takes a character by the
/// upper case of its lower case; and each class escape, read on the lower
/// case.
fn members(class: &Class) -> CodeSet {
    let mut written = Vec::new();
    let mut folded = Vec::new();
    let mut narrow = Vec::new();
    let mut wide = Vec::new();
    let mut cased = false;
    for member in &class.members {
        match *member {
            Member::Literal(code) => {
                written.push((code, code));
                if class.ignore_case {
                    let lowered = lower(code);
                    folded.push((lowered, lowered));
                    folded.extend(cases(lowered));
                    cased |= is_cased(lowered);
                }
            }
            Member::Range(lo, hi) => {
                written.push((lo, hi));
                if !class.ignore_case {
                    continue;
                }
                if lo <= LAST_BMP {
                    narrow.push((lo, hi.min(LAST_BMP)));
                }
                if hi > LAST_BMP {
                    wide.push((lo, hi));
                    cased = true;
                } else {
                    cased |= holds_key(&unicode::RE_LOWER, lo, hi)
                        || holds_key(&unicode::RE_UPPER, lo, hi);
                }
            }
            Member::Category(named) => {
                let set = category(named);
                if class.ignore_case {
                    folded.extend(&set.ranges);
                }
                written.extend(set.ranges);
            }
        }
    }
    let set = if cased {
        // Overlapping ranges share their case variants. Fold their union
        // so even a class of many ranges scans the case tables only once.
        if !narrow.is_empty() {
            let lowered = image(&CodeSet::new(narrow), &unicode::RE_LOWER);
            for &(key, others) in unicode::RE_CASES.entries() {
                if lowered.contains(u32::from(key)) {
                    folded.extend(others.iter().map(|&c| (u32::from(c), u32::from(c))));
                }
            }
            folded.extend(lowered.ranges);
        }
        let wide = CodeSet::new(wide);
        for &(key, upper) in unicode::RE_UPPER.entries() {
            if wide.contains(u32::from(upper)) {
                folded.push((u32::from(key), u32::from(key)));
            }
        }
        folded.extend(wide.ranges);
        unfolded(&CodeSet::new(folded))
    } else {
        CodeSet::new(written)
    };
    if class.negated { set.complement() } else { set }
}

/// Returns the characters a class escape matches.
fn category(named: Category) -> CodeSet {
    let (table, negated) = match named {
        Category::Digit => (&unicode::DECIMAL, false),
        Category::NotDigit => (&unicode::DECIMAL, true),
        Category::Space => (&unicode::WHITESPACE, false),
        Category::NotSpace => (&unicode::WHITESPACE, true),
        Category::Word => (&unicode::ALNUM, false),
        Category::NotWord => (&unicode::ALNUM, true),
    };
    let mut ranges: Vec<(u32, u32)> = table
        .ranges()
        .iter()
        .map(|range| (u32::from(*range.start()), u32::from(*range.end())))
        .collect();
    if matches!(named, Category::Word | Category::NotWord) {
        ranges.push((u32::from('_'), u32::from('_')));
    }
    let set = CodeSet::new(ranges);
    if negated { set.complement() } else { set }
}

/// Returns the characters whose lower case `folded` holds.
fn unfolded(folded: &CodeSet) -> CodeSet {
    let mut changed = Vec::new();
    let mut ranges = Vec::new();
    for &(key, lowered) in unicode::RE_LOWER.entries() {
        changed.push((u32::from(key), u32::from(key)));
        if folded.contains(u32::from(lowered)) {
            ranges.push((u32::from(key), u32::from(key)));
        }
    }
    ranges.extend(folded.without(&CodeSet::new(changed)).ranges);
    CodeSet::new(ranges)
}

/// Returns what `map` makes of the code points of `set`: each one it
/// changes as what it maps to, and every other as it is.
fn image(set: &CodeSet, map: &CharMap<char>) -> CodeSet {
    let mut changed = Vec::new();
    let mut ranges = Vec::new();
    for &(key, mapped) in map.entries() {
        if set.contains(u32::from(key)) {
            changed.push((u32::from(key), u32::from(key)));
            ranges.push((u32::from(mapped), u32::from(mapped)));
        }
    }
    ranges.extend(set.without(&CodeSet::new(changed)).ranges);
    CodeSet::new(ranges)
}

/// Returns whether `map` changes a code point from `lo` to `hi`.
fn holds_key(map: &CharMap<char>, lo: u32, hi: u32) -> bool {
    let entries = map.entries();
    let index = entries.partition_point(|&(key, _)| u32::from(key) < lo);
    entries
        .get(index)
        .is_some_and(|&(key, _)| u32::from(key) <= hi)
}

/// Returns the lower case `_sre` compares `code` by.
fn lower(code: u32) -> u32 {
    char::from_u32(code)
        .and_then(|c| unicode::RE_LOWER.get(c))
        .map_or(code, u32::from)
}

/// Returns whether `_sre` reads `code` as a cased character: one that its
/// lower case or its upper case changes.
fn is_cased(code: u32) -> bool {
    char::from_u32(code)
        .is_some_and(|c| unicode::RE_LOWER.get(c).is_some() || unicode::RE_UPPER.get(c).is_some())
}

/// Returns the other characters a pattern matches for a character in lower
/// case.
fn cases(lowered: u32) -> impl Iterator<Item = (u32, u32)> {
    char::from_u32(lowered)
        .and_then(|c| unicode::RE_CASES.get(c))
        .unwrap_or_default()
        .iter()
        .map(|&c| (u32::from(c), u32::from(c)))
}

/// Appends formatted text to `text`.
fn append(text: &mut String, arguments: fmt::Arguments<'_>) {
    // A write to a `String` cannot fail.
    let _ = text.write_fmt(arguments);
}
