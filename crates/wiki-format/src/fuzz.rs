//! The check the crate's fuzz target runs: every public entry point of the
//! crate on one text.
//!
//! The fuzz target's body is one call to [`check`], and a property test of
//! the crate's own suite calls it too, so the check compiles and runs on the
//! stable toolchain with every change. It asserts nothing but that no entry
//! point panics: the function differential holds each function to v1, and a
//! property joins the check only where v1 holds it too.

use wiki_pytext::text;

use crate::frontmatter;
use crate::frontmatter::Comments;
use crate::frontmatter::FlowDepth;
use crate::frontmatter::Frontmatter;
use crate::frontmatter::LineKey;
use crate::frontmatter::Nulls;
use crate::frontmatter::Quote;
use crate::frontmatter::RepairOptions;
use crate::frontmatter::ScalarTag;
use crate::index;
use crate::markdown;
use crate::page;
use crate::patterns::CODE_SPAN;
use crate::patterns::ESCAPED_WIKILINK;
use crate::patterns::FENCE_OPEN;
use crate::scan;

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
    let (frontmatter, content) = page::parse_page(text);
    let lines: Vec<&str> = text.split('\n').collect();
    ran(frontmatter::extract_frontmatter(&lines));
    ran(page::body_words(text));
    // A text with no block is read as one, so the composer and the line
    // grammar meet every text.
    let block = frontmatter.unwrap_or_else(|| Frontmatter::new(text));
    ran(page::render_page(&block, content));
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
            read_field(key, field);
        }
    }
    let block_lines: Vec<&str> = block.as_str().split('\n').collect();
    ran(frontmatter::end_line(&block_lines));
    ran(frontmatter::nested_too_deep(block.as_str()));
    for line in block_lines {
        read_line(line, first);
    }
}

/// Runs the readers of the text of the field of `key`: its key line and
/// the lines below it.
fn read_field(key: &str, field: &str) {
    ran(frontmatter::folds_structure(key, field));
    let (key_line, body) = field.split_once('\n').unwrap_or((field, ""));
    ran((
        frontmatter::fold_lines(body),
        frontmatter::comment_lines(body, Comments::Any),
    ));
    ran(frontmatter::comment_lines(body, Comments::Unindented));
    // Each reader of a key line states that it panics on a line that holds
    // no colon, which a key line holds after its key.
    if key_line.contains(':') {
        ran((
            frontmatter::properties(key_line),
            frontmatter::field_comments(key_line, body),
        ));
        ran(frontmatter::is_valueless(key_line, body, Nulls::Blank));
        ran(frontmatter::is_valueless(key_line, body, Nulls::Null));
        ran(frontmatter::collection_text(field));
    }
}

/// Runs the readers of one line of a block, and the readers of a scalar on
/// the line as a value.
fn read_line(line: &str, key: Option<&str>) {
    for line_key in [LineKey::Grammar, LineKey::Unkeyed]
        .into_iter()
        .chain(key.map(LineKey::Composed))
    {
        ran(frontmatter::field_value(line, line_key));
    }
    ran((
        frontmatter::join_lines(line),
        frontmatter::continues_a_scalar(line),
        frontmatter::key_of(line),
    ));
    ran(frontmatter::line_value(line));
    for quote in [None, Some(Quote::Single), Some(Quote::Double)] {
        ran(frontmatter::uncommented(line, quote));
        ran(frontmatter::flow_depth(line, FlowDepth { depth: 1, quote }));
    }
    ran((
        frontmatter::quote_close(line),
        frontmatter::closing_quote(line, 0),
        frontmatter::flow_close(line, 0),
    ));
    ran((
        frontmatter::quote(line),
        frontmatter::unquote(line),
        frontmatter::is_plain_safe(line),
    ));
    ran((ScalarTag::resolve(line), ScalarTag::construct(line)));
    for character in line.chars() {
        ran(frontmatter::short_escape(character));
    }
}

/// Runs each writer of a block, and the repair as a planner checks and
/// writes it, with the first line of the page's content as the name a writer
/// is given and the content as the description of a new block.
fn write(block: &Frontmatter, content: &str) {
    let name = content.split('\n').next().unwrap_or_default();
    ran(frontmatter::build_frontmatter(name, NOW, NOW, content));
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
        ran(frontmatter::repair_breaks_frontmatter(block, &repaired));
        let Ok(restamped) = repaired.restamp_updated(NOW) else {
            continue;
        };
        ran(frontmatter::repair_breaks_frontmatter(block, &restamped));
        ran(restamped.order().strip_blank_lines().issues());
    }
}

/// Reads the text as an index, writes it again and reads what it wrote, and
/// runs the readers of its rows.
fn index(text: &str) {
    let read = index::parse_index(text, DELIMITER);
    let frontmatter = read.frontmatter.unwrap_or_else(|| Frontmatter::new(""));
    let heading = markdown::find_heading(text).map_or("Index", |heading| heading.title);
    let written = index::render_index(
        heading,
        &frontmatter,
        &read.links,
        &read.user_content,
        DELIMITER,
    );
    ran(index::parse_index(&written, DELIMITER));
    for link in &read.links {
        ran(index::escape_desc(&link.desc, DELIMITER));
    }
    ran(index::escape_desc(text, DELIMITER));
    let lines: Vec<&str> = text.split('\n').collect();
    for line in &lines {
        ran(index::match_link_row(line));
    }
    ran(index::reclaim_link_run(&lines));
}

/// Runs the masks in the order `lint` runs them, the scans of `lint` over
/// what they leave, the heading of the content and the three hand scanners.
fn markdown(text: &str, content: &str) {
    let masked = markdown::mask_code(text);
    let comments = markdown::mask_comments(&masked);
    let indented = markdown::mask_indented_code(&comments);
    ran((
        markdown::mask_comments(text),
        markdown::mask_indented_code(text),
    ));
    ran((
        scan::parse_regions(&masked, text),
        scan::no_lint_lines(&masked, text),
    ));
    ran((
        scan::escaped_wikilink_lines(&indented),
        scan::hyphen_dangle_lines(&indented),
    ));
    ran(scan::wrapped_marker_lines(&indented, text));
    ran(scan::control_characters(text));
    if let Some(heading) = markdown::find_heading(content) {
        ran(page::replace_heading(content, text::strip(heading.title)));
    }
    ran(CODE_SPAN.finditer(text).count());
    for line in text.split('\n') {
        ran((FENCE_OPEN.match_start(line), ESCAPED_WIKILINK.search(line)));
    }
}
