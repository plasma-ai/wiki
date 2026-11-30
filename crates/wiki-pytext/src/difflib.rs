//! Python's `difflib` over lines: the `SequenceMatcher` that `unified_diff`
//! runs, with no junk function and with its rule for popular lines, and the
//! unified diff it writes.
//!
//! A sequence is a slice of lines, compared whole: two lines that differ in
//! white space alone are two lines. The time a diff takes grows with the
//! product of the two lengths where the lines repeat, as Python's does.

use std::collections::HashMap;
use std::mem;
use std::ops::Range;

/// The lines of context [`unified_diff`] writes around each change, its
/// default `n`.
const CONTEXT: usize = 3;

/// The length from which a sequence drops its popular lines from the index
/// of the second sequence.
const AUTOJUNK_LENGTH: usize = 200;

/// Python's `difflib.SequenceMatcher(None, a, b)` over two sequences of
/// lines: no line is junk, and `autojunk` is on.
///
/// The second sequence is indexed once: each line maps to the positions it
/// holds in `b`. Where `b` holds 200 lines or more, a line that fills more
/// than one percent of it, that is more than `len(b) // 100 + 1` positions,
/// is popular and left out of the index, so no match starts on it. A popular
/// line is not junk: a match found elsewhere still grows over it.
#[derive(Debug)]
pub struct SequenceMatcher<'s> {
    /// The first sequence.
    a: &'s [&'s str],
    /// The second sequence.
    b: &'s [&'s str],
    /// The positions of each line of `b` that is not popular, in order.
    b2j: HashMap<&'s str, Vec<usize>>,
}

/// A block of lines two sequences share, as Python's `difflib.Match` holds
/// it: `size` lines from `a` in the first and from `b` in the second.
///
/// Blocks order by `a`, then `b`, then `size`, as Python's tuples do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    /// The position of the block in the first sequence.
    pub a: usize,
    /// The position of the block in the second sequence.
    pub b: usize,
    /// The number of lines in the block.
    pub size: usize,
}

/// One step that turns the first sequence into the second, as
/// `SequenceMatcher.get_opcodes` gives it: the lines `a` of the first
/// sequence and `b` of the second, which `tag` says what to do with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opcode {
    /// What the step does.
    pub tag: Tag,
    /// The lines of the first sequence, Python's `i1:i2`.
    pub a: Range<usize>,
    /// The lines of the second sequence, Python's `j1:j2`.
    pub b: Range<usize>,
}

/// What an [`Opcode`] does, by the tag Python gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    /// The lines of the first sequence are replaced by those of the second.
    Replace,
    /// The lines of the first sequence are deleted; the second's are empty.
    Delete,
    /// The lines of the second sequence are inserted; the first's are
    /// empty.
    Insert,
    /// The lines of the two sequences are equal.
    Equal,
}

