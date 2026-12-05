//! Domain library for `wiki`.

#![forbid(unsafe_code)]

pub mod asset;
mod context;
pub mod notice;
mod path_error;
pub mod root;
mod run;
pub mod search;
pub mod skill;

pub use crate::context::Context;
pub use crate::context::Interrupted;
pub use crate::path_error::PathError;
pub use crate::run::Run;
