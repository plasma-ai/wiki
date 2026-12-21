//! Gitignore-style glob patterns, as v1's `wiki.util.glob` reads them.
//!
//! v1 translates a glob into the text of a regex and matches a root-relative
//! path with `re`. [`translate`] takes v1's steps in v1's order and builds a
//! [`Glob`] in place of that text: the parts of the regex, each of which
//! matches what `re` matches with it. So a glob is read once, and matching a
//! path compiles and runs no regex.

use std::iter::Peekable;
use std::mem;
use std::str::Chars;
use std::sync::LazyLock;

use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

/// A run of two or more `*`, which v1 collapses to one inside a segment.
pub static STAR_RUN: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\*{2,}", Flags::default()).expect("the gateway should compile the star run")
});

/// A character that opens a set operation `re` may come to read in a class,
/// which v1 escapes in a class it writes.
pub static SET_OPERATOR: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"([&~|])", Flags::default()).expect("the gateway should compile the set operator")
});

/// A glob, as the regex v1 translates it to: what that regex matches, from
/// the start of a text to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glob {
    /// The parts of the regex, in its order.
    parts: Vec<Part>,
}

/// One part of the regex v1 writes for a glob.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// `(?:.+/)?`: nothing, or one or more characters other than a newline
    /// and the `/` after them.
    Folders,
    /// `.+`, which only ends a regex: one or more characters other than a
    /// newline.
    Rest,
    /// `/`.
    Separator,
    /// The translation of one segment of the glob.
    Segment(Segment),
}

/// The translation of one segment of a glob, cut at its stars: it matches
/// one segment of a path whole.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment {
    /// The atoms before the first star, which match the first characters;
    /// every atom where there is no star.
    head: Atoms,
    /// The atoms from the first star to the last, each star among them;
    /// none where there is no star.
    middle: Vec<Atom>,
    /// The atoms after the last star, which match the last characters.
    tail: Atoms,
}

/// A run of atoms that each match one character.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Atoms {
    /// The atoms.
    atoms: Vec<Atom>,
    /// The text they match where each is a character, which a match
    /// compares whole.
    text: Option<String>,
}

/// One item of the translation of a segment. Each matches one character,
/// but [`Atom::Star`], and none matches `/`, so a segment's translation
/// matches one segment of a path whole.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Atom {
    /// `[^/]*`: any run of characters.
    Star,
    /// `[^/]`: any character.
    Any,
    /// A character, escaped.
    Char(char),
    /// `(?!)`, which matches nothing: the class a reversed range leaves
    /// empty.
    Never,
    /// A class.
    Class(Class),
}

/// A character class, as `re` reads the class v1 writes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Class {
    /// Whether the class opens with `^` and holds what its members do not.
    negated: bool,
    /// Whether v1 writes `(?!/)` before it, so it never matches `/`.
    guarded: bool,
    /// The members, in their order.
    members: Vec<Member>,
}

/// One member of a character class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    /// One character.
    Char(char),
    /// The characters from the first to the second, both held.
    Range(char, char),
}

/// A glob that holds no wildcard, as [`literal`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Literal<'a> {
    /// The glob without its one trailing `/` and its leading `/`.
    pub text: &'a str,
    /// Whether it floats: it matches a path whose last segment is its text,
    /// at the root or below a parent path that holds no newline. A glob
    /// that does not float matches the path equal to its text.
    pub floating: bool,
}

/// The segments of a path, which a glob's parts match, with room for the
/// places a glob reaches in them, which each glob put to the path reuses.
pub(crate) struct Segments<'a> {
    /// The text between each two `/`, as `str.split('/')` gives it, and
    /// whether it holds a newline, which `.` does not match.
    texts: Vec<(&'a str, bool)>,
    /// The places a glob stands at between two of its parts, by segment.
    places: Vec<bool>,
    /// The places it stands at after the next part.
    next: Vec<bool>,
}

