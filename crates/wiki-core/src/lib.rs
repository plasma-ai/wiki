//! Domain library for `wiki`.

// Unsafe operations are confined to child process setup and checking
// whether the OS accepted the final close of a written file.
#![deny(unsafe_code)]

mod anchors;
pub mod apply;
pub mod asset;
mod cache;
pub mod child;
pub mod clock;
pub mod conflict;
mod context;
pub mod counts;
pub mod edited;
pub mod evidence;
pub mod exclusion;
pub mod filesystem;
pub mod floor;
pub mod git;
pub mod glob;
pub mod init;
pub mod link;
pub mod lint;
pub mod map;
pub mod marker;
pub mod matching;
pub mod merge;
pub mod merge_driver;
pub mod name;
pub mod new;
pub mod notice;
pub mod obsidian;
pub mod parallel;
mod path_error;
pub mod plan;
pub mod read;
mod relative;
pub mod retrieval;
pub mod retrieval_index;
pub mod root;
mod run;
pub mod search;
pub mod settings;
pub mod skill;
pub mod stamp;
pub mod sweep;
pub mod temporal;
pub mod timing;
pub mod tracked;
pub mod update;
pub mod walk;

pub use crate::context::Context;
pub use crate::context::Interrupted;
pub use crate::path_error::PathError;
pub use crate::relative::InvalidRelativePathError;
pub use crate::relative::RelativePath;
pub use crate::run::Run;
