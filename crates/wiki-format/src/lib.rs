//! Frontmatter, index rows and Markdown text in a `wiki` page.
//!
//! [`parse_page`] and [`parse_index`] separate generated fields and rows from
//! authored text. The Markdown masks preserve line breaks so checks can report
//! findings against the original page.

#![forbid(unsafe_code)]

mod frontmatter;
pub mod fuzz;
mod index;
mod markdown;
mod page;
pub mod patterns;
mod scan;

pub use wiki_yaml::ScalarStyle;

pub use crate::frontmatter::Block;
pub use crate::frontmatter::BlockIssue;
pub use crate::frontmatter::BlockKind;
pub use crate::frontmatter::Comments;
pub use crate::frontmatter::ConstructError;
pub use crate::frontmatter::Field;
pub use crate::frontmatter::FieldValue;
pub use crate::frontmatter::FlowDepth;
pub use crate::frontmatter::Frontmatter;
pub use crate::frontmatter::IssueCause;
pub use crate::frontmatter::KeyLine;
pub use crate::frontmatter::LineKey;
pub use crate::frontmatter::Nulls;
pub use crate::frontmatter::Quote;
pub use crate::frontmatter::ReadFieldError;
pub use crate::frontmatter::RepairError;
pub use crate::frontmatter::RepairOptions;
pub use crate::frontmatter::Scalar;
pub use crate::frontmatter::ScalarTag;
pub use crate::frontmatter::build_frontmatter;
pub use crate::frontmatter::closing_quote;
pub use crate::frontmatter::collection_text;
pub use crate::frontmatter::comment_lines;
pub use crate::frontmatter::continues_a_scalar;
pub use crate::frontmatter::end_line;
pub use crate::frontmatter::extract_frontmatter;
pub use crate::frontmatter::field_comments;
pub use crate::frontmatter::field_value;
pub use crate::frontmatter::flow_close;
pub use crate::frontmatter::flow_depth;
pub use crate::frontmatter::fold_lines;
pub use crate::frontmatter::folds_structure;
pub use crate::frontmatter::is_opening_fence;
pub use crate::frontmatter::is_plain_safe;
pub use crate::frontmatter::is_valueless;
pub use crate::frontmatter::join_lines;
pub use crate::frontmatter::key_of;
pub use crate::frontmatter::line_value;
pub use crate::frontmatter::nested_too_deep;
pub use crate::frontmatter::properties;
pub use crate::frontmatter::quote;
pub use crate::frontmatter::quote_close;
pub use crate::frontmatter::repair_breaks_frontmatter;
pub use crate::frontmatter::short_escape;
pub use crate::frontmatter::uncommented;
pub use crate::frontmatter::unquote;
pub use crate::index::Index;
pub use crate::index::IndexChild;
pub use crate::index::IndexDelimiter;
pub use crate::index::Link;
pub use crate::index::escape_desc;
pub use crate::index::escape_row_conflicts;
pub use crate::index::format_link;
pub use crate::index::index_boundary;
pub use crate::index::match_link_row;
pub use crate::index::parse_index;
pub use crate::index::parse_index_with;
pub use crate::index::reclaim_link_run;
pub use crate::index::render_index;
pub use crate::markdown::CommentBlock;
pub use crate::markdown::Heading;
pub use crate::markdown::find_heading;
pub use crate::markdown::mask_code;
pub use crate::markdown::mask_comments;
pub use crate::markdown::mask_indented_code;
pub use crate::markdown::prose_columns;
pub use crate::page::PLACEHOLDER;
pub use crate::page::body_words;
pub use crate::page::is_authored;
pub use crate::page::parse_page;
pub use crate::page::render_page;
pub use crate::page::replace_heading;
pub use crate::page::split_page;
pub use crate::scan::ControlCharacter;
pub use crate::scan::Region;
pub use crate::scan::RegionError;
pub use crate::scan::Regions;
pub use crate::scan::conflict_marker_lines;
pub use crate::scan::control_characters;
pub use crate::scan::escaped_wikilink_lines;
pub use crate::scan::hyphen_dangle_lines;
pub use crate::scan::no_lint_lines;
pub use crate::scan::parse_regions;
pub use crate::scan::wrapped_marker_lines;
