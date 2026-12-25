//! A streaming YAML reader compatible with libyaml 0.2.5.
//!
//! [`Reader`] yields an owned [`Event`] at a time and stops at the first
//! [`ReadError`]. Source positions use byte offsets into the original string.
//! The caller handles file I/O, node composition and implicit tag resolution.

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
