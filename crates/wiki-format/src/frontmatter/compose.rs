//! The nodes a strict YAML reader composes from the events of a text.
//!
//! The Python tool reads a block with `yaml.compose` under PyYAML's C loader:
//! the loader builds a graph of nodes from libyaml's events, gives each scalar
//! its tag, and constructs no value. [`compose`] builds that graph from the
//! events of [`wiki_yaml::Reader`], in the loader's order, so the first error
//! of a text is the loader's first error.
//!
//! A node is named by its [`NodeId`]. An alias composes as the node its
//! anchor names, so a graph reaches one node by several paths, and two paths
//! reach one node exactly when their ids are equal.

use std::borrow::Cow;
use std::collections::HashMap;
use std::mem;

use wiki_pytext::codec;
use wiki_pytext::codec::UnicodeDecodeError;
use wiki_yaml::Event;
use wiki_yaml::EventKind;
use wiki_yaml::Mark;
use wiki_yaml::ReadError;
use wiki_yaml::Reader;
use wiki_yaml::ScalarStyle;
use wiki_yaml::TagText;

use crate::frontmatter::resolve::ScalarTag;

/// The problem of an alias whose anchor no node before it states, in the
/// loader's words.
const UNDEFINED_ALIAS: &str = "found undefined alias";

/// The context and the problem of an anchor that two nodes of a document
/// state, in the loader's words.
const DUPLICATE_ANCHOR: &str = "found duplicate anchor; first occurrence";
const SECOND_OCCURRENCE: &str = "second occurrence";

/// The context and the problem of a stream that holds a second document, in
/// the loader's words.
const SINGLE_DOCUMENT: &str = "expected a single document in the stream";
const ANOTHER_DOCUMENT: &str = "but found another document";

/// The tag under which the loader resolves the tag of a node from its kind
/// and its text, as it does for a node that states none.
const NON_SPECIFIC_TAG: &str = "!";

/// Composes the one document of `text`, or `None` for a text that holds
/// none.
///
/// This is `yaml.compose` of the loader: `get_single_node` of its C composer.
/// A node is composed when its event is read, and an event is read only once
/// the node before it is composed, so the error returned is the first the
/// loader meets.
///
/// # Errors
///
/// Returns [`ComposeError::Read`] where the reader rejects the text;
/// [`ComposeError::UndefinedAlias`] for an alias with no anchor before it;
/// [`ComposeError::DuplicateAnchor`] for an anchor stated twice;
/// [`ComposeError::Tag`] for a node whose tag does not decode; and
/// [`ComposeError::SecondDocument`] where a second document follows.
pub(crate) fn compose(text: &str) -> Result<Option<Graph>, ComposeError> {
    let mut events = Reader::new(text);
    read(&mut events)?;
    if read(&mut events)?.kind == EventKind::StreamEnd {
        return Ok(None);
    }
    let graph = document(&mut events)?;
    // The end of the document.
    read(&mut events)?;
    let event = read(&mut events)?;
    if event.kind != EventKind::StreamEnd {
        return Err(ComposeError::SecondDocument {
            first: graph.node(graph.root()).start,
            second: event.start,
        });
    }
    Ok(Some(graph))
}

/// The nodes of the one document of a text.
#[derive(Debug)]
pub(crate) struct Graph {
    nodes: Vec<Node>,
    root: NodeId,
}

impl Graph {
    /// Returns the node the document is.
    pub(crate) fn root(&self) -> NodeId {
        self.root
    }

    /// Returns the node `id` names.
    pub(crate) fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0]
    }

    /// Returns a set of the graph's nodes that holds none of them.
    pub(crate) fn node_set(&self) -> NodeSet {
        NodeSet(vec![false; self.nodes.len()])
    }
}

/// The name of a node in its [`Graph`]: what an alias and its anchor share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NodeId(usize);

/// A set of the nodes of one [`Graph`].
#[derive(Debug)]
pub(crate) struct NodeSet(Vec<bool>);

impl NodeSet {
    /// Adds `id` and returns whether the set did not hold it.
    pub(crate) fn insert(&mut self, id: NodeId) -> bool {
        let held = mem::replace(&mut self.0[id.0], true);
        !held
    }

    /// Returns whether the set holds `id`.
    pub(crate) fn contains(&self, id: NodeId) -> bool {
        self.0[id.0]
    }
}

/// One node of a document.
#[derive(Debug)]
pub(crate) struct Node {
    /// Where the node starts: at its anchor or its tag where it states one.
    pub(crate) start: Mark,
    /// What the node holds.
    pub(crate) content: Content,
}

