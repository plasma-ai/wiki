//! What a strict YAML reader makes of a frontmatter block.
//!
//! v1 composes a block with PyYAML's C loader and reads the node graph itself:
//! [`Block::compose`] ports that reading, `_compose_block`, step for step, over
//! the graph the `compose` module builds.

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_yaml::EventKind;
use wiki_yaml::Mark;
use wiki_yaml::Reader;
use wiki_yaml::ScalarStyle;
use wiki_yaml::TagText;

use crate::frontmatter::compose;
use crate::frontmatter::compose::ComposeError;
use crate::frontmatter::compose::Content;
use crate::frontmatter::compose::Graph;
use crate::frontmatter::resolve::ScalarTag;
use crate::patterns;

/// The deepest level a collection of a block is read at, as [`nested_too_deep`]
/// counts the levels: the collection the body is, which holds the fields, is
/// level 0. The loader v1 reads with composes a collection by a call for each
/// level, so the tool refuses a block that nests deeper before its composer
/// reads it.
const MAX_NESTING: usize = 100;

/// The characters one of which opens every collection: a flow bracket, the
/// `-` of a sequence item, and the `?` or the `:` of a key.
const NESTING_CHARS: [char; 5] = ['[', '{', '-', '?', ':'];

/// The line that opens a block and closes it.
const FENCE: &str = "---";

/// The mark that may open a text to state its encoding.
const BYTE_ORDER_MARK: &str = "\u{feff}";

/// How the context of a parser error opens where the problem is found past
/// the construct at fault, in libyaml's words: a simple key that never meets
/// its colon, and a flow collection that never closes.
const OPENED_CONTEXTS: [&str; 2] = ["while scanning a simple key", "while parsing a flow"];

/// How the problem of a colon opens that the parser meets where no mapping
/// value can stand, in libyaml's words.
const MAPPING_VALUES_PROBLEM: &str = "mapping values are not allowed";

/// How the problem of a backslash escape opens that a double-quoted scalar
/// cannot decode, in libyaml's words, its spelling included.
const ESCAPE_PROBLEMS: [&str; 3] = [
    "found unknown escape character",
    "did not find expected hexdecimal number",
    "found invalid Unicode character escape code",
];

/// The word libyaml misspells in the problem of a `\x` or `\u` escape that
/// lacks its digits, and the word a finding prints for it.
const MISSPELT_WORD: &str = "hexdecimal";
const SPELT_WORD: &str = "hexadecimal";

/// What opens a line that continues no plain scalar: a comment, a sequence
/// item, and the markers of a document.
const SCALAR_BREAKS: [&str; 4] = ["#", "-", "---", "..."];

/// How many times [`Block::compose`] has run in this process.
static COMPOSES: AtomicU64 = AtomicU64::new(0);

/// A frontmatter block as a strict YAML reader composes it.
///
/// The node graph is composed and never constructed, so a value is the text
/// of its scalar: a stamp is no date, and a title that looks like a number is
/// no number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// What the body between the fences is.
    pub kind: BlockKind,
    /// The top-level fields of a mapping, in document order. A key that the
    /// block repeats is listed once, with the value of its first occurrence.
    pub fields: Vec<Field>,
    /// The findings a strict reader raises on the block, in line order.
    pub issues: Vec<BlockIssue>,
    /// The key lines a byte-level writer can address, in the order of the
    /// pairs, which is line order in a block that composes a mapping. The
    /// list is empty unless the root is a block mapping whose keys each open
    /// a line of their own at column 0; a key that is an alias of the root
    /// names the root's line.
    pub keys: Vec<KeyLine>,
    /// Whether the block reaches a node twice, through an alias. An alias
    /// follows its anchor, so the lines of such a block keep their order.
    pub aliased: bool,
}

