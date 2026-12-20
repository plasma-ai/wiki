//! Integration tests for `wiki-cli`.

#![forbid(unsafe_code)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests build fixtures and run programs outside the engine"
)]

mod build_script;
mod clock;
mod completion;
mod init;
#[cfg(feature = "probe")]
mod interrupt;
mod links;
mod lint;
mod map;
mod matching;
mod merge;
mod new;
#[cfg(feature = "probe")]
mod probe;
mod read;
mod search;
mod skills;
mod streams;
mod support;
mod threads;
mod timings;
mod trace;
mod update;
mod usage;