impl<'a> Segments<'a> {
    /// Splits `path` at each `/`.
    pub(crate) fn new(path: &'a str) -> Self {
        let texts: Vec<(&str, bool)> = path
            .split('/')
            .map(|text| (text, text.contains('\n')))
            .collect();
        let count = texts.len();
        Self {
            texts,
            places: vec![false; count],
            next: vec![false; count],
        }
    }
}

impl Glob {
    /// Returns whether the glob matches `candidate`, as v1's regex does:
    /// `re.match` of a regex anchored at both ends.
    pub fn is_match(&self, candidate: &str) -> bool {
        let mut segments = Segments::new(candidate);
        let reached = self.reach(&mut segments);
        reached[reached.len() - 1]
    }

    /// Returns whether the glob matches the path `segments` spell, or one of
    /// its ancestors: each text the path holds before a `/` that is not
    /// empty, as v1's loop over a path and its parents tests them.
    pub(crate) fn is_match_within(&self, segments: &mut Segments<'_>) -> bool {
        let empty = segments.texts[0].0.is_empty();
        let reached = self.reach(segments);
        reached
            .iter()
            .enumerate()
            .any(|(end, &matched)| matched && ((end > 0) || !empty))
    }

    /// Returns, for each segment of `segments`, whether the regex matches
    /// the text from the path's start to that segment's end.
    ///
    /// The regex is run part by part over the places it may stand at
    /// between the parts: the start of a segment before a part that opens
    /// one, and the end of a segment before a `/` and at the regex's end.
    /// No part of the regex but a [`Part::Separator`] and the `/` of
    /// [`Part::Folders`] matches `/`, so those are the only places.
    fn reach<'s>(&self, segments: &'s mut Segments<'_>) -> &'s [bool] {
        let Segments {
            texts,
            places,
            next,
        } = segments;
        let count = texts.len();
        places.fill(false);
        places[0] = true;
        for part in &self.parts {
            match part {
                Part::Folders | Part::Rest => {
                    // Folders can match nothing, or end after the slash
                    // that follows a run. Rest ends at the segment itself.
                    let ends = if matches!(part, Part::Folders) {
                        next.copy_from_slice(places);
                        &mut next[1..]
                    } else {
                        next.fill(false);
                        &mut next[..]
                    };
                    // Any earlier start since the last newline reaches
                    // this end. Even between empty segments the slash
                    // supplies the one character the run needs.
                    let mut earlier = false;
                    for (end, reached) in ends.iter_mut().enumerate() {
                        let (text, newline) = texts[end];
                        if newline {
                            earlier = false;
                            continue;
                        }
                        *reached |= earlier || (places[end] && !text.is_empty());
                        earlier |= places[end];
                    }
                }
                Part::Separator => {
                    next[0] = false;
                    next[1..].copy_from_slice(&places[..count - 1]);
                }
                Part::Segment(segment) => {
                    for start in 0..count {
                        next[start] = places[start] && segment.fills(texts[start].0);
                    }
                }
            }
            mem::swap(places, next);
        }
        places
    }
}

impl Segment {
    /// Cuts `atoms`, the translation of a segment, at its first star and at
    /// its last.
    fn new(mut atoms: Vec<Atom>) -> Self {
        let first = atoms.iter().position(|atom| matches!(atom, Atom::Star));
        let last = atoms.iter().rposition(|atom| matches!(atom, Atom::Star));
        let (Some(first), Some(last)) = (first, last) else {
            return Self {
                head: Atoms::new(atoms),
                middle: Vec::new(),
                tail: Atoms::new(Vec::new()),
            };
        };
        let tail = atoms.split_off(last + 1);
        let middle = atoms.split_off(first);
        Self {
            head: Atoms::new(atoms),
            middle,
            tail: Atoms::new(tail),
        }
    }