impl<'s> SequenceMatcher<'s> {
    /// Returns the matcher of `a` and `b`, with the index of `b` built.
    pub fn new(a: &'s [&'s str], b: &'s [&'s str]) -> Self {
        let mut b2j: HashMap<&str, Vec<usize>> = HashMap::new();
        for (j, &line) in b.iter().enumerate() {
            b2j.entry(line).or_default().push(j);
        }
        if b.len() >= AUTOJUNK_LENGTH {
            let ntest = b.len() / 100 + 1;
            b2j.retain(|_, indices| indices.len() <= ntest);
        }
        Self { a, b, b2j }
    }

    /// Returns the longest block that the lines `a` of the first sequence and
    /// the lines `b` of the second share, as `find_longest_match` finds it,
    /// or an empty block at the start of both where they share no line. Both
    /// ranges lie within their sequences.
    ///
    /// Of two blocks as long, the one that starts first in `a` wins, and of
    /// those the one that starts first in `b`. The block is found from the
    /// index, so it starts on no popular line, and then grows at both ends
    /// over every line the two sequences share there, popular or not. With
    /// no junk function Python's two further loops, which grow a block over
    /// junk, never run.
    pub fn find_longest_match(&self, a: Range<usize>, b: Range<usize>) -> Match {
        let (alo, ahi, blo, bhi) = (a.start, a.end, b.start, b.end);
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0);
        // The length of the run that ends at each position of `b`, for the
        // line before and for this line of `a`.
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        let mut newj2len: HashMap<usize, usize> = HashMap::new();
        for i in alo..ahi {
            for &j in self.b2j.get(self.a[i]).map_or(&[][..], Vec::as_slice) {
                if j < blo {
                    continue;
                }
                if j >= bhi {
                    break;
                }
                let k = j
                    .checked_sub(1)
                    .and_then(|before| j2len.get(&before))
                    .map_or(1, |run| run + 1);
                newj2len.insert(j, k);
                if k > bestsize {
                    (besti, bestj, bestsize) = (i + 1 - k, j + 1 - k, k);
                }
            }
            mem::swap(&mut j2len, &mut newj2len);
            newj2len.clear();
        }
        while (besti > alo) && (bestj > blo) && (self.a[besti - 1] == self.b[bestj - 1]) {
            (besti, bestj, bestsize) = (besti - 1, bestj - 1, bestsize + 1);
        }
        while (besti + bestsize < ahi)
            && (bestj + bestsize < bhi)
            && (self.a[besti + bestsize] == self.b[bestj + bestsize])
        {
            bestsize += 1;
        }
        Match {
            a: besti,
            b: bestj,
            size: bestsize,
        }
    }

    /// Returns the blocks the two sequences share, as `get_matching_blocks`
    /// gives them: in order, adjacent blocks joined, and an empty block at
    /// the ends of both sequences last.
    ///
    /// Each block is the longest match of what lies between the blocks found
    /// before it, taken from a queue as Python takes it, from the back.
    pub fn get_matching_blocks(&self) -> Vec<Match> {
        let (la, lb) = (self.a.len(), self.b.len());
        let mut queue = vec![(0..la, 0..lb)];
        let mut matching_blocks = Vec::new();
        while let Some((a, b)) = queue.pop() {
            let (alo, ahi, blo, bhi) = (a.start, a.end, b.start, b.end);
            let x = self.find_longest_match(a, b);
            let (i, j, k) = (x.a, x.b, x.size);
            if k > 0 {
                matching_blocks.push(x);
                if (alo < i) && (blo < j) {
                    queue.push((alo..i, blo..j));
                }
                if (i + k < ahi) && (j + k < bhi) {
                    queue.push((i + k..ahi, j + k..bhi));
                }
            }
        }
        matching_blocks.sort_unstable();

        let mut joined = Match {
            a: 0,
            b: 0,
            size: 0,
        };
        let mut non_adjacent = Vec::with_capacity(matching_blocks.len() + 1);
        for block in matching_blocks {
            if (joined.a + joined.size == block.a) && (joined.b + joined.size == block.b) {
                joined.size += block.size;
            } else {
                if joined.size > 0 {
                    non_adjacent.push(joined);
                }
                joined = block;
            }
        }
        if joined.size > 0 {
            non_adjacent.push(joined);
        }
        non_adjacent.push(Match {
            a: la,
            b: lb,
            size: 0,
        });
        non_adjacent
    }

    /// Returns the steps that turn the first sequence into the second, as
    /// `get_opcodes` gives them: between two shared blocks a replacement, a
    /// deletion or an insertion, and each shared block an equal step.
    pub fn get_opcodes(&self) -> Vec<Opcode> {
        let (mut i, mut j) = (0, 0);
        let mut answer = Vec::new();
        for Match { a: ai, b: bj, size } in self.get_matching_blocks() {
            let tag = if (i < ai) && (j < bj) {
                Some(Tag::Replace)
            } else if i < ai {
                Some(Tag::Delete)
            } else if j < bj {
                Some(Tag::Insert)
            } else {
                None
            };
            if let Some(tag) = tag {
                answer.push(Opcode {
                    tag,
                    a: i..ai,
                    b: j..bj,
                });
            }
            (i, j) = (ai + size, bj + size);
            if size > 0 {
                answer.push(Opcode {
                    tag: Tag::Equal,
                    a: ai..i,
                    b: bj..j,
                });
            }
        }
        answer
    }

    /// Returns the steps in groups with `n` lines of context, as
    /// `get_grouped_opcodes` gives them: each group is the steps of one hunk,
    /// with at most `n` equal lines at either end, and a run of more than
    /// `2 * n` equal lines ends one group and opens the next.
    ///
    /// Two equal sequences give no group, and two empty ones none either.
    pub fn get_grouped_opcodes(&self, n: usize) -> Vec<Vec<Opcode>> {
        let mut codes = self.get_opcodes();
        // Python's stand-in step for two empty sequences, a line past both
        // ends: it is the one equal step of its group, so no group holds it.
        if codes.is_empty() {
            codes.push(Opcode {
                tag: Tag::Equal,
                a: 0..1,
                b: 0..1,
            });
        }
        if let Some(first) = codes.first_mut().filter(|code| code.tag == Tag::Equal) {
            first.a.start = first.a.start.max(first.a.end.saturating_sub(n));
            first.b.start = first.b.start.max(first.b.end.saturating_sub(n));
        }
        if let Some(last) = codes.last_mut().filter(|code| code.tag == Tag::Equal) {
            last.a.end = last.a.end.min(last.a.start + n);
            last.b.end = last.b.end.min(last.b.start + n);
        }

        let nn = n + n;
        let mut groups = Vec::new();
        let mut group = Vec::new();
        for Opcode { tag, mut a, mut b } in codes {
            if (tag == Tag::Equal) && (a.len() > nn) {
                group.push(Opcode {
                    tag,
                    a: a.start..a.end.min(a.start + n),
                    b: b.start..b.end.min(b.start + n),
                });
                groups.push(mem::take(&mut group));
                a.start = a.start.max(a.end.saturating_sub(n));
                b.start = b.start.max(b.end.saturating_sub(n));
            }
            group.push(Opcode { tag, a, b });
        }
        if !group.is_empty() && !((group.len() == 1) && (group[0].tag == Tag::Equal)) {
            groups.push(group);
        }
        groups
    }
}