impl Block {
    /// Composes the text of a frontmatter block.
    ///
    /// Only the body between the fences reaches the reader: the fences are
    /// the page format's own, and to YAML they would mark documents. A text
    /// with no fence is read whole. The engine composes a block through
    /// [`Frontmatter::block`](crate::Frontmatter::block), which keeps what
    /// this returns with the text.
    pub fn compose(frontmatter: &str) -> Self {
        COMPOSES.fetch_add(1, Ordering::Relaxed);
        // The body between the fences.
        let lines: Vec<&str> = frontmatter.split('\n').collect();
        let mut lines = lines.as_slice();
        let mut offset = 0;
        if let Some((first, rest)) = lines.split_first()
            && text::strip(text::lstrip_chars(first, BYTE_ORDER_MARK)) == FENCE
        {
            lines = rest;
            offset = 1;
        }
        if let Some((last, rest)) = lines.split_last()
            && text::rstrip(last) == FENCE
        {
            lines = rest;
        }
        // A byte order mark that opens a line is no part of the body the
        // reader is given.
        let mut joined = lines.join("\n");
        joined.push('\n');
        let body = patterns::LINE_BOM.sub_with(&joined, |_| "");
        // Nesting past the bound is refused on the line that passes it.
        if let Some(deep) = nested_too_deep(&body) {
            let reason = format!("collections nested deeper than {MAX_NESTING} levels");
            return Self::unread(
                BlockKind::Invalid,
                vec![BlockIssue {
                    line: deep + offset + 1,
                    reason,
                    cause: IssueCause::Parse,
                }],
            );
        }
        let graph = match compose::compose(&body) {
            Err(error) => {
                let issue = parse_issue(&error, &body, offset);
                return Self::unread(BlockKind::Invalid, vec![issue]);
            }
            Ok(None) => return Self::unread(BlockKind::Empty, Vec::new()),
            Ok(Some(graph)) => graph,
        };
        let Content::Mapping { pairs, flow } = &graph.node(graph.root()).content else {
            let issue = BlockIssue {
                line: 1,
                reason: "frontmatter is not a mapping".to_owned(),
                cause: IssueCause::NonMapping,
            };
            return Self::unread(BlockKind::NonMapping, vec![issue]);
        };
        // The pairs in order: the first occurrence of a key wins, and a
        // repeat or a key that is no scalar is a finding.
        let lines = Lines::new(&body, offset);
        let mut kind = BlockKind::Mapping;
        let mut fields: Vec<Field> = Vec::new();
        let mut issues = Vec::new();
        let mut keys: Vec<KeyLine> = Vec::new();
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut addressable = !flow;
        let mut reached = graph.node_set();
        for &(key_id, value_id) in pairs {
            let key_node = graph.node(key_id);
            let value_node = graph.node(value_id);
            let key = match &key_node.content {
                Content::Scalar { value, .. } => Some(value.as_str()),
                Content::Sequence(_) | Content::Mapping { .. } => None,
            };
            // An alias key is the anchored node reached again. Its own place
            // is not the composer's to give, so no writer can address the
            // block, and the mark of the value names the line.
            if reached.contains(key_id) {
                let alias_line = lines.file_line(value_node.start);
                let anchor_line = lines.file_line(key_node.start);
                let key = repr::py_repr(key.unwrap_or(""));
                issues.push(BlockIssue {
                    line: alias_line,
                    reason: format!("key {key} is an alias of the node at line {anchor_line}"),
                    cause: IssueCause::DuplicateKey,
                });
                addressable = false;
                continue;
            }
            // Every node of the pair may be aliased later.
            let mut subtree = vec![key_id, value_id];
            while let Some(id) = subtree.pop() {
                if !reached.insert(id) {
                    continue;
                }
                match &graph.node(id).content {
                    Content::Scalar { .. } => {}
                    Content::Sequence(items) => subtree.extend(items),
                    Content::Mapping { pairs, .. } => {
                        subtree.extend(pairs.iter().flat_map(|&(key, value)| [key, value]));
                    }
                }
            }
            // A merge key folds another mapping in, and two keys on one line
            // share it: neither leaves a key line of its own to address.
            let line = lines.block_line(key_node.start);
            let file_line = line + 1;
            let merge_key = matches!(
                &key_node.content,
                Content::Scalar { tag, .. } if tag.as_str() == ScalarTag::Merge.as_str()
            );
            let shared_line = keys.last().is_some_and(|last| last.line == line);
            if merge_key || shared_line || key_node.start.column != 0 {
                addressable = false;
            }
            keys.push(KeyLine {
                key: key.map(str::to_owned),
                line,
            });
            let Some(key) = key else {
                issues.push(BlockIssue {
                    line: file_line,
                    reason: "a key is not a scalar".to_owned(),
                    cause: IssueCause::NonScalarKey,
                });
                kind = BlockKind::Invalid;
                continue;
            };
            if let Some(first) = seen.get(key) {
                let key = repr::py_repr(key);
                issues.push(BlockIssue {
                    line: file_line,
                    reason: format!("duplicate key {key} (first at line {first})"),
                    cause: IssueCause::DuplicateKey,
                });
                continue;
            }
            seen.insert(key, file_line);
            let value = match &value_node.content {
                Content::Scalar { value, style, tag } => FieldValue::Scalar(Scalar {
                    text: value.clone(),
                    style: *style,
                    tag: tag.as_str().to_owned(),
                }),
                Content::Sequence(_) | Content::Mapping { .. } => FieldValue::Collection,
            };
            fields.push(Field {
                key: key.to_owned(),
                value,
            });
        }
        let aliased = nested_findings(&graph, &lines, &mut issues);
        issues.sort_by_key(|issue| issue.line);
        Self {
            kind,
            fields,
            issues,
            keys: if addressable { keys } else { Vec::new() },
            aliased,
        }
    }

