//! The check the crate's fuzz target runs: every public entry point of the
//! crate on one text.
//!
//! The fuzz target's body is one call to [`check`], and a property test of
//! the crate's own suite calls it too, so the check compiles and runs on the
//! stable toolchain with every change. It asserts nothing but that no entry
//! point panics: the function differential holds each function to v1, and a
//! property joins the check only where v1 holds it too.

use wiki_pytext::text;

use crate::frontmatter::Comments;
use crate::frontmatter::FlowDepth;
use crate::frontmatter::Frontmatter;
use crate::frontmatter::LineKey;
use crate::frontmatter::Nulls;
use crate::frontmatter::Quote;
use crate::frontmatter::RepairOptions;
use crate::frontmatter::ScalarTag;
use crate::frontmatter::build_frontmatter;
use crate::frontmatter::closing_quote;
use crate::frontmatter::collection_text;
use crate::frontmatter::comment_lines;
use crate::frontmatter::continues_a_scalar;
use crate::frontmatter::end_line;
use crate::frontmatter::extract_frontmatter;
use crate::frontmatter::field_comments;
use crate::frontmatter::field_value;
use crate::frontmatter::flow_close;
use crate::frontmatter::flow_depth;
use crate::frontmatter::flow_depth_bounded;
use crate::frontmatter::fold_lines;
use crate::frontmatter::folds_structure;
use crate::frontmatter::is_plain_safe;
use crate::frontmatter::is_valueless;
use crate::frontmatter::join_lines;
use crate::frontmatter::key_of;
use crate::frontmatter::line_value;
use crate::frontmatter::nested_too_deep;
use crate::frontmatter::properties;
use crate::frontmatter::quote;
use crate::frontmatter::quote_close;
use crate::frontmatter::repair_breaks_frontmatter;
use crate::frontmatter::short_escape;
use crate::frontmatter::uncommented;
use crate::frontmatter::unquote;
use crate::index::escape_desc;
use crate::index::match_link_row;
use crate::index::parse_index;
use crate::index::reclaim_link_run;
use crate::index::render_index;
use crate::markdown::find_heading;
use crate::markdown::mask_code;
use crate::markdown::mask_comments;
use crate::markdown::mask_indented_code;
use crate::page::body_words;
use crate::page::parse_page;
use crate::page::render_page;
use crate::page::replace_heading;
use crate::patterns::CODE_SPAN;
use crate::patterns::ESCAPED_WIKILINK;
use crate::patterns::FENCE_OPEN;
use crate::scan::control_characters;
use crate::scan::escaped_wikilink_lines;
use crate::scan::hyphen_dangle_lines;
use crate::scan::no_lint_lines;
use crate::scan::parse_regions;
use crate::scan::wrapped_marker_lines;

/// The longest text the check reads, in bytes. A page is rarely longer, and
/// the bound keeps each run fast.
pub const LONGEST: usize = 16_384;

/// The keys every reader and writer is asked for: those of the schema, which
/// the tool reads and writes, and the two stamps.
const KEYS: [&str; 8] = [
    "name", "title", "desc", "category", "tags", "sources", "created", "updated",
];

/// The stamp the writers write.
const NOW: &str = "2026-01-02T03:04:05Z";

/// The delimiter an index is read and written with.
const DELIMITER: &str = "***";

/// Runs every public entry point of the crate on the text `data` holds, as
/// a page, as its frontmatter block, as an index and line by line.
///
/// Returns whether it read the text. Bytes that are no UTF-8 are not read,
/// since a page reaches the crate only once it is decoded, and neither is a
/// text longer than [`LONGEST`].
///
/// # Panics
///
/// Panics only where an entry point does, on input its documentation
/// allows.
pub fn check(data: &[u8]) -> bool {
    let Ok(text) = str::from_utf8(data) else {
        return false;
    };
    if text.len() > LONGEST {
        return false;
    }
    let (frontmatter, content) = parse_page(text);
    let lines: Vec<&str> = text.split('\n').collect();
    ran(extract_frontmatter(&lines));
    ran(body_words(text));
    // A text with no block is read as one, so the composer and the line
    // grammar meet every text.
    let block = frontmatter.unwrap_or_else(|| Frontmatter::new(text));
    ran(render_page(&block, content));
    read(&block, &lines);
    write(&block, content);
    index(text);
    markdown(text, content);
    true
}

/// Drops what an entry point returned: the check asks only that the call
/// returns.
fn ran<T>(_answer: T) {}

/// Runs the readers of a block, and the readers of its lines and fields.
fn read(block: &Frontmatter, lines: &[&str]) {
    ran((block.name(), block.title(), block.desc(), block.category()));
    ran((
        block.is_nonmapping(),
        block.is_unaddressable(),
        block.issues(),
    ));
    ran((
        block.comment_cuts_desc(),
        block.scalar_fields(),
        block.line_keys(),
    ));
    ran((block.key_at(), block.block_end()));
    ran(block.field_line_ranges(lines, &KEYS));
    // The block's own first key joins the schema's, so a key of any spelling
    // reaches the patterns built for a key.
    let first = block.block().fields.first().map(|field| field.key.as_str());
    for key in KEYS.iter().copied().chain(first) {
        ran((block.read_field(key), block.read_field_lines(key)));
        ran((block.is_collection_field(key), block.quoted_controls(key)));
        ran((block.field_span(key), block.field_line(key)));
        // A key with a line break is the input it states it panics on.
        if !key.contains('\n') {
            ran(block.is_unset_field(key));
        }
        if let Some(field) = block.field_text(key) {
            read_field(field);
        }
    }
    let block_lines: Vec<&str> = block.as_str().split('\n').collect();
    ran(end_line(&block_lines));
    ran(nested_too_deep(block.as_str()));
    for line in block_lines {
        read_line(line, first);
    }
}