/// What a node holds.
#[derive(Debug)]
pub(crate) enum Content {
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
pub(crate) enum Tag {
    /// The tag the loader resolves from the text of the scalar.
    Resolved(ScalarTag),
    /// The tag the text states.
    Stated(String),
}

impl Tag {
    /// Returns the tag in YAML's spelling.
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Resolved(tag) => tag.as_str(),
            Self::Stated(tag) => tag,
        }
    }
}

/// A text the loader composes no document from.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ComposeError {
    /// The reader rejects the text.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// An alias names an anchor that no node before it states.
    #[error("{} at {mark}", UNDEFINED_ALIAS)]
    UndefinedAlias {
        /// Where the alias is.
        mark: Mark,
    },
    /// A node states the anchor of a node before it.
    #[error("{} at {first}, {} at {second}", DUPLICATE_ANCHOR, SECOND_OCCURRENCE)]
    DuplicateAnchor {
        /// Where the first node starts.
        first: Mark,
        /// Where the second node starts.
        second: Mark,
    },
    /// The text holds a second document.
    #[error("{} at {first}, {} at {second}", SINGLE_DOCUMENT, ANOTHER_DOCUMENT)]
    SecondDocument {
        /// Where the first document's node starts.
        first: Mark,
        /// Where the second document starts.
        second: Mark,
    },
    /// The percent escapes of a tag spell bytes that are no UTF-8, which the
    /// loader fails to decode into the tag of a node.
    #[error("the tag of a node is no UTF-8 text")]
    Tag(#[source] UnicodeDecodeError),
}

impl ComposeError {
    /// Returns what the loader found, in its words: the problem of an error
    /// that names a place, and the reason of one that names none.
    pub(crate) fn problem(&self) -> Cow<'_, str> {
        match self {
            Self::Read(
                ReadError::Reader { problem, .. }
                | ReadError::Scanner { problem, .. }
                | ReadError::Parser { problem, .. },
            ) => Cow::Borrowed(problem),
            Self::Read(error @ ReadError::Memory) => Cow::Owned(error.to_string()),
            Self::UndefinedAlias { .. } => Cow::Borrowed(UNDEFINED_ALIAS),
            Self::DuplicateAnchor { .. } => Cow::Borrowed(SECOND_OCCURRENCE),
            Self::SecondDocument { .. } => Cow::Borrowed(ANOTHER_DOCUMENT),
            Self::Tag(error) => Cow::Owned(error.reason().to_string()),
        }
    }

    /// Returns where the loader found the problem, or `None` for an error
    /// that names no place: a character the reader refuses, a limit of the
    /// parser, and a tag that does not decode.
    pub(crate) fn problem_mark(&self) -> Option<Mark> {
        match self {
            Self::Read(
                ReadError::Scanner { problem_mark, .. } | ReadError::Parser { problem_mark, .. },
            ) => Some(*problem_mark),
            Self::Read(ReadError::Reader { .. } | ReadError::Memory) | Self::Tag(_) => None,
            Self::UndefinedAlias { mark } => Some(*mark),
            Self::DuplicateAnchor { second, .. } | Self::SecondDocument { second, .. } => {
                Some(*second)
            }
        }
    }

    /// Returns what the loader was reading, in its words, with where that
    /// starts, or `None` for an error that names nothing.
    pub(crate) fn context(&self) -> Option<(&str, Mark)> {
        match self {
            Self::Read(ReadError::Scanner { context, .. } | ReadError::Parser { context, .. }) => {
                context
                    .as_ref()
                    .map(|context| (context.text.as_str(), context.mark))
            }
            Self::Read(ReadError::Reader { .. } | ReadError::Memory)
            | Self::UndefinedAlias { .. }
            | Self::Tag(_) => None,
            Self::DuplicateAnchor { first, .. } => Some((DUPLICATE_ANCHOR, *first)),
            Self::SecondDocument { first, .. } => Some((SINGLE_DOCUMENT, *first)),
        }
    }
}

/// Reads the next event of a stream that has not ended.
fn read(events: &mut Reader<'_>) -> Result<Event, ReadError> {
    events
        .next()
        .expect("the reader should yield events until one ends the stream or fails")
}