    /// Returns how many times [`Block::compose`] has run in this process.
    ///
    /// A block is composed once for each distinct text, so the count shows a
    /// text that is composed again where a value should have been passed on.
    pub fn compose_count() -> u64 {
        COMPOSES.load(Ordering::Relaxed)
    }

    /// Returns the value of the field `key`, or `None` when the block has no
    /// such field.
    pub fn field(&self, key: &str) -> Option<&FieldValue> {
        self.fields
            .iter()
            .find(|field| field.key == key)
            .map(|field| &field.value)
    }

    /// Returns a block of `kind` that holds no field and no key line, with
    /// its `issues`.
    fn unread(kind: BlockKind, issues: Vec<BlockIssue>) -> Self {
        Self {
            kind,
            fields: Vec::new(),
            issues,
            keys: Vec::new(),
            aliased: false,
        }
    }
}

/// What the body of a frontmatter block is to a strict YAML reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// A mapping whose keys are all scalars.
    Mapping,
    /// A body with no content.
    Empty,
    /// Valid YAML that is not a mapping, such as a sentence or a list.
    NonMapping,
    /// A body the reader rejects, or a mapping with a key that is no scalar.
    Invalid,
}

/// One top-level field of a frontmatter block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// The key, as the reader resolves it.
    pub key: String,
    /// What the key holds.
    pub value: FieldValue,
}

/// What a top-level key of a frontmatter block holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    /// One scalar.
    Scalar(Scalar),
    /// A sequence or a mapping, which is read from its source lines and never
    /// resolved.
    Collection,
}

/// A scalar value of a frontmatter block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scalar {
    /// The text the reader resolves: a plain scalar folded across its lines,
    /// a quoted one decoded, a block scalar with its final line breaks.
    pub text: String,
    /// How the block spells the scalar.
    pub style: ScalarStyle,
    /// The tag the scalar resolves to, in YAML's spelling, such as
    /// `tag:yaml.org,2002:str`. It is text, not [`ScalarTag`]: a tag a block
    /// states is any text, and v1 reads the tag by its text.
    pub tag: String,
}

