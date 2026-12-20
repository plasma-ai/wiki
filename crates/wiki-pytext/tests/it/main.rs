//! Integration tests for `wiki-pytext`.

#![forbid(unsafe_code)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write their own temporary zone files"
)]

mod codec;
mod difflib;
mod float;
mod json;
mod path;
mod re;
mod repr;
mod support;
mod text;
mod time;
mod tzif;
mod unicode;
