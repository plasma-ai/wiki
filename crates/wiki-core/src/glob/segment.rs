//! Matching within one path component, where every atom except `*`
//! consumes exactly one Unicode character.

use std::mem;

use crate::glob::STAR_RUN;

/// The fixed-width runs between stars. Leading and trailing stars leave
/// empty runs so the first and last runs are always anchored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Segment {
    runs: Vec<Run>,
}

impl Segment {
    pub(super) fn new(pattern: &str) -> Self {
        // Collapse stars before parsing, including inside character classes.
        let pattern = STAR_RUN.sub_with(pattern, |_| "*");
        let mut rest = pattern.as_ref();
        let mut runs = Vec::new();
        let mut atoms = Vec::new();
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            match c {
                '*' => runs.push(Run::new(mem::take(&mut atoms))),
                '?' => atoms.push(Atom::Any),
                '[' => {
                    if let Some((body, after)) = class_body(rest) {
                        atoms.push(class(body));
                        rest = after;
                    } else {
                        atoms.push(Atom::Char('['));
                    }
                }
                _ => atoms.push(Atom::Char(c)),
            }
        }
        runs.push(Run::new(atoms));
        Self { runs }
    }

    pub(super) fn is_match(&self, text: &str) -> bool {
        let [prefix, middle @ .., suffix] = self.runs.as_slice() else {
            // With no star the only run must consume the entire name.
            return self.runs[0].strip_prefix(text).is_some_and(str::is_empty);
        };
        let Some(rest) = prefix.strip_prefix(text) else {
            return false;
        };
        let Some(mut rest) = suffix.strip_suffix(rest) else {
            return false;
        };
        // Every middle run has a star on both sides. Its earliest match
        // leaves the most room for the remaining runs, so no retry is needed.
        for run in middle {
            let Some(after) = run.find_in(rest) else {
                return false;
            };
            rest = after;
        }
        true
    }
}

/// Literal runs can be compared as strings. Other runs match one atom
/// per character, regardless of the number of bytes in that character.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Run {
    Literal(String),
    Atoms(Vec<Atom>),
}

impl Run {
    fn new(atoms: Vec<Atom>) -> Self {
        let literal = atoms.iter().map(|atom| match atom {
            Atom::Char(c) => Some(*c),
            Atom::Any | Atom::Never | Atom::Class { .. } => None,
        });
        match literal.collect() {
            Some(text) => Self::Literal(text),
            None => Self::Atoms(atoms),
        }
    }

    fn strip_prefix<'a>(&self, text: &'a str) -> Option<&'a str> {
        match self {
            Self::Literal(prefix) => text.strip_prefix(prefix.as_str()),
            Self::Atoms(atoms) => {
                let mut chars = text.chars();
                for atom in atoms {
                    if !atom.matches(chars.next()?) {
                        return None;
                    }
                }
                Some(chars.as_str())
            }
        }
    }

    fn strip_suffix<'a>(&self, text: &'a str) -> Option<&'a str> {
        match self {
            Self::Literal(suffix) => text.strip_suffix(suffix.as_str()),
            Self::Atoms(atoms) => {
                let mut chars = text.chars();
                for atom in atoms.iter().rev() {
                    if !atom.matches(chars.next_back()?) {
                        return None;
                    }
                }
                Some(chars.as_str())
            }
        }
    }

    /// Returns the text after the first occurrence of this run.
    fn find_in<'a>(&self, text: &'a str) -> Option<&'a str> {
        match self {
            Self::Literal(literal) => text.split_once(literal.as_str()).map(|(_, rest)| rest),
            Self::Atoms(_) => text
                .char_indices()
                .find_map(|(at, _)| self.strip_prefix(&text[at..])),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Atom {
    Any,
    Char(char),
    /// A class emptied by reversed ranges.
    Never,
    Class {
        negated: bool,
        members: Vec<Member>,
    },
}

impl Atom {
    fn matches(&self, c: char) -> bool {
        match self {
            Self::Any => true,
            Self::Char(held) => c == *held,
            Self::Never => false,
            Self::Class { negated, members } => {
                let member = members.iter().any(|member| match *member {
                    Member::Char(held) => c == held,
                    Member::Range(first, last) => (first..=last).contains(&c),
                });
                member != *negated
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    Char(char),
    Range(char, char),
}

/// The first `]` after the opening bracket and optional `!` is a member.
/// Without a closing bracket the opening `[` is literal.
fn class_body(text: &str) -> Option<(&str, &str)> {
    let mut start = usize::from(text.starts_with('!'));
    if text[start..].starts_with(']') {
        start += 1;
    }
    let end = start + text[start..].find(']')?;
    Some((&text[..end], &text[end + 1..]))
}

/// Parses nonoverlapping ranges. A hyphen without both endpoints is
/// literal. A reversed range contributes no members.
fn class(body: &str) -> Atom {
    let mut chars = body.chars().peekable();
    let mut negated = chars.next_if_eq(&'!').is_some();
    let mut members = Vec::new();
    while let Some(first) = chars.next() {
        if chars.next_if_eq(&'-').is_none() {
            members.push(Member::Char(first));
            continue;
        }
        let Some(last) = chars.next() else {
            members.extend([Member::Char(first), Member::Char('-')]);
            break;
        };
        if first <= last {
            members.push(Member::Range(first, last));
        }
    }
    // Python's fnmatch translation tests for negation after dropping
    // reversed ranges. In `[b-a!-z]`, the exposed `!` negates the class
    // and leaves the hyphen without a left endpoint.
    if !negated {
        match members.first().copied() {
            Some(Member::Char('!')) => {
                members.remove(0);
                negated = true;
            }
            Some(Member::Range('!', last)) => {
                members[0] = Member::Char('-');
                members.insert(1, Member::Char(last));
                negated = true;
            }
            _ => {}
        }
    }
    if members.is_empty() {
        return if negated { Atom::Any } else { Atom::Never };
    }
    Atom::Class { negated, members }
}
