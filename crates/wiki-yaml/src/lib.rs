//! The YAML reader of `wiki`, which reads a text as libyaml 0.2.5 does.
//!
//! [`Reader`] yields the events of a text as owned values, or the error that
//! libyaml 0.2.5 reports on it, with the positions of both as byte offsets
//! into the text. The crate reads a text and nothing else: it composes no
//! node, resolves no tag and touches no file.
//!
//! This is the one crate of the workspace that holds `unsafe` code, all of it
//! in the `reader` module, around the translation of libyaml's C code that
//! does the parsing.

mod event;
mod reader;

pub use crate::event::Event;
pub use crate::event::EventKind;
pub use crate::event::Mark;
pub use crate::event::ScalarStyle;
pub use crate::event::TagDirective;
pub use crate::event::TagText;
pub use crate::event::VersionDirective;
pub use crate::reader::ReadContext;
pub use crate::reader::ReadError;
pub use crate::reader::Reader;

/// The libyaml release whose parser this crate reproduces.
pub const LIBYAML_VERSION: &str = "0.2.5";
