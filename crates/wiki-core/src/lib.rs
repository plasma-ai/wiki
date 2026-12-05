//! Domain library for `wiki`.

#![forbid(unsafe_code)]

pub mod asset;
mod context;
pub mod exclusion;
pub mod glob;
mod path_error;
pub mod search;
pub mod skill;

pub use crate::context::Context;
pub use crate::context::Interrupted;
pub use crate::path_error::PathError;
