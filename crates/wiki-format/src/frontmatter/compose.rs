//! Composes libyaml events into a graph without constructing typed values.
//!
//! Aliases share the anchored node's [`NodeId`], even for recursive collections.
//! Process each event before reading the next so a later syntax error cannot
//! mask an earlier composition error.

use std::collections::HashMap;
use std::mem;

use wiki_pytext::codec;
use wiki_yaml::Event;
use wiki_yaml::EventKind;
use wiki_yaml::Mark;
use wiki_yaml::ReadError;
use wiki_yaml::Reader;
use wiki_yaml::ScalarStyle;
use wiki_yaml::TagText;

use crate::frontmatter::issue::ComposeError;
use crate::frontmatter::resolve::ScalarTag;

/// The explicit tag that requests implicit resolution.
const NON_SPECIFIC_TAG: &str = "!";

/// Composes a single document, or returns `None` for an empty stream.
///
/// # Errors
///
/// Returns the first reader, anchor or tag error, or
/// [`ComposeError::SecondDocument`] if the stream continues.
pub(super) fn compose(text: &str) -> Result<Option<Graph>, ComposeError> {
    let mut events = Reader::new(text);
    // The reader always emits a stream start, even for an empty stream.
    read(&mut events)?;
    if read(&mut events)?.kind == EventKind::StreamEnd {
        return Ok(None);
    }
    let graph = document(&mut events)?;
    // The document end must be followed by the end of the stream.
    read(&mut events)?;
    let event = read(&mut events)?;
    if event.kind != EventKind::StreamEnd {
        return Err(ComposeError::SecondDocument {
            first: graph.root().start,
            second: event.start,
        });
    }
    Ok(Some(graph))
}

/// The nodes of a single YAML document.
#[derive(Debug)]
pub(super) struct Graph {
    nodes: Vec<Node>,
    pub(super) root_id: NodeId,
}

impl Graph {
    pub(super) fn root(&self) -> &Node {
        self.node(self.root_id)
    }

    pub(super) fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0]
    }

    pub(super) fn node_set(&self) -> NodeSet {
        NodeSet(vec![false; self.nodes.len()])
    }
}

/// The name of a node in its [`Graph`]: what an alias and its anchor share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NodeId(usize);

/// A set of the nodes of one [`Graph`].
#[derive(Debug)]
pub(super) struct NodeSet(Vec<bool>);

impl NodeSet {
    /// Adds `id` and returns whether the set did not hold it.
    pub(super) fn insert(&mut self, id: NodeId) -> bool {
        !mem::replace(&mut self.0[id.0], true)
    }

    /// Returns whether the set holds `id`.
    pub(super) fn contains(&self, id: NodeId) -> bool {
        self.0[id.0]
    }
}

/// One node of a document.
#[derive(Debug)]
pub(super) struct Node {
    /// Where the node starts: at its anchor or its tag where it states one.
    pub(super) start: Mark,
    /// What the node holds.
    pub(super) content: Content,
}

/// What a node holds.
#[derive(Debug)]
pub(super) enum Content {
    /// A scalar.
    Scalar {
        /// The text of the scalar, as the reader gives it.
        value: String,
        /// How the text spells the scalar.
        style: ScalarStyle,
        /// The tag of the scalar.
        tag: Tag,
    },
    /// A sequence, with its items in order.
    Sequence(Vec<NodeId>),
    /// A mapping.
    Mapping {
        /// The keys with their values, in order.
        pairs: Vec<(NodeId, NodeId)>,
        /// Whether the text spells the mapping between `{` and `}`.
        flow: bool,
    },
}

/// The tag of a scalar node.
#[derive(Debug)]
pub(super) enum Tag {
    /// The tag the loader resolves from the text of the scalar.
    Resolved(ScalarTag),
    /// The tag the text states.
    Stated(String),
}

impl Tag {
    /// Returns the tag in YAML's spelling.
    pub(super) fn as_str(&self) -> &str {
        match self {
            Self::Resolved(tag) => tag.as_str(),
            Self::Stated(tag) => tag,
        }
    }
}

