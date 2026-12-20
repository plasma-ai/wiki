//! Integration tests for `wiki-core`.

#![forbid(unsafe_code)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests build fixtures and run programs outside the engine"
)]

mod apply;
mod asset;
mod conflict;
mod filesystem;
mod floor;
mod git;
mod glob;
mod init;
mod link;
mod lint;
mod lint_links;
mod lint_wiki;
mod map;
mod matching;
mod merge;
mod merge_driver;
mod name;
mod new;
mod notice;
mod obsidian;
mod parallel;
mod plan;
mod plan_index;
mod plan_page;
mod read;
mod root;
mod search;
mod settings;
mod skill;
mod stamp;
mod support;
mod update;
mod walk;