/// Composes the node of the document whose start the reader has given, with
/// every node below it.
///
/// The loader composes a collection by a call for each node inside it. Here
/// the collections that are open are a stack, so a text nests as deep as the
/// reader reads it.
fn document(events: &mut Reader<'_>) -> Result<Graph, ComposeError> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut anchors: HashMap<String, NodeId> = HashMap::new();
    let mut open: Vec<Open> = Vec::new();
    loop {
        let event = read(events)?;
        let next = NodeId(nodes.len());
        let composed = match event.kind {
            EventKind::Alias { anchor } => *anchors
                .get(&anchor)
                .ok_or(ComposeError::UndefinedAlias { mark: event.start })?,
            EventKind::Scalar {
                anchor,
                tag,
                value,
                plain_implicit,
                style,
                ..
            } => {
                unused(&anchors, anchor.as_deref(), &nodes, event.start)?;
                let tag = match stated(tag)? {
                    Some(tag) => Tag::Stated(tag),
                    None if plain_implicit => Tag::Resolved(ScalarTag::resolve(&value)),
                    None => Tag::Resolved(ScalarTag::Str),
                };
                nodes.push(Node {
                    start: event.start,
                    content: Content::Scalar { value, style, tag },
                });
                if let Some(anchor) = anchor {
                    anchors.insert(anchor, next);
                }
                next
            }
            EventKind::SequenceStart { anchor, tag, .. } => {
                unused(&anchors, anchor.as_deref(), &nodes, event.start)?;
                stated(tag)?;
                nodes.push(Node {
                    start: event.start,
                    content: Content::Sequence(Vec::new()),
                });
                // An anchor names its node before the node's items are
                // composed, so an alias inside a collection reaches the
                // collection it is in.
                if let Some(anchor) = anchor {
                    anchors.insert(anchor, next);
                }
                open.push(Open::Sequence(next));
                continue;
            }
            EventKind::MappingStart {
                anchor, tag, flow, ..
            } => {
                unused(&anchors, anchor.as_deref(), &nodes, event.start)?;
                stated(tag)?;
                nodes.push(Node {
                    start: event.start,
                    content: Content::Mapping {
                        pairs: Vec::new(),
                        flow,
                    },
                });
                if let Some(anchor) = anchor {
                    anchors.insert(anchor, next);
                }
                open.push(Open::Mapping {
                    node: next,
                    key: None,
                });
                continue;
            }
            EventKind::SequenceEnd | EventKind::MappingEnd => match open.pop() {
                Some(Open::Sequence(node) | Open::Mapping { node, .. }) => node,
                None => unreachable!("the reader should end only a collection it has started"),
            },
            EventKind::StreamStart
            | EventKind::StreamEnd
            | EventKind::DocumentStart { .. }
            | EventKind::DocumentEnd { .. } => {
                unreachable!("the reader should end a document only after its node")
            }
        };
        match open.last_mut() {
            None => {
                return Ok(Graph {
                    nodes,
                    root: composed,
                });
            }
            Some(Open::Sequence(node)) => match &mut nodes[node.0].content {
                Content::Sequence(items) => items.push(composed),
                Content::Scalar { .. } | Content::Mapping { .. } => {
                    unreachable!("an open sequence should name a sequence node")
                }
            },
            Some(Open::Mapping { node, key }) => match (&mut nodes[node.0].content, key.take()) {
                (Content::Mapping { .. }, None) => *key = Some(composed),
                (Content::Mapping { pairs, .. }, Some(key)) => pairs.push((key, composed)),
                (Content::Scalar { .. } | Content::Sequence(_), _) => {
                    unreachable!("an open mapping should name a mapping node")
                }
            },
        }
    }
}

/// A collection whose start the reader has given and whose end it has not.
#[derive(Debug)]
enum Open {
    /// A sequence.
    Sequence(NodeId),
    /// A mapping, with the key whose value the reader gives next.
    Mapping {
        /// The mapping.
        node: NodeId,
        /// The key of the pair that is open, or `None` between pairs.
        key: Option<NodeId>,
    },
}

/// Checks that no node before the one at `start` states `anchor`.
fn unused(
    anchors: &HashMap<String, NodeId>,
    anchor: Option<&str>,
    nodes: &[Node],
    start: Mark,
) -> Result<(), ComposeError> {
    match anchor.and_then(|anchor| anchors.get(anchor)) {
        Some(first) => Err(ComposeError::DuplicateAnchor {
            first: nodes[first.0].start,
            second: start,
        }),
        None => Ok(()),
    }
}

/// Returns the tag a node states, or `None` for a node whose tag the loader
/// resolves: one that states none, or the non-specific tag `!`.
///
/// The loader decodes the tag a node states where it composes the node, a
/// collection's before any node inside it.
fn stated(tag: Option<TagText>) -> Result<Option<String>, ComposeError> {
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