/// One finding a strict YAML reader raises on a frontmatter block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockIssue {
    /// The line of the file the finding is on, counted from 1. The block
    /// opens the file, so its first fence is line 1.
    pub line: usize,
    /// The reader's problem, or the description of a finding the reader does
    /// not word.
    pub reason: String,
    /// What kind of finding it is.
    pub cause: IssueCause,
}

/// The kind of a finding on a frontmatter block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueCause {
    /// The reader rejects the body.
    Parse,
    /// A double-quoted scalar holds a backslash escape that decodes to
    /// nothing.
    Escape,
    /// The body is valid YAML and no mapping.
    NonMapping,
    /// A key is a sequence or a mapping.
    NonScalarKey,
    /// A mapping names a key twice.
    DuplicateKey,
}

/// One top-level key of a frontmatter block, with the line that opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyLine {
    /// The key, as the reader resolves it, or `None` for a key that is a
    /// sequence or a mapping.
    pub key: Option<String>,
    /// The block line the key opens: a line of the block, counted from 0 at
    /// its first fence, and no line of the file.
    pub line: usize,
}

/// The lines of the body of a block, by which a mark of the reader is
/// placed.
#[derive(Debug)]
struct Lines<'b> {
    body: &'b str,
    /// Where each line of the body starts.
    starts: Vec<usize>,
    /// How many lines of the block come before the body: its opening fence.
    offset: usize,
}

impl<'b> Lines<'b> {
    /// Finds the lines of `body`, which `offset` lines of its block come
    /// before.
    fn new(body: &'b str, offset: usize) -> Self {
        let breaks = body.match_indices('\n').map(|(at, _)| at + 1);
        Self {
            body,
            starts: [0].into_iter().chain(breaks).collect(),
            offset,
        }
    }

    /// Returns the block line `mark` is on: a line of the block, counted
    /// from 0 at its first line.
    fn block_line(&self, mark: Mark) -> usize {
        // The line of a mark is counted from its place and never read from
        // the mark: the reader also breaks a line at U+0085, U+2028 and
        // U+2029, which break no line of a file.
        let place = place(self.body, mark);
        let through = self.starts.partition_point(|&start| start <= place);
        through - 1 + self.offset
    }

    /// Returns the line of the file `mark` is on, counted from 1.
    fn file_line(&self, mark: Mark) -> usize {
        self.block_line(mark) + 1
    }
}

/// Returns the body line where the collections of `body` nest deeper than
/// the bound of a block, or `None` where none does.
///
/// The reader counts the levels: it gives an event where each collection opens
/// and where it closes, so the count is the depth the composer would build,
/// whatever spells the collections. The line is the one the collection past the
/// bound starts on, at its anchor or its tag where it states one. The count
/// ends where v1's does: at a text the reader rejects before the bound, which
/// is the composer's to report, and at a tag that is no UTF-8. It goes on past
/// a tag directive whose prefix is no UTF-8, which the composer reads the
/// block behind.
pub fn nested_too_deep(body: &str) -> Option<usize> {
    // Each collection opens at a character of its own, so a body with no
    // more of them than the root and the bound nests no deeper.
    if body.matches(NESTING_CHARS).count() <= MAX_NESTING + 1 {
        return None;
    }
    let mut open: usize = 0;
    let mut boundary = false;
    for event in Reader::new(body) {
        let event = event.ok()?;
        if !decodes(&event.kind) {
            // NOTE: v1's loader fails to make only the event whose text is no
            // UTF-8, and its parser is past it. After the stream's start or a
            // document's end that event opens a document, whose directives the
            // composer never decodes, so the count goes on. Any other is a
            // node whose tag the composer fails on before it nests further.
            if boundary {
                boundary = false;
                continue;
            }
            return None;
        }
        boundary = matches!(
            event.kind,
            EventKind::StreamStart | EventKind::DocumentEnd { .. }
        );
        match event.kind {
            EventKind::SequenceStart { .. } | EventKind::MappingStart { .. } => {
                open += 1;
                // The root is level 0, so the collections open at the bound
                // are one more than it.
                if open > MAX_NESTING + 1 {
                    return Some(newlines(&body[..place(body, event.start)]));
                }
            }
            EventKind::SequenceEnd | EventKind::MappingEnd => open -= 1,
            EventKind::StreamStart
            | EventKind::StreamEnd
            | EventKind::DocumentStart { .. }
            | EventKind::DocumentEnd { .. }
            | EventKind::Alias { .. }
            | EventKind::Scalar { .. } => {}
        }
    }
    None
}