    /// Returns whether the segment matches all of `text`, a segment of a
    /// path.
    ///
    /// Each atom but a star matches one character, so the head matches the
    /// text's first characters and the tail its last ones, and the middle
    /// matches what is left.
    fn fills(&self, text: &str) -> bool {
        if self.middle.is_empty() {
            return match &self.head.text {
                Some(head) => text == head,
                None => {
                    let mut chars = text.chars();
                    self.head
                        .atoms
                        .iter()
                        .all(|atom| chars.next().is_some_and(|c| atom.holds(c)))
                        && chars.next().is_none()
                }
            };
        }
        let start = match &self.head.text {
            Some(head) if text.starts_with(head.as_str()) => head.len(),
            Some(_) => return false,
            None => {
                let mut head = text.char_indices();
                let mut start = 0;
                for atom in &self.head.atoms {
                    match head.next() {
                        Some((at, c)) if atom.holds(c) => start = at + c.len_utf8(),
                        _ => return false,
                    }
                }
                start
            }
        };
        let rest = &text[start..];
        let end = match &self.tail.text {
            Some(tail) if rest.ends_with(tail.as_str()) => rest.len() - tail.len(),
            Some(_) => return false,
            None => {
                let mut tail = rest.char_indices().rev();
                let mut end = rest.len();
                for atom in self.tail.atoms.iter().rev() {
                    match tail.next() {
                        Some((at, c)) if atom.holds(c) => end = at,
                        _ => return false,
                    }
                }
                end
            }
        };
        starred(&self.middle, &rest[..end])
    }
}

impl Atoms {
    /// Holds `atoms`, with the text they match where each is a character.
    fn new(atoms: Vec<Atom>) -> Self {
        let text = atoms
            .iter()
            .map(|atom| {
                if let Atom::Char(c) = atom {
                    Some(*c)
                } else {
                    None
                }
            })
            .collect();
        Self { atoms, text }
    }
}

impl Class {
    /// Reads the text between the brackets of a class v1 writes, as `re`'s
    /// parser reads a set (`_parse` in `re/_parser.py`), and gives it
    /// `guarded`.
    ///
    /// The text is one v1 writes: a `]` in it can only open it, after a `^`
    /// where it opens with one, which `re` reads as a member while the set
    /// is empty; an unescaped `-` in it never ends it, and stands either
    /// between the ends of a range, whose ends are in order, or right after
    /// the `^` of a class that opened with `!` once a reversed range was
    /// dropped from before it (`[b-a!-z]`), which `re` reads as a member;
    /// and each escape is a backslash before a character that is no letter
    /// or digit, which `re` reads as that character. So it holds no syntax
    /// `re` would refuse, and its end stands where `re` meets the `]` that
    /// closes the class.
    fn parse(text: &str, guarded: bool) -> Self {
        let (negated, text) = match text.strip_prefix('^') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let mut chars = text.chars().peekable();
        let mut members = Vec::new();
        while let Some(first) = unescaped(&mut chars) {
            let last = chars.next_if_eq(&'-').and_then(|_| unescaped(&mut chars));
            members.push(match last {
                Some(last) => Member::Range(first, last),
                None => Member::Char(first),
            });
        }
        Self {
            negated,
            guarded,
            members,
        }
    }

    /// Returns whether the class matches `c`.
    fn holds(&self, c: char) -> bool {
        let member = self.members.iter().any(|member| match *member {
            Member::Char(held) => c == held,
            Member::Range(first, last) => (first..=last).contains(&c),
        });
        (member != self.negated) && !(self.guarded && (c == '/'))
    }
}

impl Atom {
    /// Returns whether the atom, one that matches one character, matches
    /// `c`.
    fn holds(&self, c: char) -> bool {
        match self {
            Self::Star | Self::Any => c != '/',
            Self::Char(held) => c == *held,
            Self::Never => false,
            Self::Class(class) => class.holds(c),
        }
    }
}

