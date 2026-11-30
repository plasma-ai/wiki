//! Domain library for `wiki`.

#![forbid(unsafe_code)]

pub mod asset;
mod path_error;
pub mod search;
pub mod skill;

pub use crate::path_error::PathError;