/// Returns whether the loader v1 reads with makes an event of `kind` where it
/// reads the events one by one: it decodes the tag of a node and the prefix of
/// each tag directive as it makes the event, and fails on one that is no UTF-8.
/// The parser has read the event all the same, so [`nested_too_deep`] decides
/// whether its count goes on past it.
fn decodes(kind: &EventKind) -> bool {
    let decoded = |text: &TagText| matches!(text, TagText::Text(_));
    match kind {
        EventKind::DocumentStart { tags, .. } => tags.iter().all(|tag| decoded(&tag.prefix)),
        EventKind::Scalar { tag, .. }
        | EventKind::SequenceStart { tag, .. }
        | EventKind::MappingStart { tag, .. } => tag.as_ref().is_none_or(decoded),
        EventKind::StreamStart
        | EventKind::StreamEnd
        | EventKind::DocumentEnd { .. }
        | EventKind::Alias { .. }
        | EventKind::SequenceEnd
        | EventKind::MappingEnd => true,
    }
}

/// Returns whether a line of a body can only be the inside of a plain
/// scalar: a blank line, or one that opens no key, item, comment or marker.
pub fn continues_a_scalar(line: &str) -> bool {
    if text::strip(line).is_empty() {
        return true;
    }
    if SCALAR_BREAKS
        .iter()
        .any(|opening| line.starts_with(opening))
    {
        return false;
    }
    patterns::KEYED_LINE.match_start(line).is_none()
}

