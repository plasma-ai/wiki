//! Top-level fields, editable key lines and validation of a YAML graph.

use std::collections::HashMap;
use std::collections::HashSet;

use wiki_pytext::repr;
use wiki_yaml::EventKind;
use wiki_yaml::Mark;
use wiki_yaml::Reader;
use wiki_yaml::ScalarStyle;
use wiki_yaml::TagText;

use crate::frontmatter;
use crate::frontmatter::compose;
use crate::frontmatter::compose::Content;
use crate::frontmatter::compose::Graph;
use crate::frontmatter::compose::NodeId;
use crate::frontmatter::compose::NodeSet;
use crate::frontmatter::issue::BlockIssue;
use crate::frontmatter::issue::IssueCause;
use crate::frontmatter::resolve::ScalarTag;

/// The nesting limit excludes the root collection, which is at level zero.
const MAX_NESTING: usize = 100;
const MAX_OPEN_COLLECTIONS: usize = MAX_NESTING + 1;

/// Every collection needs a flow bracket, item marker or key indicator.
const NESTING_CHARS: [char; 5] = ['[', '{', '-', '?', ':'];

/// The result of composing frontmatter as YAML.
///
/// Scalars keep their text and YAML tag. A timestamp or number therefore
/// retains its original spelling instead of becoming a date or number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// How the YAML reader classified the body between the fences.
    pub kind: BlockKind,
    /// The top-level fields of a mapping, in document order. A key that the
    /// block repeats is listed once, with the value of its first occurrence.
    pub fields: Vec<Field>,
    /// The findings a strict reader raises on the block, in line order.
    pub issues: Vec<BlockIssue>,
    /// Editable key lines in document order. The list stays empty unless
    /// each key occupies its own line at column zero in a block mapping.
    /// A key that aliases the root points to the root's line.
    pub keys: Vec<KeyLine>,
    /// Whether the block reaches a node twice, through an alias. An alias
    /// follows its anchor, so the lines of such a block keep their order.
    pub aliased: bool,
}

impl Block {
    /// Composes the text of a frontmatter block.
    ///
    /// Page fences would mark separate documents in YAML, so the reader
    /// strips them and reads unfenced text whole. [`crate::Frontmatter::block`]
    /// caches this result alongside the original text.
    pub fn compose(frontmatter: &str) -> Self {
        let (body, offset) = body_lines(frontmatter);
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
                let issue = error.into_issue(&body, offset);
                return Self::unread(BlockKind::Invalid, vec![issue]);
            }
            Ok(None) => return Self::unread(BlockKind::Empty, Vec::new()),
            Ok(Some(graph)) => graph,
        };
        let Content::Mapping { pairs, flow } = &graph.root().content else {
            let issue = BlockIssue {
                line: 1,
                reason: "frontmatter is not a mapping".to_owned(),
                cause: IssueCause::NonMapping,
            };
            return Self::unread(BlockKind::NonMapping, vec![issue]);
        };
        let lines = Lines::new(&body, offset);
        let mut block = Self::mapping(&graph, pairs, *flow, &lines);
        block.aliased = nested_findings(&graph, &lines, &mut block.issues);
        // Preserve discovery order for issues on the same file line.
        block.issues.sort_by_key(|issue| issue.line);
        block
    }

    /// Reads key lines in source order, keeping the first value of each key.
    fn mapping(graph: &Graph, pairs: &[(NodeId, NodeId)], flow: bool, lines: &Lines) -> Self {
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
            // The alias shares its anchor's mark. Only the value can locate
            // this pair, so the writer cannot address this mapping by key.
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
            mark_pair(graph, &mut reached, key_id, value_id);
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
            fields.push(Field {
                key: key.to_owned(),
                value: FieldValue::from_content(&value_node.content),
            });
        }
        Self {
            kind,
            fields,
            issues,
            keys: if addressable { keys } else { Vec::new() },
            aliased: false,
        }
    }

    /// Returns the value of the field `key`, or `None` when the block has no
    /// such field.
    pub fn field(&self, key: &str) -> Option<&FieldValue> {
        self.fields
            .iter()
            .find(|field| field.key == key)
            .map(|field| &field.value)
    }

    /// Returns the composer's key lines, or `None` to use the line grammar.
    /// A valid non-mapping has no keys, even if a list item looks like one.
    pub(super) fn key_lines(&self) -> Option<&[KeyLine]> {
        match self.kind {
            BlockKind::NonMapping => Some(&[]),
            BlockKind::Mapping if !self.keys.is_empty() => Some(&self.keys),
            BlockKind::Mapping | BlockKind::Empty | BlockKind::Invalid => None,
        }
    }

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