/// Returns the lines of the unified diff of `a` and `b`, as
/// `difflib.unified_diff(a, b, lineterm='')` writes them.
///
/// Where the sequences differ, the diff opens with the two header lines
/// `--- ` and `+++ `, which name no file. Each hunk then has its header,
/// `@@ -start,length +start,length @@` in the ranges of both sequences, and
/// its lines: an equal line after a space, a line of the first sequence
/// after `-` and one of the second after `+`, with three lines of context.
/// Where they do not differ, the diff holds no line.
pub fn unified_diff(a: &[&str], b: &[&str]) -> Vec<String> {
    let mut lines = Vec::new();
    for group in SequenceMatcher::new(a, b).get_grouped_opcodes(CONTEXT) {
        if lines.is_empty() {
            lines.push("--- ".to_owned());
            lines.push("+++ ".to_owned());
        }
        if let (Some(first), Some(last)) = (group.first(), group.last()) {
            let file1_range = format_range_unified(first.a.start, last.a.end);
            let file2_range = format_range_unified(first.b.start, last.b.end);
            lines.push(format!("@@ -{file1_range} +{file2_range} @@"));
        }
        for Opcode { tag, a: i, b: j } in group {
            if tag == Tag::Equal {
                lines.extend(a[i].iter().map(|line| format!(" {line}")));
                continue;
            }
            if matches!(tag, Tag::Replace | Tag::Delete) {
                lines.extend(a[i].iter().map(|line| format!("-{line}")));
            }
            if matches!(tag, Tag::Replace | Tag::Insert) {
                lines.extend(b[j].iter().map(|line| format!("+{line}")));
            }
        }
    }
    lines
}

/// Returns the range `start..stop` of a hunk header as `difflib` writes it:
/// the first line counted from 1 and the length, the length left out where
/// it is 1, and an empty range starting at the line before it.
fn format_range_unified(start: usize, stop: usize) -> String {
    let mut beginning = start + 1;
    let length = stop - start;
    if length == 1 {
        return beginning.to_string();
    }
    if length == 0 {
        beginning -= 1;
    }
    format!("{beginning},{length}")
}