/// Places and words the error of a body the loader composes nothing from,
/// as a finding on the lines of the file. `offset` is how many lines of the
/// block come before the body.
///
/// An error at the end of the body, or one found while a simple key or a
/// flow collection is open, points past the construct at fault, so its
/// context names the line. An error that names no place is on the line of
/// the first character YAML forbids, or else on the first line. A backslash
/// escape that a double-quoted scalar cannot decode is a finding of a cause
/// of its own, since the value is quoted already.
fn parse_issue(error: &ComposeError, body: &str, offset: usize) -> BlockIssue {
    let mut mark = error.problem_mark();
    let context = error.context();
    let content_end = text::rstrip_chars(body, "\n").len();
    if let (Some(problem_mark), Some((context, context_mark))) = (mark, context) {
        let past_end = place(body, problem_mark) >= content_end;
        let opened = OPENED_CONTEXTS
            .iter()
            .any(|opening| context.starts_with(opening));
        if past_end || opened {
            mark = Some(context_mark);
        }
    }
    let problem = error.problem();
    let line = if let Some(mark) = mark {
        // A mark still past the end names the last line that holds content;
        // one on a last line of white space stays on that line.
        let index = match place(body, mark) {
            index if index < content_end => index,
            _ => text::rstrip(body).len(),
        };
        let mut body_line = newlines(&body[..index]);
        // A colon the parser finds inside a plain scalar it is still reading
        // points at the line where the scalar started, a `key:value` slip
        // above, unless a key on the line of the error opened the scalar.
        if problem.starts_with(MAPPING_VALUES_PROBLEM) {
            let lines: Vec<&str> = body.split('\n').collect();
            let line_start = body[..index].rfind('\n').map_or(0, |at| at + 1);
            if patterns::KEYED_LINE
                .match_start(&body[line_start..index])
                .is_none()
            {
                let mut above = body_line;
                let mut first = body_line;
                while above > 0 && continues_a_scalar(lines[above - 1]) {
                    above -= 1;
                    if !text::strip(lines[above]).is_empty() {
                        first = above;
                    }
                }
                // A scalar under a key line is that key's value, so the
                // colon on the line of the error is the fault; one that
                // opens the body, or follows a comment or an item, is a
                // slip named on its first line.
                if above == 0 || patterns::KEYED_LINE.match_start(lines[above - 1]).is_none() {
                    body_line = first;
                }
            }
        }
        body_line + offset + 1
    } else if let Some(forbidden) = patterns::NON_PRINTABLE.search(body) {
        newlines(&body[..forbidden.start()]) + offset + 1
    } else {
        1
    };
    let reason = match (error, context) {
        // A problem worded as a fragment keeps the context it continues.
        (ComposeError::SecondDocument { .. }, Some((context, _))) => {
            format!("{context}, {problem}")
        }
        // A duplicate anchor is worded as its context and where the first
        // is.
        (ComposeError::DuplicateAnchor { .. }, Some((context, context_mark))) => {
            let first = newlines(&body[..place(body, context_mark)]) + offset + 1;
            let context_head = context.split(';').next().unwrap_or(context);
            format!("{context_head} (first at line {first})")
        }
        (
            ComposeError::Read(_)
            | ComposeError::UndefinedAlias { .. }
            | ComposeError::DuplicateAnchor { .. }
            | ComposeError::SecondDocument { .. }
            | ComposeError::Tag(_),
            _,
        ) => problem.to_string(),
    };
    let escape = ESCAPE_PROBLEMS
        .iter()
        .any(|opening| problem.starts_with(opening));
    BlockIssue {
        line,
        reason: reason.replace(MISSPELT_WORD, SPELT_WORD),
        cause: if escape {
            IssueCause::Escape
        } else {
            IssueCause::Parse
        },
    }
}

/// Collects the findings below the top level of `graph` into `issues`, a
/// key that a nested mapping names twice, and returns whether the graph
/// reaches a node twice.
///
/// An alias composes as the anchored node reached a second time.
fn nested_findings(graph: &Graph, lines: &Lines<'_>, issues: &mut Vec<BlockIssue>) -> bool {
    let mut visited = graph.node_set();
    let mut pending = vec![graph.root()];
    let mut aliased = false;
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            aliased = true;
            continue;
        }
        match &graph.node(id).content {
            Content::Scalar { .. } => {}
            Content::Sequence(items) => pending.extend(items),
            Content::Mapping { pairs, .. } => {
                let mut nested: HashSet<&str> = HashSet::new();
                for &(key_id, value_id) in pairs {
                    pending.extend([key_id, value_id]);
                    let key_node = graph.node(key_id);
                    let Content::Scalar { value: key, .. } = &key_node.content else {
                        continue;
                    };
                    if id != graph.root() && !nested.insert(key.as_str()) {
                        let key = repr::py_repr(key);
                        issues.push(BlockIssue {
                            line: lines.file_line(key_node.start),
                            reason: format!("duplicate key {key} in a nested mapping"),
                            cause: IssueCause::DuplicateKey,
                        });
                    }
                }
            }
        }
    }
    aliased
}

/// Returns where v1 reads `mark` in `body`, as a byte offset.
///
/// libyaml counts the index of a mark from the end of a byte order mark
/// that opens the text, and the tool reads the index as a position in the
/// whole body. So in a body that such a mark opens, which is one whose
/// first line opened with two, every mark is read one character early.
fn place(body: &str, mark: Mark) -> usize {
    if body.starts_with(BYTE_ORDER_MARK) {
        body[..mark.offset]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at)
    } else {
        mark.offset
    }
}

/// Returns how many newlines `text` holds.
fn newlines(text: &str) -> usize {
    text.matches('\n').count()
}
