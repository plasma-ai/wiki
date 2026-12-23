//! Integration tests for `wiki-cli`.

#![forbid(unsafe_code)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests build fixtures and run programs outside the engine"
)]

mod build_script;
mod clock;
mod completion;
mod conversation;
mod evidence;
mod init;
mod interrupt;
mod links;
mod lint;
mod map;
mod match_context;
mod matching;
mod merge;
mod new;
#[cfg(feature = "probe")]
mod probe;
mod ranking;
mod read;
mod relations;
mod retrieval;
mod retrieval_cache;
mod retrieval_workflows;
mod search;
mod skills;
mod streams;
mod support;
mod temporal;
mod threads;
mod timings;
mod trace;
mod update;
mod usage;