/// Runs the readers of the text of a field: its key line and the lines
/// below it.
fn read_field(field: &str) {
    ran(folds_structure(field));
    let (key_line, body) = field.split_once('\n').unwrap_or((field, ""));
    ran((fold_lines(body), comment_lines(body, Comments::Any)));
    ran(comment_lines(body, Comments::Unindented));
    // Each reader of a key line states that it panics on a line that holds
    // no colon, which a key line holds after its key.
    if key_line.contains(':') {
        ran((properties(key_line), field_comments(key_line, body)));
        ran(is_valueless(key_line, body, Nulls::Blank));
        ran(is_valueless(key_line, body, Nulls::Null));
        ran(collection_text(field));
    }
}

/// Runs the readers of one line of a block, and the readers of a scalar on
/// the line as a value.
fn read_line(line: &str, key: Option<&str>) {
    for line_key in [LineKey::Grammar, LineKey::Unkeyed]
        .into_iter()
        .chain(key.map(LineKey::Composed))
    {
        ran(field_value(line, line_key));
    }
    ran((join_lines(line), continues_a_scalar(line), key_of(line)));
    ran(line_value(line));
    for quote in [None, Some(Quote::Single), Some(Quote::Double)] {
        ran(uncommented(line, quote));
        let from = FlowDepth { depth: 1, quote };
        ran((flow_depth(line, from), flow_depth_bounded(line, from, 1)));
    }
    ran((
        quote_close(line),
        closing_quote(line, 0),
        flow_close(line, 0),
    ));
    ran((quote(line), unquote(line), is_plain_safe(line)));
    ran((ScalarTag::resolve(line), ScalarTag::construct(line)));
    for character in line.chars() {
        ran(short_escape(character));
    }
}

/// Runs each writer of a block, and the repair as a planner checks and
/// writes it, with the first line of the page's content as the name a writer
/// is given and the content as the description of a new block.
fn write(block: &Frontmatter, content: &str) {
    let name = content.split('\n').next().unwrap_or_default();
    ran(build_frontmatter(name, NOW, NOW, content));
    ran((block.strip_blank_lines(), block.order()));
    ran((block.seed_title(name), block.seed_title_placeholder()));
    ran(block.restamp_updated(NOW));
    for (key, before) in [("created", Some("updated")), ("updated", None)] {
        ran((block.restamp(key, NOW), block.fill_stamp(key, NOW, before)));
    }
    let planner = RepairOptions {
        title: true,
        category: true,
        order: true,
    };
    for options in [RepairOptions::default(), planner] {
        let Ok(repaired) = block.repair(name, NOW, options) else {
            continue;
        };
        ran(repair_breaks_frontmatter(block, &repaired));
        let restamped = repaired
            .restamp_updated(NOW)
            .expect("a stamp of digits should be no float a reader overflows on");
        ran(repair_breaks_frontmatter(block, &restamped));
        ran(restamped.order().strip_blank_lines().issues());
    }
}

/// Reads the text as an index, writes it again and reads what it wrote, and
/// runs the readers of its rows.
fn index(text: &str) {
    let read = parse_index(text, DELIMITER);
    let frontmatter = read.frontmatter.unwrap_or_else(|| Frontmatter::new(""));
    let heading = find_heading(text).map_or("Index", |heading| heading.title);
    let written = render_index(
        heading,
        &frontmatter,
        &read.links,
        &read.user_content,
        DELIMITER,
    );
    ran(parse_index(&written, DELIMITER));
    for link in &read.links {
        ran(escape_desc(&link.desc, DELIMITER));
    }
    ran(escape_desc(text, DELIMITER));
    let lines: Vec<&str> = text.split('\n').collect();
    for line in &lines {
        ran(match_link_row(line));
    }
    ran(reclaim_link_run(&lines));
}

/// Runs the masks in the order `lint` runs them, the scans of `lint` over
/// what they leave, the heading of the content and the three hand scanners.
fn markdown(text: &str, content: &str) {
    let masked = mask_code(text);
    let comments = mask_comments(&masked);
    let indented = mask_indented_code(&comments);
    ran((mask_comments(text), mask_indented_code(text)));
    ran((parse_regions(&masked), no_lint_lines(&masked)));
    ran((
        escaped_wikilink_lines(&indented),
        hyphen_dangle_lines(&indented),
    ));
    ran(wrapped_marker_lines(&indented, text));
    ran(control_characters(text));
    if let Some(heading) = find_heading(content) {
        ran(replace_heading(content, text::strip(heading.title)));
    }
    ran(CODE_SPAN.finditer(text).count());
    for line in text.split('\n') {
        ran((FENCE_OPEN.match_start(line), ESCAPED_WIKILINK.search(line)));
    }
}