/// Strips either fence independently. A caller can also supply an unfenced
/// fragment or a block missing its closing fence.
pub(super) fn body_lines(frontmatter: &str) -> (String, usize) {
    let (first, rest) = frontmatter.split_once('\n').unwrap_or((frontmatter, ""));
    let fenced = frontmatter::is_opening_fence(first);
    let body = if fenced { rest } else { frontmatter };
    let (rest, last) = body.rsplit_once('\n').unwrap_or(("", body));
    let body = if frontmatter::is_closing_fence(last) {
        rest
    } else {
        body
    };
    // libyaml excludes a leading byte order mark from its offsets. Remove
    // marks only in the parsing copy so edits keep the original bytes.
    let body = frontmatter::without_line_marks(body);
    (format!("{body}\n"), usize::from(fenced))
}

/// The YAML reader's classification of the block body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// A mapping whose keys are all scalars.
    Mapping,
    /// A body with no content.
    Empty,
    /// Valid YAML that is not a mapping, such as a sentence or a list.
    NonMapping,
    /// A parse failure or a mapping with a non-scalar key.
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

impl FieldValue {
    fn from_content(content: &Content) -> Self {
        match content {
            Content::Scalar { value, style, tag } => Self::Scalar(Scalar {
                text: value.clone(),
                style: *style,
                tag: tag.as_str().to_owned(),
            }),
            Content::Sequence(_) | Content::Mapping { .. } => Self::Collection,
        }
    }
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
    /// `tag:yaml.org,2002:str`. Explicit tags may be arbitrary text
    /// outside the set of implicit tags in [`ScalarTag`].
    pub tag: String,
}

/// One top-level key of a frontmatter block, with the line that opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyLine {
    /// The key, as the reader resolves it, or `None` for a key that is a
    /// sequence or a mapping.
    pub key: Option<String>,
    /// Zero-based line within the block, starting at its opening fence.
    pub line: usize,
}

/// Maps byte offsets in the parsing copy to lines in the original file.
struct Lines {
    starts: Vec<usize>,
    offset: usize,
}

impl Lines {
    fn new(body: &str, offset: usize) -> Self {
        Self {
            starts: frontmatter::line_starts(body).collect(),
            offset,
        }
    }

    /// Returns the zero-based line within the block, including its opening fence.
    fn block_line(&self, mark: Mark) -> usize {
        // Count newlines ourselves. YAML also breaks at U+0085, U+2028 and
        // U+2029, so a parser line number can be too high.
        let through = self.starts.partition_point(|&start| start <= mark.offset);
        through - 1 + self.offset
    }

    /// Returns the line of the file `mark` is on, counted from 1.
    fn file_line(&self, mark: Mark) -> usize {
        self.block_line(mark) + 1
    }
}

/// Returns the zero-based body line of the first collection past the depth limit.
///
/// The root is level zero. A collection starts at its anchor or tag, if
/// present. A parser error or an undecodable node tag ends the count so the
/// composer can report that error first. Unused tag directives do not count
/// as node tags, even when their prefixes cannot be decoded.
pub fn nested_too_deep(body: &str) -> Option<usize> {
    // Each collection needs at least one indicator. Most pages can skip
    // the extra pass through the YAML reader.
    if body.matches(NESTING_CHARS).count() <= MAX_OPEN_COLLECTIONS {
        return None;
    }
    let mut open = 0;
    for event in Reader::new(body) {
        let event = event.ok()?;
        match event.kind {
            EventKind::Scalar {
                tag: Some(TagText::Undecodable(_)),
                ..
            }
            | EventKind::SequenceStart {
                tag: Some(TagText::Undecodable(_)),
                ..
            }
            | EventKind::MappingStart {
                tag: Some(TagText::Undecodable(_)),
                ..
            } => return None,
            EventKind::SequenceStart { .. } | EventKind::MappingStart { .. } => {
                open += 1;
                if open > MAX_OPEN_COLLECTIONS {
                    return Some(body[..event.start.offset].matches('\n').count());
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

/// A later key can alias any node under either half of this pair. Visit
/// each node once, even when a collection refers back to itself.
fn mark_pair(graph: &Graph, reached: &mut NodeSet, key: NodeId, value: NodeId) {
    let mut pending = vec![key, value];
    while let Some(id) = pending.pop() {
        if !reached.insert(id) {
            continue;
        }
        match &graph.node(id).content {
            Content::Scalar { .. } => {}
            Content::Sequence(items) => pending.extend(items),
            Content::Mapping { pairs, .. } => {
                pending.extend(pairs.iter().flat_map(|&(key, value)| [key, value]));
            }
        }
    }
}

/// Reports duplicate keys in nested mappings and detects aliases anywhere
/// in the graph. Each anchored subtree contributes its findings only once.
fn nested_findings(graph: &Graph, lines: &Lines, issues: &mut Vec<BlockIssue>) -> bool {
    let mut visited = graph.node_set();
    let mut pending = vec![graph.root_id];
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
                    if id != graph.root_id && !nested.insert(key.as_str()) {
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