/// Reads the next event of a stream that has not ended.
fn read(events: &mut Reader<'_>) -> Result<Event, ReadError> {
    events
        .next()
        .expect("the reader should yield events until one ends the stream or fails")
}

/// Builds one document iteratively, keeping its open collections on a stack.
fn document(events: &mut Reader<'_>) -> Result<Graph, ComposeError> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut anchors: HashMap<String, NodeId> = HashMap::new();
    let mut open: Vec<Open> = Vec::new();
    loop {
        let Event { kind, start, .. } = read(events)?;
        let next = NodeId(nodes.len());
        // Check the anchor before decoding the tag. A collection must already
        // be reachable when an alias inside it refers back to the collection.
        let mut register = |anchor: Option<String>, tag| {
            if let Some(anchor) = anchor
                && let Some(first) = anchors.insert(anchor, next)
            {
                return Err(ComposeError::DuplicateAnchor {
                    first: nodes[first.0].start,
                    second: start,
                });
            }
            explicit_tag(tag)
        };
        let composed = match kind {
            EventKind::Alias { anchor } => *anchors
                .get(&anchor)
                .ok_or(ComposeError::UndefinedAlias { mark: start })?,
            EventKind::Scalar {
                anchor,
                tag,
                value,
                plain_implicit,
                style,
                ..
            } => {
                let tag = match register(anchor, tag)? {
                    Some(tag) => Tag::Stated(tag),
                    None if plain_implicit => Tag::Resolved(ScalarTag::resolve(&value)),
                    None => Tag::Resolved(ScalarTag::Str),
                };
                nodes.push(Node {
                    start,
                    content: Content::Scalar { value, style, tag },
                });
                next
            }
            EventKind::SequenceStart { anchor, tag, .. } => {
                register(anchor, tag)?;
                nodes.push(Node {
                    start,
                    content: Content::Sequence(Vec::new()),
                });
                open.push(Open {
                    node: next,
                    key: None,
                });
                continue;
            }
            EventKind::MappingStart {
                anchor, tag, flow, ..
            } => {
                register(anchor, tag)?;
                nodes.push(Node {
                    start,
                    content: Content::Mapping {
                        pairs: Vec::new(),
                        flow,
                    },
                });
                open.push(Open {
                    node: next,
                    key: None,
                });
                continue;
            }
            EventKind::SequenceEnd | EventKind::MappingEnd => {
                open.pop()
                    .expect("the reader should end only an open collection")
                    .node
            }
            EventKind::StreamStart
            | EventKind::StreamEnd
            | EventKind::DocumentStart { .. }
            | EventKind::DocumentEnd { .. } => {
                unreachable!("the reader should end a document only after its node")
            }
        };
        let Some(parent) = open.last_mut() else {
            return Ok(Graph {
                nodes,
                root_id: composed,
            });
        };
        match &mut nodes[parent.node.0].content {
            Content::Sequence(items) => items.push(composed),
            Content::Mapping { pairs, .. } => match parent.key.take() {
                Some(key) => pairs.push((key, composed)),
                None => parent.key = Some(composed),
            },
            Content::Scalar { .. } => unreachable!("only collections should be on the stack"),
        }
    }
}

/// An open collection and, for a mapping, the key waiting for its value.
#[derive(Debug)]
struct Open {
    node: NodeId,
    key: Option<NodeId>,
}

/// Decodes a node's explicit tag, if any, before visiting its children.
fn explicit_tag(tag: Option<TagText>) -> Result<Option<String>, ComposeError> {
    match tag {
        None => Ok(None),
        Some(TagText::Text(tag)) if tag == NON_SPECIFIC_TAG => Ok(None),
        Some(TagText::Text(tag)) => Ok(Some(tag)),
        Some(TagText::Undecodable(error)) => match codec::decode_utf8(error.as_bytes()) {
            Err(error) => Err(ComposeError::Tag(error)),
            Ok(_) => unreachable!("bytes that are no UTF-8 should not decode as Python reads them"),
        },
    }
}