/// Translates the gitignore-style glob `pattern` into the regex v1 matches a
/// root-relative path with, as v1's `translate` does.
///
/// One trailing `/` is stripped first. A leading `/` is stripped and anchors
/// the glob at the root; any other glob that holds a `/` is anchored too, and
/// one that holds none floats, matching its one segment at any depth. A
/// whole segment of `**` spans folders: a leading or a middle one matches
/// any run of folders, none among them, and a trailing one everything
/// strictly inside the folder before it. Inside any other segment `*`, `?`
/// and a class never match `/`, and an embedded `**` is a `*`. Every text is
/// a glob.
pub fn translate(pattern: &str) -> Glob {
    let pattern = pattern.strip_suffix('/').unwrap_or(pattern);
    let (pattern, floating) = match pattern.strip_prefix('/') {
        Some(rest) => (rest, false),
        None => (pattern, !pattern.contains('/')),
    };
    let mut parts = Vec::new();
    if floating {
        parts.push(Part::Folders);
    }
    let mut pending_separator = false;
    let segments: Vec<&str> = pattern.split('/').collect();
    // A run of `**` segments is one: each spans the same folders, and
    // several side by side make v1's regex backtrack on a deep path.
    let segments: Vec<&str> = segments
        .iter()
        .enumerate()
        .filter(|&(index, segment)| {
            (*segment != "**") || (index == 0) || (segments[index - 1] != "**")
        })
        .map(|(_, segment)| *segment)
        .collect();
    for (index, segment) in segments.iter().enumerate() {
        if pending_separator {
            parts.push(Part::Separator);
            pending_separator = false;
        }
        if *segment == "**" {
            if index == segments.len() - 1 {
                parts.push(Part::Rest);
            } else {
                parts.push(Part::Folders);
            }
        } else {
            parts.push(Part::Segment(Segment::new(translate_segment(segment))));
            pending_separator = true;
        }
    }
    Glob { parts }
}

/// Returns the text of a glob that holds no wildcard, and whether it floats,
/// as v1's `literal` does; `None` for a glob that holds `*`, `?` or `[`.
///
/// Such a glob translates to its own text, escaped, so it matches by
/// equality: a caller can look a path up by it in place of matching it.
pub fn literal(pattern: &str) -> Option<Literal<'_>> {
    if pattern.contains(['*', '?', '[']) {
        return None;
    }
    let pattern = pattern.strip_suffix('/').unwrap_or(pattern);
    if let Some(text) = pattern.strip_prefix('/') {
        return Some(Literal {
            text,
            floating: false,
        });
    }
    Some(Literal {
        text: pattern,
        floating: !pattern.contains('/'),
    })
}

/// Translates one segment of a glob, as v1's `_translate_segment` does.
///
/// `*` and `?` match inside the segment. `[...]` is a class of `fnmatch`'s
/// form that never matches `/` either: `!` first negates it, `]` first is a
/// member, a `[` with no `]` after it is a `[`, and a reversed range matches
/// nothing. An embedded `**` is a `*`, and every other character is itself.
fn translate_segment(segment: &str) -> Vec<Atom> {
    let segment = STAR_RUN.sub_with(segment, |_| "*");
    let mut atoms = Vec::new();
    let mut index = 0;
    while let Some(c) = segment[index..].chars().next() {
        match c {
            '*' => {
                atoms.push(Atom::Star);
                index += 1;
            }
            '?' => {
                atoms.push(Atom::Any);
                index += 1;
            }
            '[' => {
                // The class runs to the first `]` past a `!` and a `]` that
                // open it.
                let mut end = index + 1;
                if segment[end..].starts_with('!') {
                    end += 1;
                }
                if segment[end..].starts_with(']') {
                    end += 1;
                }
                let Some(close) = segment[end..].find(']') else {
                    atoms.push(Atom::Char('['));
                    index += 1;
                    continue;
                };
                let end = end + close;
                atoms.push(class(&segment, index, end));
                index = end + 1;
            }
            _ => {
                atoms.push(Atom::Char(c));
                index += c.len_utf8();
            }
        }
    }
    atoms
}

