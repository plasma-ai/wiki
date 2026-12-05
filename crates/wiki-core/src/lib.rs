//! Domain library for `wiki`.

#![forbid(unsafe_code)]

pub mod asset;
pub mod child;
mod context;
pub mod exclusion;
pub mod floor;
pub mod git;
pub mod glob;
pub mod notice;
pub mod parallel;
mod path_error;
pub mod read;
pub mod root;
mod run;
pub mod search;
pub mod settings;
pub mod skill;
pub mod timing;
pub mod walk;

pub use crate::context::Context;
pub use crate::context::Interrupted;
pub use crate::path_error::PathError;
pub use crate::run::Run;
