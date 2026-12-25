//! Python's `difflib` over whole lines, including whitespace.
//!
//! Repeated lines can make matching take time proportional to the product
//! of the two sequence lengths.

use std::collections::HashMap;
use std::mem;
use std::ops::Range;

/// Python's default number of context lines on either side of a change.
const CONTEXT: usize = 3;

/// `SequenceMatcher` applies its popular-line heuristic from this length on.
const AUTOJUNK_LENGTH: usize = 200;

/// Python's `difflib.SequenceMatcher(None, a, b)` with `autojunk` enabled.
///
/// In a long enough second sequence, a line is popular if its repetitions
/// after the first account for more than one percent of the sequence.
/// Popular lines can extend a match but are left out of the search index.
#[derive(Debug)]
pub struct SequenceMatcher<'s> {
    a: &'s [&'s str],
    b: &'s [&'s str],
    /// Positions of each indexed line in `b`, in ascending order.
    positions: HashMap<&'s str, Vec<usize>>,
}

/// A contiguous block shared by the two sequences.
///
/// Blocks sort by `a`, then `b`, then `size`, like Python's `difflib.Match`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    /// The position of the block in the first sequence.
    pub a: usize,
    /// The position of the block in the second sequence.
    pub b: usize,
    /// The number of lines in the block.
    pub size: usize,
}

impl Match {
    fn end_a(self) -> usize {
        self.a + self.size
    }

    fn end_b(self) -> usize {
        self.b + self.size
    }
}

impl<'s> SequenceMatcher<'s> {
    /// Builds the index of `b` for comparison with `a`.
    pub fn new(a: &'s [&'s str], b: &'s [&'s str]) -> Self {
        let mut positions: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, &line) in b.iter().enumerate() {
            positions.entry(line).or_default().push(index);
        }
        if b.len() >= AUTOJUNK_LENGTH {
            let max_occurrences = 1 + b.len() / 100;
            positions.retain(|_, indices| indices.len() <= max_occurrences);
        }
        Self { a, b, positions }
    }

    /// Returns matching blocks in order, followed by an empty block at the
    /// end of both sequences.
    ///
    /// Each longest match splits the remaining search into two independent
    /// ranges. Extending the match at both ends leaves no adjacent blocks
    /// to merge.
    pub fn get_matching_blocks(&self) -> Vec<Match> {
        let mut pending = vec![(0..self.a.len(), 0..self.b.len())];
        let mut blocks = Vec::new();
        while let Some((a, b)) = pending.pop() {
            let block = self.longest_match(&a, &b);
            if block.size == 0 {
                continue;
            }
            blocks.push(block);
            if a.start < block.a && b.start < block.b {
                pending.push((a.start..block.a, b.start..block.b));
            }
            if block.end_a() < a.end && block.end_b() < b.end {
                pending.push((block.end_a()..a.end, block.end_b()..b.end));
            }
        }
        blocks.sort_unstable();
        blocks.push(Match {
            a: self.a.len(),
            b: self.b.len(),
            size: 0,
        });
        blocks
    }

    /// Ties favor the earliest start in `a`, then the earliest in `b`.
    fn longest_match(&self, a: &Range<usize>, b: &Range<usize>) -> Match {
        let mut best = Match {
            a: a.start,
            b: b.start,
            size: 0,
        };
        // Each row maps the exclusive end in `b` to the length of a run
        // ending there. A match at `j` extends the previous row's run to `j + 1`.
        let mut previous = HashMap::new();
        let mut current = HashMap::new();
        for i in a.clone() {
            for &j in self.positions.get(self.a[i]).into_iter().flatten() {
                if j < b.start {
                    continue;
                }
                if j >= b.end {
                    break;
                }
                let size = previous.get(&j).copied().unwrap_or(0) + 1;
                current.insert(j + 1, size);
                if size > best.size {
                    best = Match {
                        a: i + 1 - size,
                        b: j + 1 - size,
                        size,
                    };
                }
            }
            mem::swap(&mut previous, &mut current);
            current.clear();
        }

        // Extend over popular lines too. An empty match at the start can
        // grow into a shared prefix even when no line was indexed.
        while best.a > a.start && best.b > b.start && self.a[best.a - 1] == self.b[best.b - 1] {
            best.a -= 1;
            best.b -= 1;
            best.size += 1;
        }
        while best.end_a() < a.end
            && best.end_b() < b.end
            && self.a[best.end_a()] == self.b[best.end_b()]
        {
            best.size += 1;
        }
        best
    }

    /// The empty final block also closes any trailing change.
    fn changes(&self) -> Vec<Change> {
        let mut changes = Vec::new();
        let (mut old, mut new) = (0, 0);
        for block in self.get_matching_blocks() {
            if old < block.a || new < block.b {
                changes.push(Change {
                    a: old..block.a,
                    b: new..block.b,
                });
            }
            old = block.end_a();
            new = block.end_b();
        }
        changes
    }
}

/// A gap between matches. An empty side represents an insertion or deletion.
struct Change {
    a: Range<usize>,
    b: Range<usize>,
}

/// Returns the lines of `difflib.unified_diff(a, b, lineterm='')`.
///
/// A nonempty diff starts with `--- ` and `+++ `, with no filenames. Each hunk
/// carries a range header and up to three lines of context on either side.
pub fn unified_diff(a: &[&str], b: &[&str]) -> Vec<String> {
    let changes = SequenceMatcher::new(a, b).changes();
    if changes.is_empty() {
        return Vec::new();
    }

    let mut lines = vec!["--- ".to_owned(), "+++ ".to_owned()];
    // Intervening lines are identical on both sides. Changes belong to
    // the same hunk when their context overlaps or touches.
    for hunk in changes.chunk_by(|left, right| right.a.start - left.a.end <= 2 * CONTEXT) {
        let first = &hunk[0];
        let last = &hunk[hunk.len() - 1];
        let old = with_context(first.a.start, last.a.end, a.len());
        let new = with_context(first.b.start, last.b.end, b.len());
        lines.push(format!(
            "@@ -{} +{} @@",
            format_range(&old),
            format_range(&new)
        ));

        let mut cursor = old.start;
        for change in hunk {
            lines.extend(
                a[cursor..change.a.start]
                    .iter()
                    .map(|line| format!(" {line}")),
            );
            lines.extend(a[change.a.clone()].iter().map(|line| format!("-{line}")));
            lines.extend(b[change.b.clone()].iter().map(|line| format!("+{line}")));
            cursor = change.a.end;
        }
        lines.extend(a[cursor..old.end].iter().map(|line| format!(" {line}")));
    }
    lines
}

fn with_context(start: usize, end: usize, len: usize) -> Range<usize> {
    start.saturating_sub(CONTEXT)..len.min(end + CONTEXT)
}

/// Line numbers start at one. An empty range names the preceding line.
fn format_range(range: &Range<usize>) -> String {
    match range.len() {
        0 => format!("{},0", range.start),
        1 => (range.start + 1).to_string(),
        len => format!("{},{len}", range.start + 1),
    }
}