/// Translates the class of `segment` whose `[` is at the byte offset `open`
/// and whose `]` is at `close`, as v1's `_translate_segment` does.
///
/// v1 cuts the members at each `-` that forms a range, merges each reversed
/// range away, which `re` would refuse and git reads as nothing, escapes
/// what `re` reads otherwise in a class, and writes the class whole.
fn class(segment: &str, open: usize, close: usize) -> Atom {
    let body = &segment[open + 1..close];
    let (stuff, spans_separator) = if body.contains('-') {
        // A `-` first, or first after `!`, is no range's.
        let negated = body.starts_with('!');
        let mut separator = skipped(segment, open, if negated { 3 } else { 2 });
        let mut start = open + 1;
        let mut chunks: Vec<String> = Vec::new();
        while let Some(found) = segment
            .get(separator..close)
            .and_then(|rest| rest.find('-'))
        {
            let found = separator + found;
            chunks.push(segment[start..found].to_owned());
            start = found + 1;
            separator = skipped(segment, found, 3);
        }
        let chunk = &segment[start..close];
        if !chunk.is_empty() {
            chunks.push(chunk.to_owned());
        } else if let Some(last) = chunks.last_mut() {
            last.push('-');
        }
        for k in (1..chunks.len()).rev() {
            if let (Some(last), Some(first)) =
                (chunks[k - 1].chars().next_back(), chunks[k].chars().next())
                && (last > first)
            {
                let mut merged = chunks[k - 1][..chunks[k - 1].len() - last.len_utf8()].to_owned();
                merged.push_str(&chunks[k][first.len_utf8()..]);
                chunks[k - 1] = merged;
                chunks.remove(k);
            }
        }
        // A range that holds `/` would cross from one segment into the next.
        let spans_separator = chunks.windows(2).any(|pair| {
            let last = pair[0].chars().next_back();
            let first = pair[1].chars().next();
            matches!((last, first), (Some(last), Some(first)) if (last < '/') && ('/' < first))
        });
        // A `-` that forms no range is escaped, so `re` reads no `--` as a set
        // difference.
        let escaped: Vec<String> = chunks
            .iter()
            .map(|chunk| chunk.replace('\\', r"\\").replace('-', r"\-"))
            .collect();
        (escaped.join("-"), spans_separator)
    } else {
        (body.replace('\\', r"\\"), false)
    };
    if stuff.is_empty() {
        return Atom::Never;
    }
    if stuff == "!" {
        return Atom::Any;
    }
    let stuff = SET_OPERATOR.sub_with(&stuff, |operator| format!(r"\{}", operator.as_str()));
    let stuff = if let Some(rest) = stuff.strip_prefix('!') {
        format!("^{rest}")
    } else if stuff.starts_with(['^', '[']) {
        format!(r"\{stuff}")
    } else {
        stuff.into_owned()
    };
    // A class never matches `/`: a negated one or one with a range that
    // holds it would.
    let guarded = stuff.starts_with('^') || spans_separator;
    Atom::Class(Class::parse(&stuff, guarded))
}

/// Returns the next member character of a class's text: an escaped
/// character, or one that stands alone.
fn unescaped(chars: &mut Peekable<Chars<'_>>) -> Option<char> {
    let c = chars.next()?;
    if c == '\\' { chars.next() } else { Some(c) }
}

/// Returns the byte offset `count` characters past the byte offset `from` of
/// `text`, or the end of `text` where it has fewer.
fn skipped(text: &str, from: usize, count: usize) -> usize {
    text[from..]
        .char_indices()
        .nth(count)
        .map_or(text.len(), |(offset, _)| from + offset)
}

/// Returns whether `atoms`, which open and end with [`Atom::Star`], match all
/// of `text`.
///
/// A mismatch goes back to the last star, which takes one character more;
/// the first atom is a star, so there is always one. A segment of a path
/// holds no `/`, so a star takes any character there.
fn starred(atoms: &[Atom], text: &str) -> bool {
    let mut star = (1, 0);
    let (mut atom, mut at) = star;
    loop {
        match atoms.get(atom) {
            Some(Atom::Star) => {
                star = (atom + 1, at);
                atom += 1;
                continue;
            }
            Some(one) => {
                if let Some(c) = text[at..].chars().next()
                    && one.holds(c)
                {
                    atom += 1;
                    at += c.len_utf8();
                    continue;
                }
            }
            None if at == text.len() => return true,
            None => {}
        }
        let (after, from) = star;
        let Some(c) = text[from..].chars().next() else {
            return false;
        };
        star = (after, from + c.len_utf8());
        (atom, at) = star;
    }
}
