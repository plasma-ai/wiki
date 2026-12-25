//! The pattern syntax tree shared by parsing, translation and engine selection.

/// Python's `getwidth` caps the minimum and maximum match lengths at `MAXWIDTH`.
const MAX_WIDTH: u128 = 1 << 64;

/// A parsed pattern with its capture numbering and match constraints.
#[derive(Debug)]
pub(super) struct Tree {
    pub(super) root: Node,
    /// How many capturing groups the pattern has.
    pub(super) groups: usize,
    /// Each group name with the number of its group, in the order of the
    /// pattern.
    pub(super) names: Vec<(String, usize)>,
    /// The fewest and the most code points a match holds.
    pub(super) width: Width,
    pub(super) uses: Uses,
}

/// Pattern features that determine which engines and filters can run it.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Uses {
    /// A lookahead or a look-behind.
    pub(super) lookaround: bool,
    /// A backreference.
    pub(super) backreference: bool,
    /// Number of `\b` and `\B` assertions.
    pub(super) boundaries: usize,
    /// A `$` outside the multiline flag.
    pub(super) dollar: bool,
}

impl Uses {
    pub(super) fn requires_backtracking(self) -> bool {
        self.lookaround || self.backreference
    }
}

/// Pattern syntax with the flags in scope at each node already resolved.
#[derive(Debug)]
pub(super) enum Node {
    /// One code point, or under `negated` any other. A surrogate is a code
    /// point no text holds.
    Literal {
        code: u32,
        negated: bool,
        ignore_case: bool,
    },
    /// The dot.
    Any {
        dot_all: bool,
    },
    Class(Class),
    At(At),
    /// A capturing group. Groups are numbered in the order they open.
    Group(Box<Node>),
    Concat(Vec<Node>),
    Branch(Vec<Node>),
    Repeat {
        min: u32,
        /// `None` for no upper bound.
        max: Option<u32>,
        lazy: bool,
        node: Box<Node>,
    },
    Look {
        behind: bool,
        negated: bool,
        node: Box<Node>,
    },
    Backreference(usize),
    /// What never matches: a negative lookaround of nothing.
    Failure,
}

/// A character class.
#[derive(Debug)]
pub(super) struct Class {
    pub(super) negated: bool,
    pub(super) members: Vec<Member>,
    pub(super) ignore_case: bool,
}

/// One member of a character class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Member {
    Literal(u32),
    Range(u32, u32),
    Category(Category),
}

/// A class escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Category {
    Digit,
    NotDigit,
    Space,
    NotSpace,
    Word,
    NotWord,
}

/// A zero-width assertion with the multiline flag resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum At {
    /// `\A`, and `^` outside the multiline flag.
    StartOfText,
    /// `^` under the multiline flag.
    StartOfLine,
    /// `$` outside the multiline flag: the end of the text, or before a
    /// newline that ends it.
    Dollar,
    /// `$` under the multiline flag.
    EndOfLine,
    /// `\z` and `\Z`.
    EndOfText,
    /// `\b`.
    Boundary,
    /// `\B`.
    NotBoundary,
}

/// Minimum and maximum match lengths in code points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Width {
    pub(super) lo: u128,
    pub(super) hi: u128,
}

impl Width {
    pub(super) const ZERO: Self = Self { lo: 0, hi: 0 };
    pub(super) const ONE: Self = Self { lo: 1, hi: 1 };

    pub(super) fn plus(self, other: Self) -> Self {
        Self {
            lo: self.lo.saturating_add(other.lo).min(MAX_WIDTH),
            hi: self.hi.saturating_add(other.hi).min(MAX_WIDTH),
        }
    }

    pub(super) fn either(self, other: Self) -> Self {
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }

    pub(super) fn repeated(self, min: u32, max: Option<u32>) -> Self {
        let hi = match max {
            None if self.hi > 0 => MAX_WIDTH,
            None => 0,
            Some(max) => self.hi.saturating_mul(u128::from(max)),
        };
        Self {
            lo: self.lo.saturating_mul(u128::from(min)),
            hi,
        }
    }
}

/// Shares expensive Unicode boundaries across literal alternatives.
/// [`Uses::boundaries`] keeps the original count for the size check.
/// Merging more complex arms could push counted repeats past the engine's
/// size limit.
pub(super) fn branch(mut arms: Vec<Node>) -> Node {
    let boundaries = |arm: &Node| {
        let Node::Concat(items) = arm else {
            return None;
        };
        let (start, items) = match items.as_slice() {
            [Node::At(at @ (At::Boundary | At::NotBoundary)), rest @ ..] => (Some(*at), rest),
            items => (None, items),
        };
        let (end, word) = match items {
            [rest @ .., Node::At(at @ (At::Boundary | At::NotBoundary))] => (Some(*at), rest),
            items => (None, items),
        };
        if start.is_none() && end.is_none() || word.is_empty() {
            return None;
        }
        word.iter()
            .all(|node| matches!(node, Node::Literal { negated: false, .. }))
            .then_some((start, end))
    };
    let Some((start, end)) = boundaries(&arms[0]) else {
        return Node::Branch(arms);
    };
    if arms[1..]
        .iter()
        .any(|arm| boundaries(arm) != Some((start, end)))
    {
        return Node::Branch(arms);
    }
    for arm in &mut arms {
        if let Node::Concat(items) = arm {
            if start.is_some() {
                items.remove(0);
            }
            if end.is_some() {
                items.pop();
            }
        }
    }
    let mut nodes = Vec::with_capacity(3);
    nodes.extend(start.map(Node::At));
    nodes.push(Node::Branch(arms));
    nodes.extend(end.map(Node::At));
    Node::Concat(nodes)
}
