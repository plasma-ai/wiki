//! Tests for the `_probe` command.

use std::fs;
use std::fs::File;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;

use insta::assert_snapshot;

use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks the long help of the probe. The help of the root does not list the
/// command, which is for a harness.
#[test]
fn help_describes_the_probe() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["_probe", "--help"])?, @"
    Answer for single functions of the engine, for a differential harness

    Reads one request from each line of stdin, a JSON object that names a function and its arguments, and writes one line of JSON for it to stdout: what the function returned, or why the request is not one the probe takes. The answer to a request is written before the next request is read.

    Usage: wiki _probe [OPTIONS]

    Options:
          --list
              List the functions the probe answers for and read no request

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    ");
    Ok(())
}

/// Checks that `--list` names every function the probe answers for, each
/// with the Rust path of what it answers from, and reads no request. A
/// pattern is listed with its text, its flags and the operations it answers.
#[test]
fn list_names_every_function_with_its_rust_path() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["_probe", "--list"])?, @r#"
    {"name":"_key_pattern","rust":"wiki_format::patterns::key_pattern"}
    {"name":"extract_frontmatter","rust":"wiki_format::frontmatter::extract_frontmatter"}
    {"name":"parse_page","rust":"wiki_format::page::parse_page"}
    {"name":"replace_heading","rust":"wiki_format::page::replace_heading"}
    {"name":"body_words","rust":"wiki_format::page::body_words"}
    {"name":"render_page","rust":"wiki_format::page::render_page"}
    {"name":"match_link_row","rust":"wiki_format::index::match_link_row"}
    {"name":"parse_index","rust":"wiki_format::index::parse_index"}
    {"name":"reclaim_link_run","rust":"wiki_format::index::reclaim_link_run"}
    {"name":"render_index","rust":"wiki_format::index::render_index"}
    {"name":"format_link","rust":"wiki_format::index::format_link"}
    {"name":"escape_desc","rust":"wiki_format::index::escape_desc"}
    {"name":"parse_regions","rust":"wiki_format::scan::parse_regions"}
    {"name":"no_lint_lines","rust":"wiki_format::scan::no_lint_lines"}
    {"name":"escaped_wikilink_lines","rust":"wiki_format::scan::escaped_wikilink_lines"}
    {"name":"hyphen_dangle_lines","rust":"wiki_format::scan::hyphen_dangle_lines"}
    {"name":"wrapped_marker_lines","rust":"wiki_format::scan::wrapped_marker_lines"}
    {"name":"control_characters","rust":"wiki_format::scan::control_characters"}
    {"name":"fold_lines","rust":"wiki_format::frontmatter::grammar::fold_lines"}
    {"name":"_uncommented","rust":"wiki_format::frontmatter::grammar::uncommented"}
    {"name":"_properties","rust":"wiki_format::frontmatter::grammar::properties"}
    {"name":"_flow_depth","rust":"wiki_format::frontmatter::grammar::flow_depth"}
    {"name":"_collection_text","rust":"wiki_format::frontmatter::grammar::collection_text"}
    {"name":"_line_value","rust":"wiki_format::frontmatter::grammar::line_value"}
    {"name":"_is_valueless","rust":"wiki_format::frontmatter::grammar::is_valueless"}
    {"name":"_comment_lines","rust":"wiki_format::frontmatter::grammar::comment_lines"}
    {"name":"_field_comments","rust":"wiki_format::frontmatter::grammar::field_comments"}
    {"name":"_end_line","rust":"wiki_format::frontmatter::grammar::end_line"}
    {"name":"_key_of","rust":"wiki_format::frontmatter::grammar::key_of"}
    {"name":"_closing_quote","rust":"wiki_format::frontmatter::grammar::closing_quote"}
    {"name":"_flow_close","rust":"wiki_format::frontmatter::grammar::flow_close"}
    {"name":"_quote_close","rust":"wiki_format::frontmatter::grammar::quote_close"}
    {"name":"quote","rust":"wiki_format::frontmatter::scalar::quote"}
    {"name":"unquote","rust":"wiki_format::frontmatter::scalar::unquote"}
    {"name":"_is_plain_safe","rust":"wiki_format::frontmatter::scalar::is_plain_safe"}
    {"name":"yaml_resolve","rust":"wiki_format::frontmatter::resolve::ScalarTag::resolve"}
    {"name":"yaml_constructs","rust":"wiki_format::frontmatter::resolve::ScalarTag::construct"}
    {"name":"is_nonmapping_frontmatter","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::is_nonmapping"}
    {"name":"is_unaddressable_frontmatter","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::is_unaddressable"}
    {"name":"frontmatter_issues","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::issues"}
    {"name":"_nested_too_deep","rust":"wiki_format::frontmatter::block::nested_too_deep"}
    {"name":"_compose_block","rust":"wiki_format::frontmatter::block::Block::compose"}
    {"name":"_continues_a_scalar","rust":"wiki_format::frontmatter::block::continues_a_scalar"}
    {"name":"repair_breaks_frontmatter","rust":"wiki_format::frontmatter::write::repair_breaks_frontmatter"}
    {"name":"field_text","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::field_text"}
    {"name":"field_line","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::field_line"}
    {"name":"_key_at","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::key_at"}
    {"name":"_block_end","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::block_end"}
    {"name":"_field_span","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::field_span"}
    {"name":"is_collection_field","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::is_collection_field"}
    {"name":"quoted_controls","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::quoted_controls"}
    {"name":"comment_cuts_desc","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::comment_cuts_desc"}
    {"name":"read_frontmatter_field","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::read_field"}
    {"name":"read_frontmatter_name","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::name"}
    {"name":"read_frontmatter_title","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::title"}
    {"name":"read_frontmatter_desc","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::desc"}
    {"name":"read_frontmatter_category","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::category"}
    {"name":"field_value","rust":"wiki_format::frontmatter::read::field_value"}
    {"name":"line_keys","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::line_keys"}
    {"name":"field_line_ranges","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::field_line_ranges"}
    {"name":"join_lines","rust":"wiki_format::frontmatter::read::join_lines"}
    {"name":"_scalar_fields","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::scalar_fields"}
    {"name":"_read_field_lines","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::read_field_lines"}
    {"name":"_is_unset_field","rust":"wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::is_unset_field"}
    {"name":"build_frontmatter","rust":"wiki_format::frontmatter::write::build_frontmatter"}
    {"name":"build_frontmatter_checked","rust":"wiki_format::frontmatter::write::build_frontmatter"}
    {"name":"strip_blank_lines","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::strip_blank_lines"}
    {"name":"strip_blank_lines_checked","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::strip_blank_lines"}
    {"name":"repair_frontmatter","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::repair"}
    {"name":"repair_frontmatter_checked","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::repair"}
    {"name":"repaired","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::repair"}
    {"name":"order_frontmatter","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::order"}
    {"name":"order_frontmatter_checked","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::order"}
    {"name":"seed_frontmatter_title","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::seed_title"}
    {"name":"seed_frontmatter_title_checked","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::seed_title"}
    {"name":"restamp_updated","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::restamp_updated"}
    {"name":"restamp_updated_checked","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::restamp_updated"}
    {"name":"restamp","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::restamp"}
    {"name":"restamp_checked","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::restamp"}
    {"name":"_fill_stamp","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::fill_stamp"}
    {"name":"_fill_stamp_checked","rust":"wiki_format::frontmatter::write::<impl wiki_format::frontmatter::Frontmatter>::fill_stamp"}
    {"name":"mask_code","rust":"wiki_format::markdown::mask_code"}
    {"name":"mask_comments","rust":"wiki_format::markdown::mask_comments"}
    {"name":"mask_indented_code","rust":"wiki_format::markdown::mask_indented_code"}
    {"name":"find_heading","rust":"wiki_format::markdown::find_heading"}
    {"name":"WHITESPACE","rust":"wiki_pytext::unicode::WHITESPACE"}
    {"name":"LINE_BREAK","rust":"wiki_pytext::unicode::LINE_BREAK"}
    {"name":"PRINTABLE","rust":"wiki_pytext::unicode::PRINTABLE"}
    {"name":"ALPHA","rust":"wiki_pytext::unicode::ALPHA"}
    {"name":"ALNUM","rust":"wiki_pytext::unicode::ALNUM"}
    {"name":"DECIMAL","rust":"wiki_pytext::unicode::DECIMAL"}
    {"name":"IDENTIFIER_START","rust":"wiki_pytext::unicode::IDENTIFIER_START"}
    {"name":"IDENTIFIER_CONTINUE","rust":"wiki_pytext::unicode::IDENTIFIER_CONTINUE"}
    {"name":"CASED","rust":"wiki_pytext::unicode::CASED"}
    {"name":"CASE_IGNORABLE","rust":"wiki_pytext::unicode::CASE_IGNORABLE"}
    {"name":"LOWER","rust":"wiki_pytext::unicode::LOWER"}
    {"name":"CASEFOLD","rust":"wiki_pytext::unicode::CASEFOLD"}
    {"name":"DECIMAL_VALUE","rust":"wiki_pytext::unicode::DECIMAL_VALUE"}
    {"name":"RE_LOWER","rust":"wiki_pytext::unicode::RE_LOWER"}
    {"name":"RE_UPPER","rust":"wiki_pytext::unicode::RE_UPPER"}
    {"name":"RE_CASES","rust":"wiki_pytext::unicode::RE_CASES"}
    {"name":"nfc","rust":"wiki_pytext::unicode::nfc"}
    {"name":"re_search","rust":"wiki_pytext::re::pattern::Pattern::search"}
    {"name":"re_match","rust":"wiki_pytext::re::pattern::Pattern::match_start"}
    {"name":"re_fullmatch","rust":"wiki_pytext::re::pattern::Pattern::fullmatch"}
    {"name":"re_finditer","rust":"wiki_pytext::re::pattern::Pattern::finditer"}
    {"name":"re_findall","rust":"wiki_pytext::re::pattern::Pattern::findall"}
    {"name":"re_split","rust":"wiki_pytext::re::pattern::Pattern::split"}
    {"name":"re_sub","rust":"wiki_pytext::re::pattern::Pattern::sub"}
    {"name":"re_escape","rust":"wiki_pytext::re::pattern::escape"}
    {"name":"regex_verdict","rust":"wiki_pytext::re::pattern::Pattern::new"}
    {"name":"split_lines","rust":"wiki_pytext::text::split_lines"}
    {"name":"str_strip","rust":"wiki_pytext::text::strip"}
    {"name":"str_lstrip","rust":"wiki_pytext::text::lstrip"}
    {"name":"str_rstrip","rust":"wiki_pytext::text::rstrip"}
    {"name":"str_split","rust":"wiki_pytext::text::split"}
    {"name":"str_splitlines","rust":"wiki_pytext::text::splitlines"}
    {"name":"str_expandtabs","rust":"wiki_pytext::text::expandtabs"}
    {"name":"str_lower","rust":"wiki_pytext::text::lower"}
    {"name":"str_casefold","rust":"wiki_pytext::text::casefold"}
    {"name":"str_isalpha","rust":"wiki_pytext::text::isalpha"}
    {"name":"str_isalnum","rust":"wiki_pytext::text::isalnum"}
    {"name":"str_isidentifier","rust":"wiki_pytext::text::isidentifier"}
    {"name":"str_isprintable","rust":"wiki_pytext::text::isprintable"}
    {"name":"textwrap_dedent","rust":"wiki_pytext::text::dedent"}
    {"name":"str_len","rust":"wiki_pytext::text::len"}
    {"name":"str_slice","rust":"wiki_pytext::text::offset"}
    {"name":"py_repr","rust":"wiki_pytext::repr::py_repr"}
    {"name":"read_text","rust":"wiki_pytext::codec::read_text"}
    {"name":"decode_replace","rust":"alloc::string::String::from_utf8_lossy"}
    {"name":"os_strerror","rust":"wiki_pytext::codec::strerror"}
    {"name":"os_error","rust":"wiki_pytext::codec::OSError"}
    {"name":"format_words","rust":"wiki_pytext::float::format_words"}
    {"name":"float_repr","rust":"wiki_pytext::float::py_float_repr"}
    {"name":"float_format_1f","rust":"wiki_pytext::float::format_one_decimal"}
    {"name":"strict_loads","rust":"wiki_pytext::json::strict_loads"}
    {"name":"json_repr","rust":"wiki_pytext::json::Value::py_repr"}
    {"name":"json_dumps","rust":"wiki_pytext::json::write::dumps"}
    {"name":"strftime","rust":"wiki_pytext::time::datetime::DateTime::strftime"}
    {"name":"strptime","rust":"wiki_pytext::time::datetime::DateTime::strptime"}
    {"name":"strptime_pattern","rust":"wiki_pytext::time::format::Format::pattern"}
    {"name":"refusal","rust":"wiki_pytext::time::tzif::refusal"}
    {"name":"unified_diff","rust":"wiki_pytext::difflib::unified_diff"}
    {"name":"os_path_normpath","rust":"wiki_pytext::path::normpath"}
    {"name":"os_path_relpath","rust":"wiki_pytext::path::relpath"}
    {"name":"os_path_realpath","rust":"wiki_pytext::path::realpath"}
    {"name":"pathlib_parse","rust":"wiki_pytext::path::PurePath::new"}
    {"name":"pathlib_joinpath","rust":"wiki_pytext::path::PurePath::joinpath"}
    {"name":"pathlib_relative_to","rust":"wiki_pytext::path::PurePath::relative_to"}
    {"name":"pathlib_with_name","rust":"wiki_pytext::path::PurePath::with_name"}
    {"name":"pathlib_with_suffix","rust":"wiki_pytext::path::PurePath::with_suffix"}
    {"name":"yaml_events","rust":"wiki_yaml::reader::Reader<'_>"}
    {"name":"translate","rust":"wiki_core::glob::translate"}
    {"name":"literal","rust":"wiki_core::glob::literal"}
    {"name":"exclusion_verdict","rust":"wiki_core::exclusion::Exclusions::excluded_by"}
    {"name":"notice","rust":"wiki_core::notice::Notice::row"}
    {"name":"settings","rust":"wiki_core::settings::Settings::validate"}
    {"name":"name_violation","rust":"wiki_core::settings::Settings::name_violation"}
    {"name":"walk","rust":"wiki_core::walk::Listing<'_>::walk"}
    {"name":"page_text","rust":"wiki_core::read::current_text"}
    {"name":"floor","rust":"wiki_core::floor::floor"}
    {"name":"resolve_path","rust":"wiki_core::name::resolve_path"}
    {"name":"resolve_folder","rust":"wiki_core::name::resolve_folder"}
    {"name":"path_to_name","rust":"wiki_core::name::path_to_name"}
    {"name":"target_page","rust":"wiki_core::name::target_page"}
    {"name":"link_folders","rust":"wiki_core::link::refuse_aliased_link_folders"}
    {"name":"external_target","rust":"wiki_core::link::Links<'_>::external_spelling"}
    {"name":"skip_cause","rust":"wiki_core::link::skip_cause"}
    {"name":"canonical_link_target","rust":"wiki_core::link::canonical_link_target"}
    {"name":"plan_page","rust":"wiki_core::plan::page::plan_page"}
    {"name":"plan","rust":"wiki_core::plan::index::plan"}
    {"name":"conflict_marker_lines","rust":"wiki_core::conflict::conflict_marker_lines"}
    {"name":"merge_hint_lines","rust":"wiki_core::conflict::merge_hint_lines"}
    {"name":"conflicted","rust":"wiki_core::conflict::is_conflicted"}
    {"name":"updated_stamp","rust":"wiki_core::stamp::updated_stamp"}
    {"name":"stamp_instant","rust":"wiki_core::stamp::stamp_instant"}
    {"name":"settle_stamps","rust":"wiki_core::stamp::settle_stamps"}
    {"name":"last_write_stamped","rust":"wiki_core::stamp::last_write_stamped"}
    {"name":"apply_plan","rust":"wiki_core::apply::write_file"}
    {"name":"lint_file","rust":"wiki_core::lint::CheckedFile<'_>"}
    {"name":"lint_stale_links","rust":"wiki_core::lint::links::LinkCheck<'_>::lint_stale_links"}
    {"flags":"","name":"LINK_ROW","operations":["match"],"pattern":"^\\[\\[(.+?)\\|(.+?)\\]\\](?::\\s*(.*))?$","rust":"wiki_format::patterns::LINK_ROW"}
    {"flags":"","name":"REGION_DIRECTIVE","operations":["fullmatch"],"pattern":"<!--\\s+(start|end):\\s+([a-z0-9]+(?:-[a-z0-9]+)*)((?:\\s+[a-z0-9]+(?:-[a-z0-9]+)*)*)\\s+-->","rust":"wiki_format::patterns::REGION_DIRECTIVE"}
    {"flags":"","name":"ESCAPED_WIKILINK","operations":["search"],"pattern":"(?<!\\[)\\\\\\[\\\\?\\[","rust":"wiki_format::patterns::ESCAPED_WIKILINK"}
    {"flags":"","name":"HYPHEN_DANGLE","operations":["search"],"pattern":"\\w-$","rust":"wiki_format::patterns::HYPHEN_DANGLE"}
    {"flags":"","name":"WORD_START","operations":["match"],"pattern":"\\w","rust":"wiki_format::patterns::WORD_START"}
    {"flags":"","name":"SUSPENDED_HYPHEN","operations":["match"],"pattern":"(?:and|n?or) ","rust":"wiki_format::patterns::SUSPENDED_HYPHEN"}
    {"flags":"","name":"LIST_MARKER","operations":["match"],"pattern":"(?:[-+*]|\\d+[.)]) ","rust":"wiki_format::patterns::LIST_MARKER"}
    {"flags":"","name":"BULLET","operations":["match"],"pattern":"[-+*] ","rust":"wiki_format::patterns::BULLET"}
    {"flags":"","name":"THEMATIC_BREAK","operations":["fullmatch"],"pattern":"\\*{3,}|-{3,}|_{3,}","rust":"wiki_format::patterns::THEMATIC_BREAK"}
    {"flags":"","name":"SCALAR_HEADER","operations":["fullmatch"],"pattern":"\\w+:\\s*[|>][-+0-9]*","rust":"wiki_format::patterns::SCALAR_HEADER"}
    {"flags":"","name":"ESCAPED_CHARS","operations":["search","finditer"],"pattern":"[\\x00-\\x08\\x0a-\\x1f\\x7f-\\x9f\\u2028\\u2029\\ud800-\\udfff\\ufffe\\uffff]","rust":"wiki_format::patterns::ESCAPED_CHARS"}
    {"flags":"","name":"FIELD_CONTROLS","operations":["finditer"],"pattern":"[\\x00-\\x1f\\x7f\\x85\\u2028\\u2029]","rust":"wiki_format::patterns::FIELD_CONTROLS"}
    {"flags":"","name":"CONTENT_CONTROLS","operations":["search","finditer"],"pattern":"[\\x00-\\x08\\x0b-\\x1f\\x7f]","rust":"wiki_format::patterns::CONTENT_CONTROLS"}
    {"flags":"","name":"KEY_LINE","operations":["match"],"pattern":"^(?:[&!]\\S*[ \\t]+)*(?:\"([\\w.-]+)\"|\\'([\\w.-]+)\\'|([\\w.-]+))[ \\t]*:(?:[ \\t]|$)","rust":"wiki_format::patterns::KEY_LINE"}
    {"flags":"","name":"FORMATTER_ESCAPE","operations":["finditer"],"pattern":"\\\\([\\[\\]_])","rust":"wiki_format::patterns::FORMATTER_ESCAPE"}
    {"flags":"","name":"H1_LINE","operations":["match"],"pattern":"^#\\s","rust":"wiki_format::patterns::H1_LINE"}
    {"flags":"","name":"PROPERTIES_THEN_SPACE","operations":["finditer"],"pattern":"^(?:[&!]\\S*\\s+)+","rust":"wiki_format::patterns::PROPERTIES_THEN_SPACE"}
    {"flags":"","name":"BLOCK_HEADER","operations":["fullmatch"],"pattern":"([|>][-+]?([0-9])?[-+]?)(?:[ \\t]+#.*)?","rust":"wiki_format::patterns::BLOCK_HEADER"}
    {"flags":"m","name":"LINE_BOM","operations":["finditer"],"pattern":"^\\ufeff","rust":"wiki_format::patterns::LINE_BOM"}
    {"flags":"","name":"GRAMMAR_KEY","operations":["fullmatch"],"pattern":"[\\w.-]+","rust":"wiki_format::patterns::GRAMMAR_KEY"}
    {"flags":"","name":"PROPERTIES_THEN_SPACE_OR_END","operations":["finditer"],"pattern":"^(?:[&!]\\S*(?:\\s+|$))+","rust":"wiki_format::patterns::PROPERTIES_THEN_SPACE_OR_END"}
    {"flags":"","name":"KEYED_LINE","operations":["match"],"pattern":"^(?:\\S.*?)?:(?:[ \\t]|$)","rust":"wiki_format::patterns::KEYED_LINE"}
    {"flags":"","name":"ITEM_LINE","operations":["match"],"pattern":"-(?:[ \\t]|$)","rust":"wiki_format::patterns::ITEM_LINE"}
    {"flags":"","name":"COMMENT_AFTER_TEXT","operations":["search"],"pattern":"\\S[ \\t]+#","rust":"wiki_format::patterns::COMMENT_AFTER_TEXT"}
    {"flags":"","name":"keyed_value","operations":["match"],"rust":"wiki_format::patterns::keyed_value"}
    {"flags":"","name":"PROPERTIES_THEN_BLANK","operations":["finditer"],"pattern":"^(?:[&!]\\S*[ \\t]+)+","rust":"wiki_format::patterns::PROPERTIES_THEN_BLANK"}
    {"flags":"","name":"DOUBLE_QUOTED_ESCAPE","operations":["finditer"],"pattern":"\\\\(?:U([0-9a-fA-F]{8})|u([0-9a-fA-F]{4})|x([0-9a-fA-F]{2})|(.))","rust":"wiki_format::patterns::DOUBLE_QUOTED_ESCAPE"}
    {"flags":"","name":"PROPERTIES_RUN","operations":["match"],"pattern":"\\s*((?:[&!]\\S*\\s*)+)","rust":"wiki_format::patterns::PROPERTIES_RUN"}
    {"flags":"","name":"ITEM_MARKERS","operations":["finditer"],"pattern":"^(?:-[ \\t]+)+","rust":"wiki_format::patterns::ITEM_MARKERS"}
    {"flags":"","name":"KEY_PREFIX","operations":["finditer"],"pattern":"^(?:\"[^\"]*\"|\\'[^\\']*\\'|[^\\s#\"\\'][^:]*)[ \\t]*:(?:[ \\t]+|$)","rust":"wiki_format::patterns::KEY_PREFIX"}
    {"flags":"","name":"BARE_BLOCK_HEADER","operations":["fullmatch"],"pattern":"[|>][-+0-9]*","rust":"wiki_format::patterns::BARE_BLOCK_HEADER"}
    {"flags":"","name":"COMMENT_TAIL","operations":["search"],"pattern":"(?:^|\\s)(#.*)$","rust":"wiki_format::patterns::COMMENT_TAIL"}
    {"flags":"","name":"COMMENT_LINE","operations":["match"],"pattern":"[ \\t]*#","rust":"wiki_format::patterns::COMMENT_LINE"}
    {"flags":"","name":"DOCUMENT_END","operations":["fullmatch"],"pattern":"\\.\\.\\.(?:[ \\t]+#.*)?[ \\t]*","rust":"wiki_format::patterns::DOCUMENT_END"}
    {"flags":"m","name":"field_extent","operations":["search"],"rust":"wiki_format::patterns::field_extent"}
    {"flags":"m","name":"valued_extent","operations":["search"],"rust":"wiki_format::patterns::valued_extent"}
    {"flags":"m","name":"key_value","operations":["search"],"rust":"wiki_format::patterns::key_value"}
    {"flags":"","name":"PROPERTIES_THEN_BLANK_OR_END","operations":["finditer"],"pattern":"^(?:[&!]\\S*(?:[ \\t]+|$))+","rust":"wiki_format::patterns::PROPERTIES_THEN_BLANK_OR_END"}
    {"flags":"m","name":"plain_body","operations":["search"],"rust":"wiki_format::patterns::plain_body"}
    {"flags":"m","name":"block_body","operations":["search"],"rust":"wiki_format::patterns::block_body"}
    {"flags":"","name":"INDENT_DIGIT","operations":["search"],"pattern":"[0-9]","rust":"wiki_format::patterns::INDENT_DIGIT"}
    {"flags":"","name":"QUOTE_TAIL","operations":["fullmatch"],"pattern":"[ \\t]*(?:#.*)?","rust":"wiki_format::patterns::QUOTE_TAIL"}
    {"flags":"","name":"FENCE_OPEN","operations":["match"],"pattern":"^ {0,3}(`{3,}(?=[^`]*$)|~{3,})","rust":"wiki_format::patterns::FENCE_OPEN"}
    {"flags":"","name":"FENCE_CLOSE","operations":["match"],"pattern":"^ {0,3}(`+|~+)[ \\t]*$","rust":"wiki_format::patterns::FENCE_CLOSE"}
    {"flags":"","name":"CODE_SPAN","operations":["finditer"],"pattern":"(?<!`)(`+)(?!`)(?:[^`\\n]|\\n(?![ \\t]*\\n)|(?!\\1(?!`))`+(?!`))+?\\1(?!`)","rust":"wiki_format::patterns::CODE_SPAN"}
    {"flags":"","name":"LIST_MARKER_LINE","operations":["match"],"pattern":" {0,3}(?:[-*+]|\\d{1,9}[.)])(?:\\s|$)","rust":"wiki_format::patterns::LIST_MARKER_LINE"}
    {"flags":"","name":"HEADING","operations":["match"],"pattern":"^ {0,3}# (.+)$","rust":"wiki_format::patterns::HEADING"}
    {"flags":"s","name":"HTML_COMMENT","operations":["finditer"],"pattern":"<!--.*?-->","rust":"wiki_format::patterns::HTML_COMMENT"}
    {"flags":"x","name":"IMPLICIT_BOOL","operations":["match"],"pattern":"^(?:yes|Yes|YES|no|No|NO\n                    |true|True|TRUE|false|False|FALSE\n                    |on|On|ON|off|Off|OFF)$","rust":"wiki_format::patterns::IMPLICIT_BOOL"}
    {"flags":"x","name":"IMPLICIT_FLOAT","operations":["match"],"pattern":"^(?:[-+]?(?:[0-9][0-9_]*)\\.[0-9_]*(?:[eE][-+][0-9]+)?\n                    |\\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?\n                    |[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\\.[0-9_]*\n                    |[-+]?\\.(?:inf|Inf|INF)\n                    |\\.(?:nan|NaN|NAN))$","rust":"wiki_format::patterns::IMPLICIT_FLOAT"}
    {"flags":"x","name":"IMPLICIT_INT","operations":["match"],"pattern":"^(?:[-+]?0b[0-1_]+\n                    |[-+]?0[0-7_]+\n                    |[-+]?(?:0|[1-9][0-9_]*)\n                    |[-+]?0x[0-9a-fA-F_]+\n                    |[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)$","rust":"wiki_format::patterns::IMPLICIT_INT"}
    {"flags":"","name":"IMPLICIT_MERGE","operations":["match"],"pattern":"^(?:<<)$","rust":"wiki_format::patterns::IMPLICIT_MERGE"}
    {"flags":"x","name":"IMPLICIT_NULL","operations":["match"],"pattern":"^(?: ~\n                    |null|Null|NULL\n                    | )$","rust":"wiki_format::patterns::IMPLICIT_NULL"}
    {"flags":"x","name":"IMPLICIT_TIMESTAMP","operations":["match"],"pattern":"^(?:[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]\n                    |[0-9][0-9][0-9][0-9] -[0-9][0-9]? -[0-9][0-9]?\n                     (?:[Tt]|[ \\t]+)[0-9][0-9]?\n                     :[0-9][0-9] :[0-9][0-9] (?:\\.[0-9]*)?\n                     (?:[ \\t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?)$","rust":"wiki_format::patterns::IMPLICIT_TIMESTAMP"}
    {"flags":"","name":"IMPLICIT_VALUE","operations":["match"],"pattern":"^(?:=)$","rust":"wiki_format::patterns::IMPLICIT_VALUE"}
    {"flags":"","name":"IMPLICIT_YAML","operations":["match"],"pattern":"^(?:!|&|\\*)$","rust":"wiki_format::patterns::IMPLICIT_YAML"}
    {"flags":"x","name":"TIMESTAMP_REGEXP","operations":["match"],"pattern":"^(?P<year>[0-9][0-9][0-9][0-9])\n                -(?P<month>[0-9][0-9]?)\n                -(?P<day>[0-9][0-9]?)\n                (?:(?:[Tt]|[ \\t]+)\n                (?P<hour>[0-9][0-9]?)\n                :(?P<minute>[0-9][0-9])\n                :(?P<second>[0-9][0-9])\n                (?:\\.(?P<fraction>[0-9]*))?\n                (?:[ \\t]*(?P<tz>Z|(?P<tz_sign>[-+])(?P<tz_hour>[0-9][0-9]?)\n                (?::(?P<tz_minute>[0-9][0-9]))?))?)?$","rust":"wiki_format::patterns::TIMESTAMP_REGEXP"}
    {"flags":"","name":"NON_PRINTABLE","operations":["search"],"pattern":"[^\t\n\r -~ -퟿-�𐀀-􏿿]","rust":"wiki_format::patterns::NON_PRINTABLE"}
    {"flags":"s","name":"JSON_NESTING_TOKEN","operations":["finditer"],"pattern":"\"[^\"\\\\]*(?:\\\\.[^\"\\\\]*)*\"?|[\\[\\]{}]","rust":"wiki_pytext::json::NESTING_TOKEN"}
    {"flags":"","name":"PINNED_INSTANT","operations":["fullmatch"],"pattern":"[0-9]{4}-[0-9]{2}-[0-9]{2}T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\\.[0-9]{1,6})?(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])","rust":"wiki_cli::app::clock::PINNED_INSTANT"}
    {"flags":"","name":"INTEGER","operations":["fullmatch"],"pattern":"([+-]?)0*([0-9]+)","rust":"wiki_cli::app::read::INTEGER"}
    {"flags":"","name":"GLOB_STAR_RUN","operations":["finditer"],"pattern":"\\*{2,}","rust":"wiki_core::glob::STAR_RUN"}
    {"flags":"","name":"GLOB_SET_OPERATOR","operations":["finditer"],"pattern":"([&~|])","rust":"wiki_core::glob::SET_OPERATOR"}
    {"flags":"s","name":"TIMESTAMP_DIRECTIVE","operations":["finditer"],"pattern":"%.?","rust":"wiki_core::settings::TIMESTAMP_DIRECTIVE"}
    {"flags":"s","name":"TIMESTAMP_TOKEN","operations":["finditer"],"pattern":"%.|[^%]","rust":"wiki_core::settings::TIMESTAMP_TOKEN"}
    {"flags":"","name":"WORD","operations":["finditer"],"pattern":"\\S+","rust":"wiki_core::read::WORD"}
    {"flags":"","name":"LINK_ROW_SHAPE","operations":["match"],"pattern":"^\\[\\[.+?\\|.+?\\]\\](?::\\s*.*)?$","rust":"wiki_core::marker::LINK_ROW_SHAPE"}
    {"flags":"","name":"CATEGORY_LABEL","operations":["match"],"pattern":"^\\[([^\\]]+)\\] (.+)$","rust":"wiki_core::map::CATEGORY_LABEL"}
    {"flags":"","name":"CONFLICT_MARKER","operations":["match"],"pattern":"^(<{7,}|>{7,})( |$)","rust":"wiki_core::conflict::CONFLICT_MARKER"}
    {"flags":"","name":"WIKILINK","operations":["finditer"],"pattern":"\\[\\[([^\\]|]+)(?:\\|([^\\]]*))?","rust":"wiki_core::lint::WIKILINK"}
    "#);
    Ok(())
}

/// Checks that each request gets the value its function returns, on a line
/// of its own and in the order of the requests: a text for a text, the code
/// points a set holds as ranges, those a mapping holds with what each maps
/// to, the events of a YAML text up to the tag that is no UTF-8, and a value
/// quoted, read and resolved, a sexagesimal float of 175 places among them,
/// which the loader's constructor raises `OverflowError` on and a writer
/// quotes.
#[test]
fn each_request_is_answered_with_what_its_function_returns() -> TestResult {
    let sandbox = Sandbox::new()?;
    let overflow = |name: &str| {
        let value = format!("1{}.5", ":00".repeat(174));
        format!(r#"{{"name": "{name}", "args": {{"value": "{value}"}}}}"#)
    };
    let requests = [
        r#"{"name": "format_link", "args": {"target": "a/b", "label": "b", "description": ""}}"#,
        r#"{"name": "WHITESPACE", "args": {"first": 0, "last": 160}}"#,
        r#"{"name": "DECIMAL_VALUE", "args": {"first": 55, "last": 1633}}"#,
        r#"{"name": "RE_CASES", "args": {"first": 0, "last": 200}}"#,
        r#"{"name": "LOWER", "args": {"first": 304, "last": 304}}"#,
        r#"{"name": "nfc", "args": {"text": "e\u0301"}}"#,
        r#"{"name": "yaml_events", "args": {"text": "a: !<%C0%80> [b]"}}"#,
        r#"{"name": "quote", "args": {"value": "a: b"}}"#,
        r#"{"name": "quote", "args": {"value": "a\u0001\"\\b\n"}}"#,
        r#"{"name": "unquote", "args": {"value": "\"\\x41\\U00110000\\q\""}}"#,
        r#"{"name": "_is_plain_safe", "args": {"value": "2001-02-30"}}"#,
        &overflow("_is_plain_safe"),
        r#"{"name": "yaml_resolve", "args": {"value": "\n"}}"#,
        r#"{"name": "yaml_resolve", "args": {"value": "0x1f"}}"#,
        r#"{"name": "yaml_constructs", "args": {"value": "<<"}}"#,
        r#"{"name": "yaml_constructs", "args": {"value": "Yes\n"}}"#,
        r#"{"name": "yaml_constructs", "args": {"value": "~"}}"#,
        r#"{"name": "yaml_constructs", "args": {"value": "2001-02-30"}}"#,
        &overflow("yaml_constructs"),
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":"[[a/b|b]]: ..."}
    {"returned":[[9,13],[28,32],[133,133],[160,160]]}
    {"returned":[[55,[7]],[56,[8]],[57,[9]],[1632,[0]],[1633,[1]]]}
    {"returned":[[105,[305]],[115,[383]],[181,[956]]]}
    {"returned":[[304,[105,775]]]}
    {"returned":"é"}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[0,0,0],false,null,null],["MappingStartEvent",[0,0,0],[0,0,0],null,null,true,false],["ScalarEvent",[0,0,0],[1,0,1],null,null,[true,false],"","a"],["UnicodeDecodeError",[192,128],0,1]]}
    {"returned":"'a: b'"}
    {"returned":"\"a\\u0001\\\"\\\\b\\n\""}
    {"returned":"A\\U00110000\\q"}
    {"returned":false}
    {"returned":false}
    {"returned":"tag:yaml.org,2002:str"}
    {"returned":"tag:yaml.org,2002:int"}
    {"returned":"ConstructorError"}
    {"returned":"KeyError"}
    {"returned":null}
    {"returned":"ValueError"}
    {"returned":"OverflowError"}
    "#);
    Ok(())
}

/// Checks that a hand scanner answers each operation it lists with the spans
/// Python's `re` gives for its pattern: the whole match and each group, every
/// position a count of code points.
#[test]
fn a_hand_scanner_answers_the_spans_of_its_pattern() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "ESCAPED_WIKILINK", "args": {"text": "\u00e9 [\\[[a]] \\[\\[b"}}"#,
        r#"{"name": "FENCE_OPEN", "args": {"text": "  ~~~~ \u00e9"}}"#,
        r#"{"name": "FENCE_OPEN", "args": {"text": "``` a\n`"}}"#,
        r#"{"name": "CODE_SPAN", "args": {"text": "\u00e9 `a` ``b`c`` `d\n\ne`"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":{"search":[[[10,14]],[]]}}
    {"returned":{"match":[[[0,6],[2,6]],[]]}}
    {"returned":{"match":null}}
    {"returned":{"finditer":[[[[2,5],[2,3]],[]],[[[6,13],[6,8]],[]]]}}
    "#);
    Ok(())
}

/// Checks that a pattern of the gateway answers each operation v1 calls on
/// it, and no other, with the spans Python's `re` gives, and that a pattern
/// built for a key also answers the text it built: for a key and for none,
/// and with the arm of a sequence item and without it. A pattern with `$`
/// and no multiline flag finds no line that a later line follows.
#[test]
fn a_pattern_answers_the_operations_v1_calls_and_a_built_one_its_text() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "LINK_ROW", "args": {"text": "[[\u00e9|b]]: c"}}"#,
        r#"{"name": "HEADING", "args": {"text": " # a\n # b"}}"#,
        r#"{"name": "REGION_DIRECTIVE", "args": {"text": "<!-- start: a-b c -->"}}"#,
        r#"{"name": "CONTENT_CONTROLS", "args": {"text": "a\u0001b\u007f"}}"#,
        r#"{"name": "JSON_NESTING_TOKEN", "args": {"text": "[\"[\", {\"a\\\"]\": [1]}"}}"#,
        r#"{"name": "PINNED_INSTANT", "args": {"text": "2026-01-02T03:04:05.5+05:30"}}"#,
        r#"{"name": "INTEGER", "args": {"text": "+007"}}"#,
        r#"{"name": "WORD", "args": {"text": " a\u00e9\tb"}}"#,
        r#"{"name": "LINK_ROW_SHAPE", "args": {"text": "[[a|\u00e9]]: c"}}"#,
        r#"{"name": "CATEGORY_LABEL", "args": {"text": "[st\u00e9] db/"}}"#,
        r#"{"name": "_key_pattern", "args": {"key": "a.b"}}"#,
        r#"{"name": "keyed_value", "args": {"text": "&x \"q\": v", "key": null}}"#,
        r#"{"name": "keyed_value", "args": {"text": "a.b: v", "key": "a.b"}}"#,
        r#"{"name": "field_extent", "args": {"text": "tags:\n- a\nnext: b\n", "key": "tags"}}"#,
        r#"{"name": "valued_extent", "args": {"text": "desc: a\n  b\nnext: c\n", "key": "desc"}}"#,
        r#"{"name": "key_value", "args": {"text": "x: 1\nn\u00e9: v\n", "key": "n\u00e9"}}"#,
        r#"{"name": "plain_body", "args": {"text": "tags:\n- a\n", "key": "tags", "items": true}}"#,
        r#"{"name": "plain_body", "args": {"text": "tags:\n- a\n", "key": "tags", "items": false}}"#,
        r#"{"name": "block_body", "args": {"text": "desc: |-\n  a\n", "key": "desc"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":{"match":[[[0,10],[2,3],[4,5],[9,10]],[]]}}
    {"returned":{"match":null}}
    {"returned":{"fullmatch":[[[0,21],[5,10],[12,15],[15,17]],[]]}}
    {"returned":{"finditer":[[[[1,2]],[]],[[[3,4]],[]]],"search":[[[1,2]],[]]}}
    {"returned":{"finditer":[[[[0,1]],[]],[[[1,4]],[]],[[[6,7]],[]],[[[7,13]],[]],[[[15,16]],[]],[[[17,18]],[]],[[[18,19]],[]]]}}
    {"returned":{"fullmatch":[[[0,27]],[]]}}
    {"returned":{"fullmatch":[[[0,4],[0,1],[3,4]],[]]}}
    {"returned":{"finditer":[[[[1,3]],[]],[[[4,5]],[]]]}}
    {"returned":{"match":[[[0,10]],[]]}}
    {"returned":{"match":[[[0,9],[1,4],[6,9]],[]]}}
    {"returned":"^(?:[&!]\\S*[ \\t]+)*(?:\"a\\.b\"|\\'a\\.b\\'|a\\.b)[ \\t]*:(?=[ \\t]|$)"}
    {"returned":{"match":[[[0,8]],[]],"pattern":"^(?:[&!]\\S*[ \\t]+)*(?:\"[^\"]*\"|\\'[^\\']*\\'|[\\w.-]+)[ \\t]*:(?:[^\\S\\n]+|$)"}}
    {"returned":{"match":[[[0,5]],[]],"pattern":"^(?:[&!]\\S*[ \\t]+)*(?:\"a\\.b\"|\\'a\\.b\\'|a\\.b|\"(?:[^\"\\\\]|\\\\.)*\"|\\'(?:[^\\']|\\'\\')*\\')[ \\t]*:(?:[^\\S\\n]+|$)"}}
    {"returned":{"pattern":"^(?:[&!]\\S*[ \\t]+)*(?:\"tags\"|\\'tags\\'|tags)[ \\t]*:([ \\t].*|)\\n(?:[ \\t]+.*\\n|[ \\t]*\\n|-(?:[ \\t].*)?\\n|#.*\\n)*","search":[[[0,10],[5,5]],[]]}}
    {"returned":{"pattern":"^(?:[&!]\\S*[ \\t]+)*(?:\"desc\"|\\'desc\\'|desc)[ \\t]*:(?:[ \\t].*|)\\n(?:[ \\t]+.*\\n|[ \\t]*\\n|#.*\\n)*","search":[[[0,12]],[]]}}
    {"returned":{"pattern":"^(?:[&!]\\S*[ \\t]+)*(?:\"né\"|\\'né\\'|né)[ \\t]*:(?:[ \\t][^\\S\\n]*|$)(.*)$","search":[[[5,10],[9,10]],[]]}}
    {"returned":{"pattern":"^(?:[&!]\\S*[ \\t]+)*(?:\"tags\"|\\'tags\\'|tags)[ \\t]*:(?:[ \\t][^\\S\\n]*|$)(.*)\\n((?:[ \\t]+.*\\n|[ \\t]*\\n|#.*\\n|-(?:[ \\t].*)?\\n)*)","search":[[[0,10],[5,5],[6,10]],[]]}}
    {"returned":{"pattern":"^(?:[&!]\\S*[ \\t]+)*(?:\"tags\"|\\'tags\\'|tags)[ \\t]*:(?:[ \\t][^\\S\\n]*|$)(.*)\\n((?:[ \\t]+.*\\n|[ \\t]*\\n|#.*\\n)*)","search":[[[0,6],[5,5],[6,6]],[]]}}
    {"returned":{"pattern":"^(?:[&!]\\S*[ \\t]+)*(?:\"desc\"|\\'desc\\'|desc)[ \\t]*:(?:[ \\t][^\\S\\n]*|$)(?:[&!]\\S*[ \\t]+)*([|>])([-+0-9]*)[^\\S\\n]*(.*)\\n((?:[ \\t]+.*\\n|[ \\t]*\\n)*)","search":[[[0,13],[6,7],[7,8],[8,8],[9,13]],[]]}}
    "#);
    Ok(())
}

/// Checks the answers of the line grammar in the forms the spec states: a
/// position in code points or -1, a tuple of the depth and the quote and of
/// the comments, the `IndexError` v1 raises past the end of a text or of a
/// key line's parts, -1 for no lines, and a request the probe does not take
/// for a quote or a tuple of nulls v1 never gives, and for a tuple of another
/// form.
#[test]
fn a_grammar_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r##"{"name": "fold_lines", "args": {"text": "  a\n b\n\n \nc  \n"}}"##,
        r##"{"name": "_uncommented", "args": {"text": "a: 'it''s # x' # c", "quote": null}}"##,
        r##"{"name": "_uncommented", "args": {"text": "s # x\" b # c", "quote": "\""}}"##,
        r##"{"name": "_uncommented", "args": {"text": "rock 'n roll #c", "quote": null}}"##,
        r##"{"name": "_properties", "args": {"indicator": "k: &a  !t　v"}}"##,
        r##"{"name": "_properties", "args": {"indicator": "k v"}}"##,
        r##"{"name": "_flow_depth", "args": {"text": "[{\"a # ]\", b] # ]", "depth": 0, "quote": null}}"##,
        r##"{"name": "_flow_depth", "args": {"text": "x' [[[", "depth": 1, "quote": "'"}}"##,
        r##"{"name": "_flow_depth", "args": {"text": "] 'open", "depth": 0, "quote": null}}"##,
        r##"{"name": "_collection_text", "args": {"text": "tags: &t [a, \"b #c\n  d\" # e\n# f\n  g]\n"}}"##,
        r##"{"name": "_collection_text", "args": {"text": "tags:\n"}}"##,
        r##"{"name": "_collection_text", "args": {"text": "tags\n"}}"##,
        r##"{"name": "_line_value", "args": {"line": "  - - \"k: x\": v # c"}}"##,
        r##"{"name": "_line_value", "args": {"line": " # k: v"}}"##,
        r##"{"name": "_is_valueless", "args": {"indicator": "k: &a null # c", "body": "  # c\n", "nulls": {"~": "tuple", "items": ["", "null"]}}}"##,
        r##"{"name": "_is_valueless", "args": {"indicator": "k: !!str ''", "body": "", "nulls": {"~": "tuple", "items": ["", "''", "\"\""]}}}"##,
        r##"{"name": "_is_valueless", "args": {"indicator": "k: | # c", "body": "#x\n", "nulls": {"~": "tuple", "items": ["", "null"]}}}"##,
        r##"{"name": "_is_valueless", "args": {"indicator": "k: !t v", "body": "", "nulls": {"~": "tuple", "items": ["", "null"]}}}"##,
        r##"{"name": "_is_valueless", "args": {"indicator": "k", "body": "", "nulls": {"~": "tuple", "items": ["", "null"]}}}"##,
        r##"{"name": "_is_valueless", "args": {"indicator": "k:", "body": "", "nulls": {"~": "tuple", "items": ["null"]}}}"##,
        r##"{"name": "_comment_lines", "args": {"body": "# a\n  # b\nc\n", "indented": true}}"##,
        r##"{"name": "_comment_lines", "args": {"body": "# a\n  # b\nc\n", "indented": false}}"##,
        r##"{"name": "_field_comments", "args": {"indicator": "k: &a 'x # y' # z", "body": "  # b\n"}}"##,
        r##"{"name": "_field_comments", "args": {"indicator": "k: é #c", "body": ""}}"##,
        r##"{"name": "_field_comments", "args": {"indicator": "k", "body": ""}}"##,
        r##"{"name": "_end_line", "args": {"lines": ["---", "a: b", "... # c", "# d", "---"]}}"##,
        r##"{"name": "_end_line", "args": {"lines": ["---"]}}"##,
        r##"{"name": "_end_line", "args": {"lines": []}}"##,
        r##"{"name": "_key_of", "args": {"line": "&a 'k.é': v"}}"##,
        r##"{"name": "_key_of", "args": {"line": " k: v"}}"##,
        r##"{"name": "_closing_quote", "args": {"value": "é'a''b\\'c'", "start": 1}}"##,
        r##"{"name": "_closing_quote", "args": {"value": "\"é\\\"\"", "start": 0}}"##,
        r##"{"name": "_closing_quote", "args": {"value": "'a", "start": 2}}"##,
        r##"{"name": "_flow_close", "args": {"value": "é 'Bob's #1', x", "start": 2}}"##,
        r##"{"name": "_flow_close", "args": {"value": "'a'b", "start": 0}}"##,
        r##"{"name": "_quote_close", "args": {"value": "'Bob's Page' # c"}}"##,
        r##"{"name": "_quote_close", "args": {"value": "\"a\" b"}}"##,
        r##"{"name": "_quote_close", "args": {"value": "\"a\\\""}}"##,
        r##"{"name": "_quote_close", "args": {"value": "\"a\\\\\""}}"##,
        r##"{"name": "_quote_close", "args": {"value": ""}}"##,
        r##"{"name": "_uncommented", "args": {"text": "a", "quote": "ab"}}"##,
        r##"{"name": "_is_valueless", "args": {"indicator": "k:", "body": "", "nulls": ["", "null"]}}"##,
        r##"{"name": "_is_valueless", "args": {"indicator": "k:", "body": "", "nulls": {"~": "tuple"}}}"##,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":"a b\nc"}
    {"returned":"a: 'it''s # x'"}
    {"returned":"s # x\" b"}
    {"returned":"rock 'n roll"}
    {"returned":"&a !t "}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":{"items":[1,null],"~":"tuple"}}
    {"returned":{"items":[4,null],"~":"tuple"}}
    {"returned":{"items":[0,null],"~":"tuple"}}
    {"returned":"[a, \"b #c d\" g]"}
    {"returned":null}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":"v # c"}
    {"returned":""}
    {"returned":true}
    {"returned":true}
    {"returned":true}
    {"returned":false}
    {"raised":"IndexError","text":"list index out of range"}
    {"invalid":"the argument for `nulls` is not one of the two tuples of nulls v1 gives"}
    {"returned":"# a\n  # b\n"}
    {"returned":"# a\n"}
    {"returned":{"items":[" # z","  # b\n"],"~":"tuple"}}
    {"returned":{"items":[" #c",""],"~":"tuple"}}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":2}
    {"returned":0}
    {"returned":-1}
    {"returned":"k.é"}
    {"returned":null}
    {"returned":7}
    {"returned":4}
    {"raised":"IndexError","text":"string index out of range"}
    {"returned":11}
    {"returned":-1}
    {"returned":11}
    {"returned":-1}
    {"returned":-1}
    {"returned":4}
    {"raised":"IndexError","text":"string index out of range"}
    {"invalid":"the argument for `quote` is not a quote or null"}
    {"invalid":"the argument for `nulls` is not a tuple of strings"}
    {"invalid":"the argument for `nulls` is not a tuple of strings"}
    "##);
    Ok(())
}

/// Checks the answers for a composed block in the forms the spec states:
/// v1's tuple of the kind, the fields as a mapping of each key to its text,
/// style and tag or to null for a collection, the findings with their
/// causes, the key lines with the empty text for a key that is no scalar,
/// and whether a node is aliased; the findings alone as a list; the body
/// line that nests too deep, which is the line of the anchor of a collection
/// that states one above its bracket, or null; and the three verdicts.
#[test]
fn a_block_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let deep = format!(
        r#"{{"name": "_nested_too_deep", "args": {{"body": "k: v\nj: {}\n"}}}}"#,
        "[".repeat(101)
    );
    let anchored = format!(
        r#"{{"name": "_nested_too_deep", "args": {{"body": "k: v\nj: {} &a\n  [x]\n"}}}}"#,
        "[".repeat(100)
    );
    let requests = [
        r#"{"name": "_compose_block", "args": {"frontmatter": "---\nname: page\ntitle: 'Q'\ndesc: \"d\\u00e9\"\nnote: |\n  lit\nfold: >\n  ed\ntags: [a, b]\nwhen: !!str 2026-01-02\n[x]: y\n---"}}"#,
        r#"{"name": "_compose_block", "args": {"frontmatter": "---\nname: a\nname: b\nk:\n  x: 1\n  x: 2\nl: &n [*n]\n---"}}"#,
        r#"{"name": "_compose_block", "args": {"frontmatter": "---\nname: \"\\x4\"\n---"}}"#,
        r#"{"name": "_compose_block", "args": {"frontmatter": "---\n- a\n---"}}"#,
        r#"{"name": "_compose_block", "args": {"frontmatter": "---\n---"}}"#,
        r#"{"name": "frontmatter_issues", "args": {"frontmatter": "---\n&k name: a\n*k : b\ndesc: [\n---"}}"#,
        r#"{"name": "frontmatter_issues", "args": {"frontmatter": "---\n&k name: a\n*k : b\n---"}}"#,
        r#"{"name": "is_nonmapping_frontmatter", "args": {"frontmatter": "---\njust text\n---"}}"#,
        r#"{"name": "is_nonmapping_frontmatter", "args": {"frontmatter": "---\nname: a\n---"}}"#,
        r#"{"name": "is_unaddressable_frontmatter", "args": {"frontmatter": "---\n{name: a}\n---"}}"#,
        r#"{"name": "is_unaddressable_frontmatter", "args": {"frontmatter": "---\nname: a\n---"}}"#,
        deep.as_str(),
        anchored.as_str(),
        r#"{"name": "_nested_too_deep", "args": {"body": "k: [[v]]\n"}}"#,
        r#"{"name": "_continues_a_scalar", "args": {"line": "  more text"}}"#,
        r#"{"name": "_continues_a_scalar", "args": {"line": "key: value"}}"#,
        r#"{"name": "_continues_a_scalar", "args": {"line": "- item"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":{"items":["invalid",{"items":[["name",{"items":["page",null,"tag:yaml.org,2002:str"],"~":"tuple"}],["title",{"items":["Q","'","tag:yaml.org,2002:str"],"~":"tuple"}],["desc",{"items":["dé","\"","tag:yaml.org,2002:str"],"~":"tuple"}],["note",{"items":["lit\n","|","tag:yaml.org,2002:str"],"~":"tuple"}],["fold",{"items":["ed\n",">","tag:yaml.org,2002:str"],"~":"tuple"}],["tags",null],["when",{"items":["2026-01-02",null,"tag:yaml.org,2002:str"],"~":"tuple"}]],"~":"map"},{"items":[{"items":[11,"a key is not a scalar","nonscalar_key"],"~":"tuple"}],"~":"tuple"},{"items":[{"items":["name",1],"~":"tuple"},{"items":["title",2],"~":"tuple"},{"items":["desc",3],"~":"tuple"},{"items":["note",4],"~":"tuple"},{"items":["fold",6],"~":"tuple"},{"items":["tags",8],"~":"tuple"},{"items":["when",9],"~":"tuple"},{"items":["",10],"~":"tuple"}],"~":"tuple"},false],"~":"tuple"}}
    {"returned":{"items":["mapping",{"items":[["name",{"items":["a",null,"tag:yaml.org,2002:str"],"~":"tuple"}],["k",null],["l",null]],"~":"map"},{"items":[{"items":[3,"duplicate key 'name' (first at line 2)","duplicate_key"],"~":"tuple"},{"items":[6,"duplicate key 'x' in a nested mapping","duplicate_key"],"~":"tuple"}],"~":"tuple"},{"items":[{"items":["name",1],"~":"tuple"},{"items":["name",2],"~":"tuple"},{"items":["k",3],"~":"tuple"},{"items":["l",6],"~":"tuple"}],"~":"tuple"},true],"~":"tuple"}}
    {"returned":{"items":["invalid",{"items":[],"~":"map"},{"items":[{"items":[2,"did not find expected hexadecimal number","escape"],"~":"tuple"}],"~":"tuple"},{"items":[],"~":"tuple"},false],"~":"tuple"}}
    {"returned":{"items":["nonmapping",{"items":[],"~":"map"},{"items":[{"items":[1,"frontmatter is not a mapping","nonmapping"],"~":"tuple"}],"~":"tuple"},{"items":[],"~":"tuple"},false],"~":"tuple"}}
    {"returned":{"items":["empty",{"items":[],"~":"map"},{"items":[],"~":"tuple"},{"items":[],"~":"tuple"},false],"~":"tuple"}}
    {"returned":[{"items":[4,"did not find expected node content","parse"],"~":"tuple"}]}
    {"returned":[{"items":[3,"key 'name' is an alias of the node at line 2","duplicate_key"],"~":"tuple"}]}
    {"returned":true}
    {"returned":false}
    {"returned":true}
    {"returned":false}
    {"returned":1}
    {"returned":1}
    {"returned":null}
    {"returned":true}
    {"returned":false}
    {"returned":false}
    "#);
    Ok(())
}

/// Checks that the span of a field, its text, its line, the key lines and
/// the end of a block are answered as Python holds them, by the composed key
/// lines and by the line grammar; that the check of a repair answers both
/// verdicts and v1's `IndexError` where v1 splits a key line past its end;
/// and that a block of a megabyte line of node properties is answered as v1
/// answers it.
#[test]
fn a_span_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let properties = "&x ".repeat(500_000);
    let megabyte = format!(r#"---\n<<: {{}}\nk: \"\n{properties}a\"\nname: \"v\"\n---"#);
    let text = format!(
        r#"{{"name": "field_text", "args": {{"frontmatter": "{megabyte}", "key": "name"}}}}"#
    );
    let breaks = format!(
        r#"{{"name": "repair_breaks_frontmatter", "args": {{"before": "{megabyte}", "after": "---\n---"}}}}"#
    );
    let requests = [
        r#"{"name": "_field_span", "args": {"frontmatter": "---\ntitle: \u00e9\nname: a\ndesc: \"two\nlines\"\n...\n---", "key": "desc"}}"#,
        r#"{"name": "_field_span", "args": {"frontmatter": "---\ntags: &t # c\n- x\nname: [\u00e9,\n---", "key": "tags"}}"#,
        r#"{"name": "_field_span", "args": {"frontmatter": "---\ntags: v\n- x\nname: [a,\n---", "key": "tags"}}"#,
        r#"{"name": "_field_span", "args": {"frontmatter": "---\n{name: a}\n---", "key": "name"}}"#,
        r#"{"name": "field_text", "args": {"frontmatter": "---\nname: a\nname: b\n---", "key": "name"}}"#,
        r#"{"name": "field_text", "args": {"frontmatter": "---\nname: a\n---", "key": "desc"}}"#,
        r#"{"name": "field_line", "args": {"frontmatter": "---\nname: a\ndesc: b\n---", "key": "desc"}}"#,
        r#"{"name": "field_line", "args": {"frontmatter": "---\nname: a\n---", "key": "desc"}}"#,
        r#"{"name": "_key_at", "args": {"frontmatter": "---\nname: a\ndesc: b\n---"}}"#,
        r#"{"name": "_key_at", "args": {"frontmatter": "---\njust text\n---"}}"#,
        r#"{"name": "_key_at", "args": {"frontmatter": "---\n{name: a}\n---"}}"#,
        r#"{"name": "_block_end", "args": {"frontmatter": "---\nname: \u00e9\n# c\n...\n# d\n---"}}"#,
        r#"{"name": "repair_breaks_frontmatter", "args": {"before": "---\nname: \"p\ndesc: D.\nx: y\"\n---", "after": "---\nname: N\ndesc: D.\ncreated: C\nupdated: U\n---"}}"#,
        r#"{"name": "repair_breaks_frontmatter", "args": {"before": "---\nname: a\n---", "after": "---\nname: N\ndesc: D.\ncreated: C\nupdated: U\n---"}}"#,
        r#"{"name": "repair_breaks_frontmatter", "args": {"before": "---\n  name: \"v\"\n---", "after": "---\nname: N\n---"}}"#,
        r#"{"name": "repair_breaks_frontmatter", "args": {"before": "---\njust text\n---", "after": "---\nname: [\n---"}}"#,
        r#"{"name": "repair_breaks_frontmatter", "args": {"before": "---\nname: \"v\"", "after": "---\nname: N\n---"}}"#,
        text.as_str(),
        breaks.as_str(),
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":{"items":[21,39],"~":"tuple"}}
    {"returned":{"items":[4,21],"~":"tuple"}}
    {"returned":{"items":[4,12],"~":"tuple"}}
    {"returned":null}
    {"returned":"name: a\n"}
    {"returned":null}
    {"returned":3}
    {"returned":null}
    {"returned":{"items":[[1,"name"],[2,"desc"]],"~":"map"}}
    {"returned":{"items":[],"~":"map"}}
    {"returned":null}
    {"returned":16}
    {"returned":true}
    {"returned":false}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":false}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":"name: \"v\"\n"}
    {"returned":true}
    "#);
    Ok(())
}

/// Checks that a reader of a block's fields answers as Python holds it,
/// through the composed block and through the line grammar: a block scalar
/// with an indentation indicator, a carriage return and a NUL read away, a
/// collection's lines, a bare key, v1's `IndexError` in each reader where a
/// body two byte order marks open names a key line a line early, the unset
/// and the authored `null`, v1's `IndexError` where the line grammar reads
/// the field of a key with a line break, a quoted value and a flow
/// collection over lines, a block scalar cut short or with no body, the
/// controls of a quoted value, a search of a line under each of the three
/// states of its key, the lines of fields and v1's `IndexError` where the
/// lines end above the block, and a text joined into one line. Each answer
/// is v1's.
#[test]
fn a_reader_of_a_field_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r##"{"name": "read_frontmatter_field", "args": {"frontmatter": "---\ndesc: |2\n   x\n  y\n\n---", "key": "desc"}}"##,
        r##"{"name": "read_frontmatter_field", "args": {"frontmatter": "---\ndesc: \"a\\rb\\0c\"\n---", "key": "desc"}}"##,
        r##"{"name": "read_frontmatter_field", "args": {"frontmatter": "---\ntags:\n  - a # c\n  - b\n---", "key": "tags"}}"##,
        r##"{"name": "read_frontmatter_field", "args": {"frontmatter": "---\nname:\n---", "key": "name"}}"##,
        r##"{"name": "read_frontmatter_field", "args": {"frontmatter": "---\n\ufeff\ufeffname: a\n# c\ntags: [x]\n---", "key": "tags"}}"##,
        r##"{"name": "read_frontmatter_name", "args": {"frontmatter": "---\nname: >\n  one\n  two\n---"}}"##,
        r##"{"name": "read_frontmatter_name", "args": {"frontmatter": "---\n\ufeff\ufeffa: b\n# c\nname: [x]\n---"}}"##,
        r##"{"name": "read_frontmatter_title", "args": {"frontmatter": "---\n\ufeff\ufeffa: b\n# c\ntitle: [x]\n---"}}"##,
        r##"{"name": "read_frontmatter_desc", "args": {"frontmatter": "---\n\ufeff\ufeffa: b\n# c\ndesc: [x]\n---"}}"##,
        r##"{"name": "read_frontmatter_category", "args": {"frontmatter": "---\n\ufeff\ufeffa: b\n# c\ncategory: [x]\n---"}}"##,
        r##"{"name": "read_frontmatter_title", "args": {"frontmatter": "---\ntitle: null # c\n---"}}"##,
        r##"{"name": "read_frontmatter_title", "args": {"frontmatter": "---\ntitle: 'null'\n---"}}"##,
        r##"{"name": "read_frontmatter_desc", "args": {"frontmatter": "---\ndesc: Text with: a colon\n  more\n---"}}"##,
        r##"{"name": "read_frontmatter_category", "args": {"frontmatter": "---\ncategory: !!str null\n---"}}"##,
        r##"{"name": "_read_field_lines", "args": {"frontmatter": "---\ndesc: \"two\n  lines\" # c\nname: a\n---", "key": "desc"}}"##,
        r##"{"name": "_read_field_lines", "args": {"frontmatter": "---\ndesc:\n  \"\u00e9 it's\n  done\" # c\n---", "key": "desc"}}"##,
        r##"{"name": "_read_field_lines", "args": {"frontmatter": "---\ntags: [a, \"b # c\",\n  d] # e\n---", "key": "tags"}}"##,
        r##"{"name": "_read_field_lines", "args": {"frontmatter": "---\ndesc: &a |-\n    x\n   y\n---", "key": "desc"}}"##,
        r##"{"name": "_read_field_lines", "args": {"frontmatter": "---\ndesc: > # c\n---", "key": "desc"}}"##,
        r##"{"name": "_read_field_lines", "args": {"frontmatter": "---\ndesc: |", "key": "desc"}}"##,
        r##"{"name": "_is_unset_field", "args": {"frontmatter": "---\ntitle: null\nx: [\n---", "key": "title"}}"##,
        r##"{"name": "_is_unset_field", "args": {"frontmatter": "---\na\nb: x\nx: [\n---", "key": "a\nb"}}"##,
        r##"{"name": "_scalar_fields", "args": {"frontmatter": "---\nname: a\ntags: [b]\ndesc: |\n  c\n---"}}"##,
        r##"{"name": "is_collection_field", "args": {"frontmatter": "---\ntags: [b]\n---", "key": "tags"}}"##,
        r##"{"name": "quoted_controls", "args": {"frontmatter": "---\ndesc: \"a\\tb\\x01\\t\\N\\u2028\"\n---", "key": "desc"}}"##,
        r##"{"name": "comment_cuts_desc", "args": {"frontmatter": "---\ndesc: one\n  # whole line\n  two # c\n---"}}"##,
        r##"{"name": "field_value", "args": {"line": "&a \"na me\": \"v\" # c", "key": "na me"}}"##,
        r##"{"name": "field_value", "args": {"line": "\"na me\": v", "key": null}}"##,
        r##"{"name": "field_value", "args": {"line": "  \"x\" # c", "key": ""}}"##,
        r##"{"name": "field_value", "args": {"line": "name: 'open", "key": null}}"##,
        r##"{"name": "line_keys", "args": {"frontmatter": "---\nname: a\n\"k k\": b\n---"}}"##,
        r##"{"name": "field_line_ranges", "args": {"frontmatter": "---\ndesc: a\n  b\nk k: c\n- d\nname: e\n---", "lines": ["---", "desc: a", "  b", "k k: c", "- d", "name: e", "---", "body"], "fields": ["desc", "name"]}}"##,
        r##"{"name": "field_line_ranges", "args": {"frontmatter": "---\ndesc: a\n---", "lines": ["---"], "fields": ["desc"]}}"##,
        r##"{"name": "join_lines", "args": {"text": " a\n\u3000b \n\nc "}}"##,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":" x\ny"}
    {"returned":"a\nbc"}
    {"returned":"- a - b"}
    {"returned":null}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":"one two"}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":""}
    {"returned":"null"}
    {"returned":"Text with: a colon more"}
    {"returned":"null"}
    {"returned":"two lines"}
    {"returned":"é it's done"}
    {"returned":"[a, \"b # c\", d]"}
    {"returned":"x"}
    {"returned":""}
    {"returned":null}
    {"returned":true}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":{"items":[["name",{"items":["a",null,"tag:yaml.org,2002:str"],"~":"tuple"}],["tags",null],["desc",{"items":["c\n","|","tag:yaml.org,2002:str"],"~":"tuple"}]],"~":"map"}}
    {"returned":true}
    {"returned":[{"items":["U+0009","\\t"],"~":"tuple"},{"items":["U+0001",null],"~":"tuple"},{"items":["U+0085","\\N"],"~":"tuple"},{"items":["U+2028","\\L"],"~":"tuple"}]}
    {"returned":false}
    {"returned":"v"}
    {"returned":"v"}
    {"returned":"\"x\" # c"}
    {"returned":"open"}
    {"returned":{"items":[[2,"name"],[3,"k k"]],"~":"map"}}
    {"returned":{"items":[2,3,6],"~":"set"}}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":"a b  c"}
    "##);
    Ok(())
}

/// Checks that a writer answers as v1 does: a new page's block whose name,
/// stamps and description a plain scalar would misread, and whose description
/// is a literal block, one that states its indentation or a double-quoted
/// scalar; a stamp written over a field of a CRLF block with node properties,
/// a tail comment, a continued line and a comment line below it, with a
/// backslash written as it stands; a stamp added to a block with none, before
/// the field of the key v1 pairs it with or at the end; a field with no value
/// filled in place and one with a value kept; v1's `IndexError` for a field
/// on the last line of a block with no closing fence; and each writer
/// checked, the check finding a block broken, and v1's `IndexError` from
/// the writer and from the check. Each answer is v1's.
#[test]
fn a_writer_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "build_frontmatter", "args": {"name": "yes: no", "created": "2026-01-02T03:04:05Z", "updated": "2026\\01\\02", "desc": "..."}}"#,
        r##"{"name": "build_frontmatter", "args": {"name": "café", "created": "1:30", "updated": "# x", "desc": "\n  first\t\nsecond "}}"##,
        r#"{"name": "build_frontmatter", "args": {"name": "x", "created": "c", "updated": "u", "desc": "one\ntwo"}}"#,
        r#"{"name": "build_frontmatter", "args": {"name": "x", "created": "c", "updated": "u", "desc": "one\ntwo\u0085"}}"#,
        r#"{"name": "restamp_updated", "args": {"frontmatter": "---\r\nname: a\r\nupdated: &u !!str 2026 # kept\r\n  continued\r\n  # below\r\n---\r", "now": "2026\\n01"}}"#,
        r#"{"name": "restamp_updated", "args": {"frontmatter": "---\nname: é\n---", "now": "it's"}}"#,
        r#"{"name": "restamp", "args": {"frontmatter": "---\ncreated: \"a # b\" # c\nname: x\n---", "key": "created", "now": "null"}}"#,
        r#"{"name": "restamp", "args": {"frontmatter": "---\nname: a\nupdated:", "key": "updated", "now": "x"}}"#,
        r#"{"name": "restamp_updated", "args": {"frontmatter": "---\nname: a\nupdated:", "now": "x"}}"#,
        r#"{"name": "_fill_stamp", "args": {"frontmatter": "---\nname: a\ncreated: &c '' # why\n# note\nupdated: u\n---", "key": "created", "now": "2026-01-02", "before": "updated"}}"#,
        r#"{"name": "_fill_stamp", "args": {"frontmatter": "---\nname: a\nupdated: u\n---", "key": "created", "now": "2026-01-02", "before": "updated"}}"#,
        r#"{"name": "_fill_stamp", "args": {"frontmatter": "---\nname: a\ncreated: v\n  w\n---", "key": "created", "now": "2026-01-02", "before": null}}"#,
        r#"{"name": "_fill_stamp", "args": {"frontmatter": "---\r\nname: a\r\ncreated:\r\n---\r", "key": "created", "now": "2026-01-02", "before": null}}"#,
        r#"{"name": "build_frontmatter_checked", "args": {"name": "x", "created": "c", "updated": "u", "desc": "..."}}"#,
        r#"{"name": "restamp_updated_checked", "args": {"frontmatter": "---\nname: n\ndesc: d\ncreated: c\nupdated: \"u\n---", "now": "x"}}"#,
        r#"{"name": "restamp_checked", "args": {"frontmatter": "---\nname: n\ndesc: d\ncreated: c\nupdated: u\n---", "key": "updated", "now": "x"}}"#,
        r#"{"name": "_fill_stamp_checked", "args": {"frontmatter": "---\n  name: \"v\"\n---", "key": "created", "now": "x", "before": null}}"#,
        r#"{"name": "_fill_stamp_checked", "args": {"frontmatter": "---\nname: a\ncreated:", "key": "created", "now": "x", "before": null}}"#,
        r#"{"name": "restamp_checked", "args": {"frontmatter": "---\n? name\n: \"v\"\n---", "key": "updated", "now": "x"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":"---\nname: 'yes: no'\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026\\01\\02\n---"}
    {"returned":"---\nname: café\ndesc: |2\n\n    first\n  second\ntags: []\nsources: []\ncreated: 1:30\nupdated: '# x'\n---"}
    {"returned":"---\nname: x\ndesc: |\n  one\n  two\ntags: []\nsources: []\ncreated: c\nupdated: u\n---"}
    {"returned":"---\nname: x\ndesc: \"one\\ntwo\\N\"\ntags: []\nsources: []\ncreated: c\nupdated: u\n---"}
    {"returned":"---\r\nname: a\r\nupdated: &u !!str 2026\\n01 # kept\r\n  # below\r\n---\r"}
    {"returned":"---\nname: é\nupdated: it's\n---"}
    {"returned":"---\ncreated: null # c\nname: x\n---"}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":"---\nname: a\ncreated: &c 2026-01-02 # why\n# note\nupdated: u\n---"}
    {"returned":"---\nname: a\ncreated: 2026-01-02\nupdated: u\n---"}
    {"returned":"---\nname: a\ncreated: v\n  w\n---"}
    {"returned":"---\r\nname: a\r\ncreated: 2026-01-02\n---\r"}
    {"returned":["---\nname: x\ndesc: ...\ntags: []\nsources: []\ncreated: c\nupdated: u\n---",false]}
    {"returned":["---\nname: n\ndesc: d\ncreated: c\nupdated: x\n---",false]}
    {"returned":["---\nname: n\ndesc: d\ncreated: c\nupdated: x\n---",false]}
    {"returned":["---\n  name: \"v\"\ncreated: x\n---",true]}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"IndexError","text":"list index out of range"}
    "#);
    Ok(())
}

/// Checks that a writer of the repair answers as v1 does: a block that keeps
/// its last newlines keeping the blank lines before the next field and dropping
/// the strays, a line of white space past a body whose indentation a digit
/// states, an open quote and an open flow collection keeping theirs, an item
/// that keeps its last newlines; a repair that drops the byte order marks that
/// open lines, refreshes a block scalar's name with the comment at column 0
/// kept, fills a blank `desc`, removes an unset title with its comments and the
/// unset category before one with a value; a name and a `desc` added, a plain
/// name's tail comment and comment lines kept and a quoted empty `desc` filled,
/// a `desc` of node properties alone filled behind them; v1's `IndexError` for
/// a field on the last line of a block with no closing fence; the repair
/// checked and as a planner checks and writes it, with the findings of the
/// block given and of the block written and whether a planner repairs it, and
/// the `IndexError` of the repair; in a closed block whose body a line of
/// byte order marks opens, so that a strict reader names each key line at
/// the line above it, v1's `IndexError` from the repair, from its check and
/// from the restamp, and the field above the name written over (the answer
/// holds the two marks the repair leaves, unescaped); an empty block, which
/// no planner repairs; an aliased block kept as it is, a preamble,
/// a key outside the grammar and the end of a document kept in place, and the
/// keys of a block a strict reader rejects ordered by the line grammar; and a
/// title kept, `null` quoted under a name with comments and the placeholder at
/// the end of a block with no name. Each answer is v1's.
#[test]
fn a_writer_of_the_repair_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "strip_blank_lines", "args": {"frontmatter": "---\na: |+\n  x\n\n\nb: 1\n\n---"}}"#,
        r#"{"name": "strip_blank_lines", "args": {"frontmatter": "---\na: |2\n   x\n     \nb: 1\n---"}}"#,
        r#"{"name": "strip_blank_lines", "args": {"frontmatter": "---\na: \"open\n\n  more\"\n\nb: [x,\n\n y]\n\nc: &p !t >-\n  z\n\n  w\n---"}}"#,
        r#"{"name": "strip_blank_lines", "args": {"frontmatter": "---\n- k: |+\n    v\n\n- j\n---\n\n"}}"#,
        r#"{"name": "strip_blank_lines_checked", "args": {"frontmatter": "---\nname: n\n\ndesc: d\n---"}}"#,
        r#"{"name": "repair_frontmatter", "args": {"frontmatter": "\ufeff---\n\ufeffname: |\n  old\n  # content\n# kept\ndesc:\ntitle: null # t\n  # tc\ncategory:\ncategory: real\n---", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repair_frontmatter", "args": {"frontmatter": "---\nk: v\n---", "name": "n", "now": "x", "title": true, "category": true, "order": false}}"#,
        r#"{"name": "repair_frontmatter", "args": {"frontmatter": "---\nname: old # tail\n  # below\n  more\ndesc: '' # d\n---", "name": "n", "now": "x", "title": false, "category": false, "order": false}}"#,
        r#"{"name": "repair_frontmatter", "args": {"frontmatter": "---\nname: a\ndesc: &d !t\n---", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repair_frontmatter", "args": {"frontmatter": "---\nk: v\nname:", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repair_frontmatter_checked", "args": {"frontmatter": "---\nk: v\n\nname: a\n---", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "---\nk: v\n\nname: a\n---", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "---\nname: [\n---", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "---\nk: v\ndesc:", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "---\n{name: \"v\"}\n---", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "---\n\ufeff\ufeff\ufeff\nname: a\n---", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "---\n\ufeff\ufeff\nname: \"a\"\n---", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "---\n\ufeff\ufeff\ufeff\nk: v\nname: a\n  # see: note\ndesc: d\ncreated: c\n  # note: x\nupdated: u\n---", "name": "a", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "---\n\ufeff\ufeff\ufeff\nname: n\ndesc: d\ncreated: c\n  more\nupdated: u\ntitle: |0\n---", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "---\n\ufeff\ufeff\ufeff\nname: n\ndesc: d\ncreated: c\n  more\nupdated: u\ntitle: |0\n---", "name": "n", "now": "x", "title": true, "category": true, "order": false}}"#,
        r#"{"name": "repaired", "args": {"frontmatter": "", "name": "n", "now": "x", "title": true, "category": true, "order": true}}"#,
        r#"{"name": "order_frontmatter", "args": {"frontmatter": "---\nupdated: &u x\nname: *u\n---"}}"#,
        r#"{"name": "order_frontmatter", "args": {"frontmatter": "---\n# pre\nzeta: 1\n\"a b\": 2\nupdated: u\nname: n\n...\n# end\n---"}}"#,
        r#"{"name": "order_frontmatter", "args": {"frontmatter": "---\nk: [\nname: n\n---"}}"#,
        r#"{"name": "order_frontmatter_checked", "args": {"frontmatter": "---\ncreated: c\nname: \"a\nb: x\"\n---"}}"#,
        r#"{"name": "seed_frontmatter_title", "args": {"frontmatter": "---\nname: n\ntitle: t\n---", "title": "x"}}"#,
        r#"{"name": "seed_frontmatter_title", "args": {"frontmatter": "---\nname: n # c\n  # d\nk: v\n---", "title": "null"}}"#,
        r#"{"name": "seed_frontmatter_title", "args": {"frontmatter": "---\nk: v\n---", "title": null}}"#,
        r#"{"name": "seed_frontmatter_title_checked", "args": {"frontmatter": "---\nname: n\n---", "title": "yes: no"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":"---\na: |+\n  x\n\n\nb: 1\n---"}
    {"returned":"---\na: |2\n   x\n     \nb: 1\n---"}
    {"returned":"---\na: \"open\n\n  more\"\nb: [x,\n\n y]\nc: &p !t >-\n  z\n\n  w\n---"}
    {"returned":"---\n- k: |+\n    v\n\n- j\n---\n\n"}
    {"returned":["---\nname: n\ndesc: d\n---",true]}
    {"returned":"---\nname: n\n# kept\ndesc: ...\n# t\n# tc\ncategory: real\ncreated: x\nupdated: x\n---"}
    {"returned":"---\nk: v\nname: n\ndesc: ...\ncreated: x\nupdated: x\n---"}
    {"returned":"---\nname: n # tail\n  # below\ndesc: ... # d\ncreated: x\nupdated: x\n---"}
    {"returned":"---\nname: n\ndesc: &d !t ...\ncreated: x\nupdated: x\n---"}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":["---\nname: n\ndesc: ...\nk: v\ncreated: x\nupdated: x\n---",false]}
    {"returned":["---\nname: n\ndesc: ...\nk: v\ncreated: x\nupdated: x\n---",false,[],[],true]}
    {"returned":["---\nname: n\ndesc: ...\ncreated: x\nupdated: x\n---",false,[{"items":[2,"did not find expected node content","parse"],"~":"tuple"}],[],true]}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":["---\n{name: \"v\"}\nname: n\ndesc: ...\ncreated: x\nupdated: x\n---",true,[],[{"items":[3,"did not find expected <document start>","parse"],"~":"tuple"}],false]}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":["---\n﻿﻿\nname: a\n  # see: note\ndesc: d\ncreated: c\n  # note: x\nupdated: u\n---",false,[],[],true]}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":["name: n\ndesc: ...\ncreated: x\nupdated: x\n",false,[],[],false]}
    {"returned":"---\nupdated: &u x\nname: *u\n---"}
    {"returned":"---\n# pre\nname: n\nzeta: 1\n\"a b\": 2\nupdated: u\n...\n# end\n---"}
    {"returned":"---\nname: n\nk: [\n---"}
    {"returned":["---\nname: \"a\nb: x\"\ncreated: c\n---",true]}
    {"returned":"---\nname: n\ntitle: t\n---"}
    {"returned":"---\nname: n # c\n  # d\ntitle: 'null'\nk: v\n---"}
    {"returned":"---\nk: v\ntitle: null\n---"}
    {"returned":["---\nname: n\ntitle: 'yes: no'\n---",true]}
    "#);
    Ok(())
}

/// Checks that a function of an index or of a page answers as v1 does: a
/// block closed by a fence with white space after it and not by an indented
/// one, v1's empty block and line 0 for none, a row escaped by a formatter
/// and padded with a unit separator, read and not read exactly, a heading,
/// prose and blank lines inside a description, an index whose delimiter a
/// thematic break stands for, a row the reader leaves alone, and a request
/// the probe does not take for v1's flag `repair` cleared, which no caller
/// of v1 clears, and for rows given as no list of tuples of three. Each
/// answer is v1's.
#[test]
fn an_index_or_page_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r##"{"name": "extract_frontmatter", "args": {"lines": ["---", "a: b", "  ---", "--- ", "body"]}}"##,
        r##"{"name": "extract_frontmatter", "args": {"lines": ["---", "a: b"]}}"##,
        r##"{"name": "extract_frontmatter", "args": {"lines": []}}"##,
        r##"{"name": "match_link_row", "args": {"line": "\u001f\\[\\[a\\_b|c]]: d \u001f", "repair": true}}"##,
        r##"{"name": "match_link_row", "args": {"line": "\u001f\\[\\[a\\_b|c]]: d \u001f", "repair": false}}"##,
        r##"{"name": "match_link_row", "args": {"line": "[\\[a|b]]: c", "repair": true}}"##,
        r##"{"name": "match_link_row", "args": {"line": "[[a|[cat] b]]", "repair": true}}"##,
        r##"{"name": "parse_index", "args": {"text": "---\nname: a\n---\nprose\n\n# A\n\n[[a|b]]: c\n\n\nmore\n\n[[d|e]]\n*** \n\nuser\n", "delimiter": "***"}}"##,
        r##"{"name": "parse_index", "args": {"text": "# A\n\n\\[\\[a|b]]: c\nmore\n---\n\nrest\n", "delimiter": "***"}}"##,
        r##"{"name": "reclaim_link_run", "args": {"body": ["[[a|b]]: c", "more", "", "x"]}}"##,
        r##"{"name": "render_index", "args": {"heading": "A", "frontmatter": "---\n---", "links": [{"~": "tuple", "items": ["..", "..", "p"]}, {"~": "tuple", "items": ["a", "b", ""]}], "user_content": "u", "delimiter": "***"}}"##,
        r##"{"name": "escape_desc", "args": {"desc": "first\n  ***  \n\\[[a|b]]: c\n[\\[a|b]]", "delimiter": "***"}}"##,
        r##"{"name": "parse_page", "args": {"text": "---\na: b\n---"}}"##,
        r##"{"name": "parse_page", "args": {"text": "no block\n---\n"}}"##,
        r##"{"name": "body_words", "args": {"text": "---\na: b\n---\nOne two　three\u001ffour"}}"##,
        r##"{"name": "render_page", "args": {"frontmatter": "---\n---", "content": ""}}"##,
        r##"{"name": "render_index", "args": {"heading": "A", "frontmatter": "", "links": [{"~": "tuple", "items": ["a", "b"]}], "user_content": "", "delimiter": "***"}}"##,
        r##"{"name": "render_index", "args": {"heading": "A", "frontmatter": "", "links": ["a"], "user_content": "", "delimiter": "***"}}"##,
        r##"{"name": "render_index", "args": {"heading": "A", "frontmatter": "", "links": "a", "user_content": "", "delimiter": "***"}}"##,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":{"items":["---\na: b\n  ---\n--- ",4],"~":"tuple"}}
    {"returned":{"items":["",0],"~":"tuple"}}
    {"returned":{"items":["",0],"~":"tuple"}}
    {"returned":{"items":["a_b","c","d"],"~":"tuple"}}
    {"invalid":"the argument for `repair` is not true, as every caller of v1 sets it"}
    {"returned":null}
    {"returned":{"items":["a","[cat] b",""],"~":"tuple"}}
    {"returned":{"items":["---\nname: a\n---",[{"items":["a","b","c\n\n\nmore"],"~":"tuple"},{"items":["d","e",""],"~":"tuple"}],"prose\n\nuser"],"~":"tuple"}}
    {"returned":{"items":["",[{"items":["a","b","c\nmore"],"~":"tuple"}],"rest"],"~":"tuple"}}
    {"returned":{"items":[[{"items":["a","b","c\nmore"],"~":"tuple"}],["x"]],"~":"tuple"}}
    {"returned":"---\n---\n\n# A\n\n[[..|..]]\n\n[[a|b]]: ...\n\n***\n\nu\n"}
    {"returned":"first\n  \\***  \n[\\[[a|b]]: c\n[\\[a|b]]"}
    {"returned":{"items":["---\na: b\n---",""],"~":"tuple"}}
    {"returned":{"items":["","no block\n---\n"],"~":"tuple"}}
    {"returned":4}
    {"returned":"---\n---\n"}
    {"invalid":"the argument for `links` is not a list of tuples of a target, a label and a description"}
    {"invalid":"the argument for `links` is not a list of tuples of strings"}
    {"invalid":"the argument for `links` is not a list of tuples of strings"}
    "##);
    Ok(())
}

/// Checks that a mask, the heading of a page and a scan of lint answer as
/// v1 does: a fence closed only by a run as long, one left open, a span
/// across a line and runs of another length inside one, a comment left open,
/// indented code after a tab and inside a list, a heading behind a fence and
/// one too far indented, regions that nest and dangle, a set of lines in the
/// order of its JSON text, a marker under a line a fence blanked, v1's
/// `IndexError` where the masked text runs past the raw one, and control
/// characters by their code points. Each answer is v1's.
#[test]
fn a_markdown_or_scan_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r##"{"name": "mask_code", "args": {"text": "```\n# in\n~~~\n```` \nb `c\nd` e ``f` g"}}"##,
        r##"{"name": "mask_code", "args": {"text": "~~~\n```\nnever closed"}}"##,
        r##"{"name": "mask_comments", "args": {"text": "keep <!-- a\nb --> keep <!-- open"}}"##,
        r##"{"name": "mask_indented_code", "args": {"text": "para\n\n\tcode\n  \n    more\nback\n- item\n\n    still the list"}}"##,
        r##"{"name": "find_heading", "args": {"text": "```\n# not\n```\n   # `Title`"}}"##,
        r##"{"name": "find_heading", "args": {"text": "    # too far\n#Title"}}"##,
        r##"{"name": "replace_heading", "args": {"content": "~~~\n# not\n~~~\n# Old\n# Second", "name": "New"}}"##,
        r##"{"name": "parse_regions", "args": {"masked": "<!-- start: no-lint -->\n<!-- start: a -->\n<!-- end: no-lint -->\n<!-- start: a -->\n<!-- end: a -->\n<!-- end: b -->\n<!-- start: no-lint -->\n<!-- end: no-lint -->\n<!-- start: c -->"}}"##,
        r##"{"name": "no_lint_lines", "args": {"masked": "a\na\na\na\na\na\na\na\n<!-- start: no-lint -->\nb\n<!-- end: no-lint -->"}}"##,
        r##"{"name": "escaped_wikilink_lines", "args": {"masked": "\\[\\[a|b]]\n[\\[a|b]]\nx \\[[y"}}"##,
        r##"{"name": "hyphen_dangle_lines", "args": {"masked": "twenty-\nclass\nthirty- \nand more\nn\u00b2-\n  x"}}"##,
        r##"{"name": "wrapped_marker_lines", "args": {"masked": "prose\n- wrapped\n\n- list\n  - nested\n * item\ntext\n - mark", "text": "prose\n- wrapped\n```\n- list\n  - nested\n * item\ntext\n`a` - mark"}}"##,
        r##"{"name": "wrapped_marker_lines", "args": {"masked": "prose\n\n", "text": "prose"}}"##,
        r##"{"name": "control_characters", "args": {"text": "a\fb\n\tok\n\u0001\u007f"}}"##,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":"\n\n\n\nb \n e ``f` g"}
    {"returned":"\n\n"}
    {"returned":"keep \n keep <!-- open"}
    {"returned":"para\n\n\n  \n\nback\n- item\n\n    still the list"}
    {"returned":{"items":[3,"`Title`"],"~":"tuple"}}
    {"returned":null}
    {"returned":"~~~\n# not\n~~~\n# New\n# Second"}
    {"returned":{"items":[{"items":[["no-lint",[{"items":[1,3],"~":"tuple"},{"items":[7,8],"~":"tuple"}]]],"~":"map"},["Nested '<!-- start: a -->' (line 4)","Dangling '<!-- end: b -->' (line 6)","Dangling '<!-- start: c -->' (line 9)"]],"~":"tuple"}}
    {"returned":{"items":[10,11,9],"~":"set"}}
    {"returned":[1,3]}
    {"returned":[1,5]}
    {"returned":[2]}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":[{"items":[1,"U+000C"],"~":"tuple"},{"items":[3,"U+0001"],"~":"tuple"},{"items":[3,"U+007F"],"~":"tuple"}]}
    "##);
    Ok(())
}

/// Checks that the events of a YAML text are each listed as the oracle's
/// loader lists them, with code-point indexes past a byte order mark, and
/// that an error, or a tag or directive prefix that is no UTF-8, ends the
/// list in place of the event the reader does not give.
#[test]
fn yaml_events_are_listed_as_the_oracles_loader_lists_them() -> TestResult {
    let sandbox = Sandbox::new()?;
    let texts = [
        r#"%YAML 1.1\n%TAG !e! tag:e,2000:\n--- !e!x &a\n- *a\n- 'q'\n- \"\\x41\"\n- |\n  l\n- >\n  f\n- {k: [v]}\n...\n"#,
        r#"\ufeff\u00e9: \u0001"#,
        r#"a: [b"#,
        r#"%YAML 1.3\n---\n"#,
        r#"%TAG !e! tag:%C0%80\n--- a\n"#,
        r#"!<%C0%80> [a]"#,
        r#"!<%C0%80> {a: b}"#,
    ];
    let requests: Vec<String> = texts
        .iter()
        .map(|text| format!(r#"{{"name": "yaml_events", "args": {{"text": "{text}"}}}}"#))
        .collect();
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[34,2,3],true,[1,1],[["!e!","tag:e,2000:"]]],["SequenceStartEvent",[35,2,4],[43,3,0],"a","tag:e,2000:x",false,false],["AliasEvent",[45,3,2],[47,3,4],"a"],["ScalarEvent",[50,4,2],[53,4,5],null,null,[false,true],"'","q"],["ScalarEvent",[56,5,2],[62,5,8],null,null,[false,true],"\"","A"],["ScalarEvent",[65,6,2],[71,8,0],null,null,[false,true],"|","l\n"],["ScalarEvent",[73,8,2],[79,10,0],null,null,[false,true],">","f\n"],["MappingStartEvent",[81,10,2],[82,10,3],null,null,true,true],["ScalarEvent",[82,10,3],[83,10,4],null,null,[true,false],"","k"],["SequenceStartEvent",[85,10,6],[86,10,7],null,null,true,true],["ScalarEvent",[86,10,7],[87,10,8],null,null,[true,false],"","v"],["SequenceEndEvent",[87,10,8],[88,10,9]],["MappingEndEvent",[88,10,9],[89,10,10]],["SequenceEndEvent",[90,11,0],[90,11,0]],["DocumentEndEvent",[90,11,0],[93,11,3],true],["StreamEndEvent",[94,12,0],[94,12,0]]]}
    {"returned":[["ReaderError","control characters are not allowed",7,1]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[0,0,0],false,null,null],["MappingStartEvent",[0,0,0],[0,0,0],null,null,true,false],["ScalarEvent",[0,0,0],[1,0,1],null,null,[true,false],"","a"],["SequenceStartEvent",[3,0,3],[4,0,4],null,null,true,true],["ScalarEvent",[4,0,4],[5,0,5],null,null,[true,false],"","b"],["ParserError","did not find expected ',' or ']'",[5,1,0],"while parsing a flow sequence",[3,0,3]]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["ParserError","found incompatible YAML document",[0,0,0],null,null]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["UnicodeDecodeError",[116,97,103,58,192,128],4,5]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[0,0,0],false,null,null],["UnicodeDecodeError",[192,128],0,1]]}
    {"returned":[["StreamStartEvent",[0,0,0],[0,0,0]],["DocumentStartEvent",[0,0,0],[0,0,0],false,null,null],["UnicodeDecodeError",[192,128],0,1]]}
    "#);
    Ok(())
}

/// Checks the answers of the pattern functions, in the forms the spec
/// states: a match as the spans of its groups in code points with its named
/// groups, Python's lists, a tuple for each match of a pattern with two
/// groups, Python's error where Python raises, and a refusal of a construct
/// outside the supported set.
#[test]
fn a_pattern_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let digits = "1".repeat(4_301);
    let requests = [
        r#"{"name": "re_search", "args": {"pattern": "(?P<w>\\w+)(x)?", "flags": "", "text": "é n²"}}"#,
        r#"{"name": "re_match", "args": {"pattern": "b", "flags": "i", "text": "Ba"}}"#,
        r#"{"name": "re_fullmatch", "args": {"pattern": "a|ab", "flags": "", "text": "ab"}}"#,
        r#"{"name": "re_finditer", "args": {"pattern": "\\b", "flags": "", "text": "a b"}}"#,
        r#"{"name": "re_findall", "args": {"pattern": "(a)(b)?", "flags": "", "text": "aab"}}"#,
        r#"{"name": "re_split", "args": {"pattern": "(-)|x", "flags": "", "text": "a-bxc"}}"#,
        r#"{"name": "re_sub", "args": {"pattern": "x*", "flags": "", "text": "abxd", "repl": "-"}}"#,
        r#"{"name": "re_sub", "args": {"pattern": "a", "flags": "", "text": "a", "repl": "\\g<nope>"}}"#,
        r#"{"name": "re_findall", "args": {"pattern": "^\\w.", "flags": "msx", "text": "ab\ncd"}}"#,
        r#"{"name": "re_sub", "args": {"pattern": "(", "flags": "", "text": "a", "repl": "-"}}"#,
        r#"{"name": "re_sub", "args": {"pattern": "a", "flags": "", "text": "a", "repl": "\\q"}}"#,
        r#"{"name": "re_escape", "args": {"text": "a.b c"}}"#,
        r#"{"name": "re_search", "args": {"pattern": "a**", "flags": "", "text": "a"}}"#,
        r#"{"name": "re_search", "args": {"pattern": "a*+", "flags": "", "text": "a"}}"#,
        r#"{"name": "re_search", "args": {"pattern": "a", "flags": "u", "text": "a"}}"#,
        &format!(
            r#"{{"name": "re_search", "args": {{"pattern": "a{{{digits}}}", "flags": "", "text": "a"}}}}"#
        ),
        &format!(
            r#"{{"name": "re_sub", "args": {{"pattern": "a", "flags": "", "text": "a", "repl": "\\g<{digits}>"}}}}"#
        ),
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[[[0,1],[0,1],null],[["w",[0,1]]]]}
    {"returned":[[[0,1]],[]]}
    {"returned":[[[0,2]],[]]}
    {"returned":[[[[0,0]],[]],[[[1,1]],[]],[[[2,2]],[]],[[[3,3]],[]]]}
    {"returned":[{"items":["a",""],"~":"tuple"},{"items":["a","b"],"~":"tuple"}]}
    {"returned":["a","-","b",null,"c"]}
    {"returned":"-a-b--d-"}
    {"raised":"IndexError","text":"unknown group name 'nope'"}
    {"returned":["ab","cd"]}
    {"raised":"PatternError","text":"missing ), unterminated subpattern at position 0"}
    {"raised":"PatternError","text":"bad escape \\q at position 0"}
    {"returned":"a\\.b\\ c"}
    {"raised":"PatternError","text":"multiple repeat at position 2"}
    {"refused":"unsupported construct: possessive quantifier"}
    {"invalid":"the argument for `flags` is not letters of i, m, s and x"}
    {"raised":"ValueError","text":"Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit"}
    {"raised":"ValueError","text":"Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit"}
    "#);
    Ok(())
}

/// Checks the answers about a pattern a user wrote: the lines its hints
/// print, then whether it finds each text and is the whole of it; the hint
/// lines alone, in their order, where Python does not compile the pattern;
/// a refusal of groups nested deeper than the gateway compiles; one of a
/// text the backtracking engine runs out of its stack on, where Python
/// answers; and the `ValueError` of a number longer than Python's `int`
/// reads, which v1 lets through, before any hint line, whether the compile
/// under no flag or under the flags of the request meets it.
#[test]
fn a_users_pattern_is_answered_with_its_hints_and_verdicts() -> TestResult {
    let sandbox = Sandbox::new()?;
    let deep = format!("{}a{}", "(".repeat(21), ")".repeat(21));
    let long = "a".repeat(1_000_000);
    let digits = "1".repeat(4_301);
    let requests = [
        r#"{"name": "regex_verdict", "args": {"pattern": "[[a]|b", "flags": "i", "texts": ["A", "xb", "ab"]}}"#,
        r#"{"name": "regex_verdict", "args": {"pattern": "[ --a][[a](", "flags": "", "texts": ["a"]}}"#,
        &format!(
            r#"{{"name": "regex_verdict", "args": {{"pattern": "{deep}", "flags": "", "texts": []}}}}"#
        ),
        r#"{"name": "regex_verdict", "args": {"pattern": "a", "flags": "", "texts": "a"}}"#,
        &format!(
            r#"{{"name": "regex_verdict", "args": {{"pattern": "(?:(?=a)a)*b", "flags": "", "texts": ["{long}"]}}}}"#
        ),
        &format!(
            r#"{{"name": "regex_verdict", "args": {{"pattern": "[[a]a{{{digits}}}", "flags": "", "texts": ["a"]}}}}"#
        ),
        &format!(
            r##"{{"name": "regex_verdict", "args": {{"pattern": "#)\na{{{digits}}}", "flags": "x", "texts": ["a"]}}}}"##
        ),
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[["An unescaped '[[' opens a character class; match a wikilink with '\\[\\['."],[[true,true,true],[true,true,false],[true,true,false]]]}
    {"returned":[["An unescaped '[[' opens a character class; match a wikilink with '\\[\\['.","A doubled '--', '&&', '~~' or '||' inside a character class is not a set operation; escape each character to match it as written."],null]}
    {"refused":"unsupported construct: groups nested too deep"}
    {"invalid":"the argument for `texts` is not a list of strings"}
    {"refused":"the backtracking engine ran out of its stack: Error executing regex: Max stack size exceeded for backtracking"}
    {"raised":"ValueError","text":"Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit"}
    {"raised":"ValueError","text":"Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit"}
    "#);
    Ok(())
}

/// Checks the answers of Python's `str`, `repr` and codec in the forms the
/// spec states: a text, a list or a truth value as Python returns it, the
/// slice of a text in code points, the text of a read of bytes given as
/// integers, Python's error where a read raises, and a request the probe
/// does not take for each argument of the wrong type.
#[test]
fn a_text_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "split_lines", "args": {"text": "a\r\nb\fc\n"}}"#,
        r#"{"name": "str_strip", "args": {"text": " \u00a0a b\u3000", "chars": null}}"#,
        r#"{"name": "str_strip", "args": {"text": "xyaxy", "chars": "yx"}}"#,
        r#"{"name": "str_lstrip", "args": {"text": "\u001fa ", "chars": null}}"#,
        r#"{"name": "str_rstrip", "args": {"text": "/a//", "chars": "/"}}"#,
        r#"{"name": "str_split", "args": {"text": " a\u001cb\u0085 c "}}"#,
        r#"{"name": "str_splitlines", "args": {"text": "a\u000bb\r\n\u001dc"}}"#,
        r#"{"name": "str_expandtabs", "args": {"text": "a\tb\n\tc", "tabsize": 4}}"#,
        r#"{"name": "str_lower", "args": {"text": "ΑΣ ΣΑ Σ"}}"#,
        r#"{"name": "str_casefold", "args": {"text": "Straße"}}"#,
        r#"{"name": "str_isalpha", "args": {"text": "é²"}}"#,
        r#"{"name": "str_isalnum", "args": {"text": "é²"}}"#,
        r#"{"name": "str_isidentifier", "args": {"text": "_é1"}}"#,
        r#"{"name": "str_isprintable", "args": {"text": "a\u00a0"}}"#,
        r#"{"name": "textwrap_dedent", "args": {"text": "  a\n \u000b\n  b\n"}}"#,
        r#"{"name": "str_len", "args": {"text": "héllo"}}"#,
        r#"{"name": "str_slice", "args": {"text": "héllo", "start": 1, "stop": 3}}"#,
        r#"{"name": "str_slice", "args": {"text": "héllo", "start": 3, "stop": 1}}"#,
        r#"{"name": "py_repr", "args": {"text": "it's \"q\" \\ \u0007 \u00ad \udbc0\udc00"}}"#,
        r#"{"name": "read_text", "args": {"data": [97, 13, 10, 195, 169, 13]}}"#,
        r#"{"name": "read_text", "args": {"data": [97, 255]}}"#,
        r#"{"name": "read_text", "args": {"data": [97, 240, 159, 65]}}"#,
        r#"{"name": "read_text", "args": {"data": [97, 240, 159, 152]}}"#,
        r#"{"name": "decode_replace", "args": {"data": [97, 240, 159, 65, 255]}}"#,
        r#"{"name": "os_strerror", "args": {"errno": 2}}"#,
        r#"{"name": "os_error", "args": {"errno": 2, "filename": "a b"}}"#,
        r#"{"name": "str_strip", "args": {"text": "a", "chars": 1}}"#,
        r#"{"name": "read_text", "args": {"data": [256]}}"#,
        r#"{"name": "read_text", "args": {"data": 1}}"#,
        r#"{"name": "os_strerror", "args": {"errno": 2147483648}}"#,
        r#"{"name": "str_expandtabs", "args": {"text": "a", "tabsize": -1}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":["a\r","b\fc"]}
    {"returned":"a b"}
    {"returned":"a"}
    {"returned":"a "}
    {"returned":"/a"}
    {"returned":["a","b","c"]}
    {"returned":["a","b","","c"]}
    {"returned":"a   b\n    c"}
    {"returned":"ας σα σ"}
    {"returned":"strasse"}
    {"returned":false}
    {"returned":true}
    {"returned":true}
    {"returned":false}
    {"returned":"a\n\nb\n"}
    {"returned":5}
    {"returned":"él"}
    {"returned":""}
    {"returned":"'it\\'s \"q\" \\\\ \\x07 \\xad \\U00100000'"}
    {"returned":"a\né\n"}
    {"raised":"UnicodeDecodeError","text":"'utf-8' codec can't decode byte 0xff in position 1: invalid start byte"}
    {"raised":"UnicodeDecodeError","text":"'utf-8' codec can't decode bytes in position 1-2: invalid continuation byte"}
    {"raised":"UnicodeDecodeError","text":"'utf-8' codec can't decode bytes in position 1-3: unexpected end of data"}
    {"returned":"a�A�"}
    {"returned":"No such file or directory"}
    {"returned":"[Errno 2] No such file or directory: 'a b'"}
    {"invalid":"the argument for `chars` is not a string or null"}
    {"invalid":"the argument for `data` is not a list of bytes"}
    {"invalid":"the argument for `data` is not a list of bytes"}
    {"invalid":"the argument for `errno` is not an integer of 32 bits"}
    {"invalid":"the argument for `tabsize` is not a count"}
    "#);
    Ok(())
}

/// Checks the answers of Python's `json` and float text in the forms the
/// spec states: a value v1's strict reader reads, with an integer past 64
/// bits, as JSON text; each refusal in v1's order and words and a syntax
/// error in the scanner's; the `repr` of what `json.loads` reads; the text
/// `json.dumps` writes under two sets of options; the error of an integer
/// past Python's digit limit and a syntax error of the plain reader, and a
/// refusal of each text it does not hold; a float given as `float.hex`
/// writes it; and a request the probe does not take for each argument of the
/// wrong type.
#[test]
fn a_json_or_float_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let digits = format!(
        r#"{{"name": "json_repr", "args": {{"text": "{}"}}}}"#,
        "1".repeat(4_301)
    );
    let deep = format!(
        r#"{{"name": "json_dumps", "args": {{"text": "{}{}", "indent": null, "sort_keys": false, "ensure_ascii": true}}}}"#,
        "[".repeat(513),
        "]".repeat(513)
    );
    let requests = [
        r#"{"name": "strict_loads", "args": {"text": "{\"a\": [1, 2.5, -0, -0.0, 1e16, 123456789012345678901234567890]}"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "[NaN]"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "{\"a\": 1, \"a\": 2}"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "[\"\\ud800\", 1e400]"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "[\"\\ud800\"]"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "[1,]"}}"#,
        r#"{"name": "strict_loads", "args": {"text": "\"é\\x\""}}"#,
        r#"{"name": "json_repr", "args": {"text": "[NaN, -Infinity, 1e400, -0.0, {\"a\": 1, \"a\": true}, null]"}}"#,
        r#"{"name": "json_dumps", "args": {"text": "{\"b\": [1.5, \"é😀\\u007f\"], \"a\": {}}", "indent": 2, "sort_keys": true, "ensure_ascii": true}}"#,
        r#"{"name": "json_dumps", "args": {"text": "{\"b\": [1.5, \"é😀\"], \"a\": {}}", "indent": null, "sort_keys": false, "ensure_ascii": false}}"#,
        &digits,
        r#"{"name": "json_repr", "args": {"text": "[1 2]"}}"#,
        r#"{"name": "json_repr", "args": {"text": "[\"\\ud800\"]"}}"#,
        &deep,
        r#"{"name": "float_repr", "args": {"value": "0x1.0000000000000p-17"}}"#,
        r#"{"name": "float_repr", "args": {"value": "-0x0.0p+0"}}"#,
        r#"{"name": "float_repr", "args": {"value": "0x0.0000000000001p-1022"}}"#,
        r#"{"name": "float_repr", "args": {"value": "-inf"}}"#,
        r#"{"name": "float_repr", "args": {"value": "inf"}}"#,
        r#"{"name": "float_format_1f", "args": {"value": "0x1.4000000000000p+0"}}"#,
        r#"{"name": "float_format_1f", "args": {"value": "nan"}}"#,
        r#"{"name": "format_words", "args": {"count": 1050}}"#,
        r#"{"name": "format_words", "args": {"count": 999950}}"#,
        r#"{"name": "format_words", "args": {"count": 18446744073709551615}}"#,
        r#"{"name": "float_repr", "args": {"value": 1.5}}"#,
        r#"{"name": "float_repr", "args": {"value": "0x1.8p+1"}}"#,
        r#"{"name": "float_repr", "args": {"value": "0x0.0000000000001p+0"}}"#,
        r#"{"name": "json_dumps", "args": {"text": "1", "indent": -1, "sort_keys": true, "ensure_ascii": true}}"#,
        r#"{"name": "json_dumps", "args": {"text": "1", "indent": null, "sort_keys": "yes", "ensure_ascii": true}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":{"~": "map", "items": [["a", [1, 2.5, 0, -0.0, 1e+16, 123456789012345678901234567890]]]}}
    {"raised":"ValueError","text":"NaN is not a JSON number"}
    {"raised":"ValueError","text":"duplicate key 'a'"}
    {"raised":"ValueError","text":"number too large to represent"}
    {"raised":"ValueError","text":"lone surrogate '\\ud800' in a string"}
    {"raised":"JSONDecodeError","text":"Illegal trailing comma before end of array: line 1 column 3 (char 2)"}
    {"raised":"JSONDecodeError","text":"Invalid \\escape: line 1 column 3 (char 2)"}
    {"returned":"[nan, -inf, inf, -0.0, {'a': True}, None]"}
    {"returned":"{\n  \"a\": {},\n  \"b\": [\n    1.5,\n    \"\\u00e9\\ud83d\\ude00\\u007f\"\n  ]\n}"}
    {"returned":"{\"b\": [1.5, \"é😀\"], \"a\": {}}"}
    {"raised":"ValueError","text":"Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit"}
    {"raised":"JSONDecodeError","text":"Expecting ',' delimiter: line 1 column 4 (char 3)"}
    {"refused":"lone surrogate '\\ud800' in a string, which the engine does not hold"}
    {"refused":"nested more than 512 levels deep, past the engine's limit"}
    {"returned":"7.62939453125e-06"}
    {"returned":"-0.0"}
    {"returned":"5e-324"}
    {"returned":"-inf"}
    {"returned":"inf"}
    {"returned":"1.2"}
    {"returned":"nan"}
    {"returned":"1.1k"}
    {"returned":"1.0m"}
    {"returned":"18446744.0t"}
    {"invalid":"the argument for `value` is not a double as float.hex writes it"}
    {"invalid":"the argument for `value` is not a double as float.hex writes it"}
    {"invalid":"the argument for `value` is not a double as float.hex writes it"}
    {"invalid":"the argument for `indent` is not a count or null"}
    {"invalid":"the argument for `sort_keys` is not a boolean"}
    "#);
    Ok(())
}

/// Checks one answer of each timestamp function, each v1's under CPython
/// 3.14.6 and the same search path: a zone read from the folder
/// `PYTHONTZPATH` names, a refusal of a key no folder holds a file of, the
/// failures of a key `zoneinfo` refuses and of an instant past the years
/// Python holds, v1's error with its reason for a file that holds no TZif
/// data, for one whose version byte is no digit and for one with no
/// abbreviation, a stamp of digits of two scripts, v1's reason for the
/// bytes of a zone file and none for bytes it can use, and a request the
/// probe does not take for a format v1 does not take.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_timestamp_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let zones = sandbox.work().join("zones");
    fs::create_dir_all(zones.join("Parity"))?;
    // A zone of TZif data with no transition and one type, five hours and
    // three quarters east of UTC.
    let mut zone = b"TZif".to_vec();
    zone.extend([0; 16]);
    for count in [0_u32, 0, 0, 0, 1, 4] {
        zone.extend(count.to_be_bytes());
    }
    zone.extend(20_700_i32.to_be_bytes());
    zone.extend(b"\x00\x00ABC\x00");
    fs::write(zones.join("Parity/Zone"), &zone)?;
    fs::write(zones.join("Parity/Text"), "no zone")?;
    // The same zone under a version byte that is no digit, and with no
    // abbreviation, which `zoneinfo` reads and a strict reader refuses.
    let mut lettered = zone.clone();
    lettered[4] = b'A';
    fs::write(zones.join("Parity/Lettered"), lettered)?;
    let mut bare = zone[..zone.len() - 4].to_vec();
    bare[43] = 0;
    fs::write(zones.join("Parity/Bare"), bare)?;
    let requests = [
        r#"{"name": "strftime", "args": {"format": "%Y-%m-%dT%H:%M:%S%z", "instant": 0, "zone": "Parity/Zone"}}"#,
        r#"{"name": "strftime", "args": {"format": "%Y-%m-%d %z %%", "instant": 253402300799, "zone": null}}"#,
        r#"{"name": "strftime", "args": {"format": "%Y", "instant": 253402300799, "zone": "Parity/Zone"}}"#,
        r#"{"name": "strftime", "args": {"format": "%Y", "instant": -62135596800, "zone": null}}"#,
        r#"{"name": "strftime", "args": {"format": "%Y", "instant": 0, "zone": "Parity/None"}}"#,
        r#"{"name": "strftime", "args": {"format": "%Y", "instant": 0, "zone": "Parity/../Parity/Zone"}}"#,
        r#"{"name": "strftime", "args": {"format": "%Y", "instant": 0, "zone": "Parity/Text"}}"#,
        r#"{"name": "strftime", "args": {"format": "%Y", "instant": 0, "zone": "Parity/Lettered"}}"#,
        r#"{"name": "strftime", "args": {"format": "%Y", "instant": 0, "zone": "Parity/Bare"}}"#,
        r#"{"name": "strptime", "args": {"data_string": "٢٠٢٣-11-25t22:14 +05:30:15.5", "format": "%Y-%m-%dT%H:%M %z"}}"#,
        r#"{"name": "strptime", "args": {"data_string": "02-29", "format": "%m-%d"}}"#,
        r#"{"name": "strptime", "args": {"data_string": "19991999", "format": "%Y%Y"}}"#,
        r#"{"name": "strptime_pattern", "args": {"format": "%Y '%% %z"}}"#,
        r#"{"name": "strptime_pattern", "args": {"format": "%j"}}"#,
        r#"{"name": "refusal", "args": {"data": [84, 90, 105, 102]}}"#,
        &format!(r#"{{"name": "refusal", "args": {{"data": {zone:?}}}}}"#),
        r#"{"name": "strftime", "args": {"format": "%Y", "instant": "0", "zone": null}}"#,
    ];
    let path = sandbox.work().join("requests");
    fs::write(&path, requests.join("\n") + "\n")?;
    let mut command = sandbox.command(&["_probe"]);
    command.env("PYTHONTZPATH", &zones).stdin(File::open(path)?);
    assert_snapshot!(sandbox.observe(command)?, @r#"
    {"returned":"1970-01-01T05:45:00+0545"}
    {"returned":"9999-12-31 +0000 %"}
    {"returned":null}
    {"returned":"0001"}
    {"refused":"no folder of the search path holds a zone file named \"Parity/None\""}
    {"returned":null}
    {"raised":"ValueError","text":"it holds no TZif data"}
    {"raised":"ValueError","text":"it holds no TZif data"}
    {"raised":"ValueError","text":"it is not valid TZif data"}
    {"returned":[[2023,11,25,22,14,0],19815500000,"2023-11-25T22:14 +053015.500000"]}
    {"returned":null}
    {"returned":null}
    {"returned":"(?P<Y>\\d\\d\\d\\d)\\s+['ʼ]%\\s+(?P<z>[+-]\\d\\d:?[0-5]\\d(:?[0-5]\\d(\\.\\d{1,6})?)?|(?-i:Z))"}
    {"invalid":"the argument for `format` is not a format of the directives v1 takes"}
    {"returned":"it is cut short"}
    {"returned":null}
    {"invalid":"the argument for `instant` is not an integer of 64 bits"}
    "#);
    Ok(())
}

/// Checks that the diff function answers as CPython 3.14 does: a diff of two
/// hunks with the header lines, one of lines that differ in white space
/// alone, one from an empty sequence, none for equal sequences or for two
/// empty ones, and a request the probe does not take for a sequence that is
/// not a list.
#[test]
fn a_diff_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "unified_diff", "args": {"a": ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20"], "b": ["1", "two", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "16", "17", "18", "19", "20"]}}"#,
        r#"{"name": "unified_diff", "args": {"a": ["x", " x", "x\t", ""], "b": ["x", "x ", "", "x\t"]}}"#,
        r#"{"name": "unified_diff", "args": {"a": [], "b": ["one"]}}"#,
        r#"{"name": "unified_diff", "args": {"a": ["same", "same"], "b": ["same", "same"]}}"#,
        r#"{"name": "unified_diff", "args": {"a": [], "b": []}}"#,
        r#"{"name": "unified_diff", "args": {"a": [], "b": "one"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":["--- ","+++ ","@@ -1,5 +1,5 @@"," 1","-2","+two"," 3"," 4"," 5","@@ -12,7 +12,6 @@"," 12"," 13"," 14","-15"," 16"," 17"," 18"]}
    {"returned":["--- ","+++ ","@@ -1,4 +1,4 @@"," x","- x","+x ","+"," x\t","-"]}
    {"returned":["--- ","+++ ","@@ -0,0 +1 @@","+one"]}
    {"returned":[]}
    {"returned":[]}
    {"invalid":"the argument for `b` is not a list of strings"}
    "#);
    Ok(())
}

/// Checks one answer of each path function, each CPython 3.14.6's: a normal
/// form that keeps two separators that open a path, a path read from another, a
/// name that opens with dots, a path that is no subpath, a root that has no
/// name, a loop of links and an absolute link below a tree, a path that climbs
/// out of its tree past a file, a NUL, and a request the probe does not take
/// for a relative path for `relpath`, for a tree entry that is no folder, file
/// or link, and for a tree that is no list of lists.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_path_function_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "os_path_normpath", "args": {"path": "//a//b/./../c/"}}"#,
        r#"{"name": "os_path_normpath", "args": {"path": "///../a/.."}}"#,
        r#"{"name": "os_path_relpath", "args": {"path": "/a/b/c", "start": "/a/d/"}}"#,
        r#"{"name": "pathlib_parse", "args": {"path": "//a/..md/"}}"#,
        r#"{"name": "pathlib_joinpath", "args": {"path": "a", "other": "//b/"}}"#,
        r#"{"name": "pathlib_relative_to", "args": {"path": "/a", "other": "//a"}}"#,
        r#"{"name": "pathlib_with_name", "args": {"path": "/", "name": "x.md"}}"#,
        r#"{"name": "pathlib_with_suffix", "args": {"path": "a/..b", "suffix": ".md"}}"#,
        r#"{"name": "os_path_realpath", "args": {"tree": [["dir", "d"], ["link", "l", "d"], ["link", "x", "x"]], "path": "l/new/../../x/y"}}"#,
        r#"{"name": "os_path_realpath", "args": {"tree": [["dir", "d"], ["link", "a", "/d/e"]], "path": "a//f/.."}}"#,
        r#"{"name": "os_path_realpath", "args": {"tree": [["file", "f"]], "path": "f/../../x"}}"#,
        r#"{"name": "os_path_realpath", "args": {"tree": [], "path": "a\u0000"}}"#,
        r#"{"name": "os_path_relpath", "args": {"path": "a", "start": "/a"}}"#,
        r#"{"name": "os_path_realpath", "args": {"tree": [["fifo", "a"]], "path": "a"}}"#,
        r#"{"name": "os_path_realpath", "args": {"tree": ["a"], "path": "a"}}"#,
        r#"{"name": "os_path_realpath", "args": {"tree": "a", "path": "a"}}"#,
    ];
    let path = sandbox.work().join("requests");
    fs::write(&path, requests.join("\n") + "\n")?;
    let mut command = sandbox.command(&["_probe"]);
    command
        .env("TMPDIR", sandbox.work())
        .stdin(File::open(path)?);
    assert_snapshot!(sandbox.observe(command)?, @r#"
    {"returned":"//a/c"}
    {"returned":"/"}
    {"returned":"../b/c"}
    {"returned":["//a/..md",["//","a","..md"],"..md","..md","","//a",["//a","//"],true]}
    {"returned":"//b"}
    {"returned":[false,null]}
    {"returned":null}
    {"returned":"a/..b.md"}
    {"returned":["<root>/x/y","<root>/x/y"]}
    {"returned":["<root>/d/e","<root>/d/e"]}
    {"returned":["[ROOT]/work/x","[ROOT]/work/x"]}
    {"raised":"ValueError","text":"lstat: embedded null character in path"}
    {"invalid":"the argument for `path` is not an absolute path"}
    {"invalid":"the argument for `tree` is not a list of folders, files and links"}
    {"invalid":"the argument for `tree` is not a list of lists of strings"}
    {"invalid":"the argument for `tree` is not a list of lists of strings"}
    "#);
    Ok(())
}

/// Checks that a surrogate, which no character has, is in no table: a span
/// from the last character before the surrogates through the first one after
/// them answers for no code point between the two.
#[test]
fn a_span_across_the_surrogates_holds_none_of_them() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [r#"{"name": "PRINTABLE", "args": {"first": 55291, "last": 57344}}"#];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[[55291,55291]]}
    "#);
    Ok(())
}

/// Checks that a request the probe does not take is answered with the
/// reason, on its own line, and that the probe reads on: a harness pairs
/// each answer with its request by the line.
#[test]
fn a_request_the_probe_does_not_take_is_answered_and_the_next_one_read() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        "no json",
        "",
        r#"["nfc", "a"]"#,
        r#"{"name": "nfc", "args": {"text": "a"}, "more": 1}"#,
        r#"{"name": "no_such_function", "args": {}}"#,
        r#"{"name": "nfc", "args": {}}"#,
        r#"{"name": "nfc", "args": {"text": 1}}"#,
        r#"{"name": "nfc", "args": {"text": "a", "form": "NFD"}}"#,
        r#"{"name": "nfc", "args": {"text": "\ud800"}}"#,
        r#"{"name": "ALPHA", "args": {"first": 0, "last": 1114112}}"#,
        r#"{"name": "nfc", "args": {"text": "a"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"invalid":"the line is no JSON text: expected ident at line 1 column 2"}
    {"invalid":"the line is no JSON text: EOF while parsing a value at line 1 column 0"}
    {"invalid":"the line is no object of a `name` and its `args`"}
    {"invalid":"the line is no object of a `name` and its `args`"}
    {"invalid":"the probe answers for no function named \"no_such_function\""}
    {"invalid":"the request gives no argument for `text`"}
    {"invalid":"the argument for `text` is not a string"}
    {"invalid":"the request gives 2 arguments, and the function takes 1"}
    {"invalid":"the line is no JSON text: unexpected end of hex escape at line 1 column 41"}
    {"invalid":"the argument for `last` is not a code point"}
    {"returned":"a"}
    "#);
    Ok(())
}

/// Checks that a notice of each kind answers its line, its row of
/// `lint --json` and its level as v1's event does: an empty title seeds
/// nothing and stays in the row, a page left unset is named from the target,
/// a reason left out is v1's default, and a resolver's text is its row's one
/// `text`. A kind, a field or a value the kind does not take is refused.
#[test]
fn a_notice_answers_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "notice", "args": {"kind": "index_create", "fields": {"~": "map", "items": [["path", "a/_index.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "page_adopt", "fields": {"~": "map", "items": [["path", "a.md"], ["title", "A"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "restamp", "fields": {"~": "map", "items": [["path", "a.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "link_add", "fields": {"~": "map", "items": [["path", "_index.md"], ["target", "a"], ["label", "A"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "link_prune", "fields": {"~": "map", "items": [["path", "_index.md"], ["target", "a"], ["label", "A"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "desc_overwrite", "fields": {"~": "map", "items": [["path", "_index.md"], ["target", "a"], ["label", "A"], ["page", "b/a.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "name_skip", "fields": {"~": "map", "items": [["path", "a b.md"], ["reason", "contains a space"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "symlink_skip", "fields": {"~": "map", "items": [["path", "_index.md"], ["target", "a"], ["label", "A"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "exclude_skip", "fields": {"~": "map", "items": [["path", "_index.md"], ["target", "a"], ["label", "A"], ["pattern", "it's"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "gitignore_skip", "fields": {"~": "map", "items": [["path", "_index.md"], ["target", "a"], ["label", "A"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "git_fence_unavailable", "fields": {"~": "map", "items": []}}}"#,
        r#"{"name": "notice", "args": {"kind": "path_untrackable", "fields": {"~": "map", "items": [["path", "a.md"], ["source", ".gitignore"], ["line", 3], ["pattern", "*.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "merge_driver_unconfigured", "fields": {"~": "map", "items": []}}}"#,
        r#"{"name": "notice", "args": {"kind": "page_merge_unmapped", "fields": {"~": "map", "items": []}}}"#,
        r#"{"name": "notice", "args": {"kind": "write_skip", "fields": {"~": "map", "items": [["path", "a.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "read_skip", "fields": {"~": "map", "items": [["path", "a.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "frontmatter_malformed", "fields": {"~": "map", "items": [["path", "a.md"], ["reason", "no closing ---"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "index_truncated", "fields": {"~": "map", "items": [["path", "_index.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "index_markerless", "fields": {"~": "map", "items": [["path", "_index.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "settings_restore", "fields": {"~": "map", "items": [["path", ".wiki/settings.json"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "settings_warning", "fields": {"~": "map", "items": [["path", ".wiki/settings.json"], ["key", "k"], ["reason", "unknown key 'k'"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "cache_restore", "fields": {"~": "map", "items": [["path", ".wiki/cache"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "desc_missing", "fields": {"~": "map", "items": [["path", "a.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "desc_long", "fields": {"~": "map", "items": [["path", "a.md"], ["length", 501]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "content_empty", "fields": {"~": "map", "items": [["path", "a.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "crlf_notice", "fields": {"~": "map", "items": [["path", "a.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "content_control_character", "fields": {"~": "map", "items": [["path", "a.md"], ["line", 2], ["character", "U+0007"], ["count", 1]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "link_stale", "fields": {"~": "map", "items": [["path", "a.md"], ["target", "x"], ["canonical", "y/x"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "link_folder_missing", "fields": {"~": "map", "items": [["folder", "../ext"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "resolver_notice", "fields": {"~": "map", "items": [["text", "/w/a: inside the wiki at /w; using that root"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "page_adopt", "fields": {"~": "map", "items": [["path", "a.md"], ["title", ""]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "desc_overwrite", "fields": {"~": "map", "items": [["path", "_index.md"], ["target", "a"], ["label", "A"], ["page", null]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "frontmatter_malformed", "fields": {"~": "map", "items": [["path", "b.md"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "issue", "fields": {"~": "map", "items": []}}}"#,
        r#"{"name": "notice", "args": {"kind": "restamp", "fields": {"~": "map", "items": []}}}"#,
        r#"{"name": "notice", "args": {"kind": "restamp", "fields": {"~": "map", "items": [["path", "f.md"], ["line", 1]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "page_adopt", "fields": {"~": "map", "items": [["path", "a.md"], ["title", 1]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "desc_long", "fields": {"~": "map", "items": [["path", "a.md"], ["length", -1]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "restamp", "fields": {"~": "map", "items": [["path"]]}}}"#,
        r#"{"name": "notice", "args": {"kind": "restamp", "fields": [["path", "f.md"]]}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":{"~": "tuple", "items": ["New index: a/_index.md (fill in its desc)", {"~": "map", "items": [["severity", "note"], ["kind", "index_create"], ["path", "a/_index.md"], ["text", "New index: a/_index.md (fill in its desc)"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["Adopted bare page: a.md (frontmatter added; title: seeded from its H1)", {"~": "map", "items": [["severity", "note"], ["kind", "page_adopt"], ["path", "a.md"], ["title", "A"], ["text", "Adopted bare page: a.md (frontmatter added; title: seeded from its H1)"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["Restamped a.md: edited since its updated: stamp", {"~": "map", "items": [["severity", "note"], ["kind", "restamp"], ["path", "a.md"], ["text", "Restamped a.md: edited since its updated: stamp"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["New link: [[a|A]] in _index.md", {"~": "map", "items": [["severity", "note"], ["kind", "link_add"], ["path", "_index.md"], ["target", "a"], ["label", "A"], ["text", "New link: [[a|A]] in _index.md"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["Pruned link: [[a|A]] from _index.md", {"~": "map", "items": [["severity", "note"], ["kind", "link_prune"], ["path", "_index.md"], ["target", "a"], ["label", "A"], ["text", "Pruned link: [[a|A]] from _index.md"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in b/a.md)", {"~": "map", "items": [["severity", "note"], ["kind", "desc_overwrite"], ["path", "_index.md"], ["target", "a"], ["label", "A"], ["page", "b/a.md"], ["text", "Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in b/a.md)"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Skipping a b.md: invalid name (contains a space)", {"~": "map", "items": [["severity", "note"], ["kind", "name_skip"], ["path", "a b.md"], ["reason", "contains a space"], ["text", "Skipping a b.md: invalid name (contains a space)"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Link targets a symlink: [[a|A]] in _index.md (symlinked files are not indexed)", {"~": "map", "items": [["severity", "note"], ["kind", "symlink_skip"], ["path", "_index.md"], ["target", "a"], ["label", "A"], ["text", "Link targets a symlink: [[a|A]] in _index.md (symlinked files are not indexed)"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Link targets an excluded path: [[a|A]] in _index.md (excluded by exclude.patterns \"it's\"; excluded paths are not indexed)", {"~": "map", "items": [["severity", "note"], ["kind", "exclude_skip"], ["path", "_index.md"], ["target", "a"], ["label", "A"], ["pattern", "it's"], ["text", "Link targets an excluded path: [[a|A]] in _index.md (excluded by exclude.patterns \"it's\"; excluded paths are not indexed)"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Link targets a gitignored path: [[a|A]] in _index.md (gitignored paths are not indexed)", {"~": "map", "items": [["severity", "note"], ["kind", "gitignore_skip"], ["path", "_index.md"], ["target", "a"], ["label", "A"], ["text", "Link targets a gitignored path: [[a|A]] in _index.md (gitignored paths are not indexed)"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Gitignore fence unavailable: `git check-ignore` failed inside the enclosing repository (is git installed?); indexing proceeds unfenced, so paths the repository ignores are adopted", {"~": "map", "items": [["severity", "note"], ["kind", "git_fence_unavailable"], ["text", "Gitignore fence unavailable: `git check-ignore` failed inside the enclosing repository (is git installed?); indexing proceeds unfenced, so paths the repository ignores are adopted"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["a.md: indexed, but this machine's git ignores it (.gitignore:3 '*.md'); its generated row ships where the file cannot, so every other clone reds on a broken link", {"~": "map", "items": [["severity", "note"], ["kind", "path_untrackable"], ["path", "a.md"], ["source", ".gitignore"], ["line", 3], ["pattern", "*.md"], ["text", "a.md: indexed, but this machine's git ignores it (.gitignore:3 '*.md'); its generated row ships where the file cannot, so every other clone reds on a broken link"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": [".gitattributes maps merge=wiki but merge.wiki.driver is not configured; run `wiki config` to register the driver (index and page merges fall back to a plain text merge until then)", {"~": "map", "items": [["severity", "note"], ["kind", "merge_driver_unconfigured"], ["text", ".gitattributes maps merge=wiki but merge.wiki.driver is not configured; run `wiki config` to register the driver (index and page merges fall back to a plain text merge until then)"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": [".gitattributes maps _index.md files to merge=wiki but not the wiki's pages; run `wiki config` to map them (pages merge as plain text, and conflict on their updated: lines, until then)", {"~": "map", "items": [["severity", "note"], ["kind", "page_merge_unmapped"], ["text", ".gitattributes maps _index.md files to merge=wiki but not the wiki's pages; run `wiki config` to map them (pages merge as plain text, and conflict on their updated: lines, until then)"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Skipping a.md: changed during update; re-run `wiki update`", {"~": "map", "items": [["severity", "note"], ["kind", "write_skip"], ["path", "a.md"], ["text", "Skipping a.md: changed during update; re-run `wiki update`"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Skipping a.md: unreadable, or not valid UTF-8", {"~": "map", "items": [["severity", "note"], ["kind", "read_skip"], ["path", "a.md"], ["text", "Skipping a.md: unreadable, or not valid UTF-8"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Malformed frontmatter (no closing ---) in a.md", {"~": "map", "items": [["severity", "note"], ["kind", "frontmatter_malformed"], ["path", "a.md"], ["reason", "no closing ---"], ["text", "Malformed frontmatter (no closing ---) in a.md"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Empty or truncated index (no frontmatter) in _index.md; restore it from git or delete it to rebuild", {"~": "map", "items": [["severity", "note"], ["kind", "index_truncated"], ["path", "_index.md"], ["text", "Empty or truncated index (no frontmatter) in _index.md; restore it from git or delete it to rebuild"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["_index.md is missing its *** delimiter; run `wiki update`", {"~": "map", "items": [["severity", "note"], ["kind", "index_markerless"], ["path", "_index.md"], ["text", "_index.md is missing its *** delimiter; run `wiki update`"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Restored missing .wiki/settings.json ({} -- all defaults)", {"~": "map", "items": [["severity", "note"], ["kind", "settings_restore"], ["path", ".wiki/settings.json"], ["text", "Restored missing .wiki/settings.json ({} -- all defaults)"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": [".wiki/settings.json: unknown key 'k'", {"~": "map", "items": [["severity", "note"], ["kind", "settings_warning"], ["path", ".wiki/settings.json"], ["key", "k"], ["reason", "unknown key 'k'"], ["text", ".wiki/settings.json: unknown key 'k'"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Recreated .wiki/cache/ (derived counts cache)", {"~": "map", "items": [["severity", "note"], ["kind", "cache_restore"], ["path", ".wiki/cache"], ["text", "Recreated .wiki/cache/ (derived counts cache)"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["a.md: Needs desc", {"~": "map", "items": [["severity", "note"], ["kind", "desc_missing"], ["path", "a.md"], ["text", "a.md: Needs desc"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["a.md: Desc is 501 chars; keep descs under 500", {"~": "map", "items": [["severity", "note"], ["kind", "desc_long"], ["path", "a.md"], ["length", 501], ["text", "a.md: Desc is 501 chars; keep descs under 500"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["a.md: Empty content", {"~": "map", "items": [["severity", "note"], ["kind", "content_empty"], ["path", "a.md"], ["text", "a.md: Empty content"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["a.md: CRLF line endings; update will normalize", {"~": "map", "items": [["severity", "note"], ["kind", "crlf_notice"], ["path", "a.md"], ["text", "a.md: CRLF line endings; update will normalize"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["a.md: Control character in content (line 2): U+0007", {"~": "map", "items": [["severity", "note"], ["kind", "content_control_character"], ["path", "a.md"], ["line", 2], ["character", "U+0007"], ["count", 1], ["text", "a.md: Control character in content (line 2): U+0007"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["a.md: Stale link [[x]] (use [[y/x]])", {"~": "map", "items": [["severity", "note"], ["kind", "link_stale"], ["path", "a.md"], ["target", "x"], ["canonical", "y/x"], ["text", "a.md: Stale link [[x]] (use [[y/x]])"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["links.external entry '../ext' names no folder on this machine; links into it are not checked", {"~": "map", "items": [["severity", "note"], ["kind", "link_folder_missing"], ["folder", "../ext"], ["text", "links.external entry '../ext' names no folder on this machine; links into it are not checked"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["/w/a: inside the wiki at /w; using that root", {"~": "map", "items": [["severity", "note"], ["kind", "resolver_notice"], ["text", "/w/a: inside the wiki at /w; using that root"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Adopted bare page: a.md (frontmatter added)", {"~": "map", "items": [["severity", "note"], ["kind", "page_adopt"], ["path", "a.md"], ["title", ""], ["text", "Adopted bare page: a.md (frontmatter added)"]]}, "INFO"]}}
    {"returned":{"~": "tuple", "items": ["Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in a.md)", {"~": "map", "items": [["severity", "note"], ["kind", "desc_overwrite"], ["path", "_index.md"], ["target", "a"], ["label", "A"], ["text", "Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in a.md)"]]}, "WARNING"]}}
    {"returned":{"~": "tuple", "items": ["Malformed frontmatter (no closing ---) in b.md", {"~": "map", "items": [["severity", "note"], ["kind", "frontmatter_malformed"], ["path", "b.md"], ["reason", "no closing ---"], ["text", "Malformed frontmatter (no closing ---) in b.md"]]}, "WARNING"]}}
    {"invalid":"the argument for `kind` is not a kind of notice"}
    {"invalid":"the argument for `path` is not a string"}
    {"invalid":"the argument for `fields` is not the fields of the kind"}
    {"invalid":"the argument for `title` is not a string or null"}
    {"invalid":"the argument for `length` is not a count"}
    {"invalid":"the argument for `fields` is not a mapping of strings"}
    {"invalid":"the argument for `fields` is not a mapping of strings"}
    "#);
    Ok(())
}

/// Runs the probe on `requests`, one line each.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn probe(sandbox: &Sandbox, requests: &[&str]) -> TestResult<RunOutput> {
    let path = sandbox.work().join("requests");
    fs::write(&path, requests.join("\n") + "\n")?;
    let mut command = sandbox.command(&["_probe"]);
    command.stdin(File::open(path)?);
    sandbox.observe(command)
}

/// Checks that a walk answers as v1's does: the folders it reaches with what
/// each keeps, the entries it takes out for each cause, the fence and the
/// notices, from the root, from a folder and from a folder that is not
/// there; and that a page reads as v1 reads it, or fails with v1's line.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_walk_and_a_page_read_answer_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    fs::write(sandbox.work().join(".gitignore"), "*.log\n")?;
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::create_dir_all(root.join("a"))?;
    fs::create_dir_all(root.join("skip"))?;
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"exclude": {"patterns": ["skip"]}}"#,
    )?;
    for page in ["_index.md", "a/p.md", "a-b.md", "skip/q.md", "run.log"] {
        fs::write(root.join(page), "")?;
    }
    unix::fs::symlink("a/p.md", root.join("link.md"))?;
    let root = root.to_string_lossy();
    let walks: Vec<String> = ["", "a", "gone"]
        .iter()
        .map(|scope| {
            format!(r#"{{"name": "walk", "args": {{"root": "{root}", "scope": "{scope}"}}}}"#)
        })
        .collect();
    let mut requests: Vec<&str> = walks.iter().map(String::as_str).collect();
    requests.push(r#"{"name": "page_text", "args": {"data": [104, 105, 13, 10]}}"#);
    requests.push(r#"{"name": "page_text", "args": {"data": [104, 255]}}"#);
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[[["",true,["a"],["a-b.md"]],["a",false,[],["a/p.md"]]],[[".wiki","dot",null],["_index.md","index",null],["link.md","link",null],["run.log","gitignore",null],["skip","pattern","skip"]],["run.log"],[]]}
    {"returned":[[["a",false,[],["a/p.md"]]],[],["run.log"],[]]}
    {"returned":[[],[],["run.log"],[]]}
    {"returned":["hi\n",true]}
    {"raised":"PageDecodeError","text":"page.md: not valid UTF-8 at byte 1; re-save the file as UTF-8"}
    "#);
    Ok(())
}

/// Checks that the floor answers as v1's walk and reads do: the folders it
/// reaches, the files a search reads, those with a block and those it cannot
/// read, from the root, from a folder and from a folder that is not there;
/// a root whose settings fail and that holds a page the walk judges, a folder
/// the walk cannot list and a root that holds a NUL answer as a walk does.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_floor_answers_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    fs::write(sandbox.work().join(".gitignore"), "*.log\nhidden.md\n")?;
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::create_dir_all(root.join("a/b"))?;
    fs::create_dir_all(root.join("skip"))?;
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"exclude": {"patterns": ["skip"]}}"#,
    )?;
    let files: [(&str, &[u8]); 8] = [
        ("_index.md", b"---\nname: w\n---\n"),
        ("a/_index.md", b"---\nname: a\n---\n"),
        ("a/page.md", b"---\nname: a/page\n---\n\n# Page\n"),
        ("a/bare.md", b"# Bare\n"),
        ("a/b/broken.md", b"\xff\xfe"),
        ("a/b/note.txt", b"not a page\n"),
        ("a/hidden.md", b"---\nname: hidden\n---\n"),
        ("skip/q.md", b"---\nname: q\n---\n"),
    ];
    for (page, data) in files {
        fs::write(root.join(page), data)?;
    }
    let broken = sandbox.work().join("broken");
    fs::create_dir_all(broken.join(".wiki"))?;
    fs::write(broken.join(".wiki/settings.json"), r#"{"exclude": 1}"#)?;
    fs::write(broken.join("page.md"), "")?;
    let requests: Vec<String> = [
        (root.to_string_lossy(), ""),
        (root.to_string_lossy(), "a"),
        (root.to_string_lossy(), "gone"),
        (root.to_string_lossy(), "a/page.md"),
        (broken.to_string_lossy(), ""),
    ]
    .iter()
    .map(|(root, scope)| {
        format!(r#"{{"name": "floor", "args": {{"root": "{root}", "scope": "{scope}"}}}}"#)
    })
    .collect();
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[3,5,3,1,[]]}
    {"returned":[2,4,2,1,[]]}
    {"returned":[0,0,0,0,[]]}
    {"raised":"NotADirectoryError","text":"[Errno 20] Not a directory: '[ROOT]/work/w/a/page.md'"}
    {"raised":"ValueError","text":"The exclude block must be a JSON object in .wiki/settings.json."}
    "#);
    let held = probe(
        &sandbox,
        &[r#"{"name": "floor", "args": {"root": "a\u0000b", "scope": ""}}"#],
    )?;
    assert!(
        held.stdout
            .starts_with(r#"{"invalid":"the tree of the request cannot be built"#),
        "{held}"
    );
    Ok(())
}

/// Checks the walk's answers that are no walk: a root whose settings fail
/// is v1's `ValueError`, a root that holds a NUL is no request, and a
/// folder the walk cannot list raises Python's `OSError` of the listing, as
/// v1's does: a folder it may not read, a scope that is a file and a scope
/// that is a loop of links, with Python's words and the sandbox's root
/// written as `[ROOT]`.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_walk_that_cannot_run_answers_why() -> TestResult {
    let sandbox = Sandbox::new()?;
    let broken = sandbox.work().join("broken");
    fs::create_dir_all(broken.join(".wiki"))?;
    fs::write(broken.join(".wiki/settings.json"), r#"{"exclude": 1}"#)?;
    fs::write(broken.join("page.md"), "")?;
    let locked = sandbox.work().join("locked");
    fs::create_dir_all(locked.join("shut"))?;
    fs::write(locked.join("page.md"), "")?;
    unix::fs::symlink("loop", locked.join("loop"))?;
    fs::set_permissions(locked.join("shut"), fs::Permissions::from_mode(0o000))?;
    let requests: Vec<String> = [
        (broken.to_string_lossy(), ""),
        ("a\\u0000b".into(), ""),
        (locked.to_string_lossy(), ""),
        (locked.to_string_lossy(), "page.md"),
        (locked.to_string_lossy(), "loop"),
    ]
    .iter()
    .map(|(root, scope)| {
        format!(r#"{{"name": "walk", "args": {{"root": "{root}", "scope": "{scope}"}}}}"#)
    })
    .collect();
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    let answered = probe(&sandbox, &requests);
    fs::set_permissions(locked.join("shut"), fs::Permissions::from_mode(0o755))?;
    let answered = answered?.stdout;
    let lines: Vec<&str> = answered.split('\n').collect();
    assert_eq!(
        lines[0],
        r#"{"raised":"ValueError","text":"The exclude block must be a JSON object in .wiki/settings.json."}"#
    );
    assert!(
        lines[1].starts_with(r#"{"invalid":"the tree of the request cannot be built"#),
        "{answered}"
    );
    assert_eq!(
        lines[2],
        r#"{"raised":"PermissionError","text":"[Errno 13] Permission denied: '[ROOT]/work/locked/shut'"}"#
    );
    assert_eq!(
        lines[3],
        r#"{"raised":"NotADirectoryError","text":"[Errno 20] Not a directory: '[ROOT]/work/locked/page.md'"}"#
    );
    let looped = format!(
        r#"{{"raised":"OSError","text":"[Errno {}] {}: '[ROOT]/work/locked/loop'"}}"#,
        if cfg!(target_os = "linux") { 40 } else { 62 },
        "Too many levels of symbolic links",
    );
    assert_eq!(lines[4], looped);
    Ok(())
}

/// Checks that a typed name resolves as v1 resolves it, to a page, a folder's
/// index or the page the name names with `.md` added, past a link of the
/// page's stem, or fails with v1's line and the key it suggests, none where
/// two pages share the name's last part; that a scope resolves to a folder
/// or fails with v1's line and the fix it names; and
/// that a path's name, link target and page are v1's. v1's answers to the
/// same requests on the same tree, from the reference side, are the ones
/// below.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_name_resolves_as_v1_resolves_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    fs::write(sandbox.work().join(".gitignore"), "ignored/\n")?;
    let root = sandbox.work().join("w");
    for folder in [
        ".wiki",
        "team/eng",
        "docs",
        "same",
        "drafts",
        "ignored",
        "inner/.wiki",
    ] {
        fs::create_dir_all(root.join(folder))?;
    }
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"exclude": {"patterns": ["drafts/"]}}"#,
    )?;
    fs::write(root.join("_index.md"), "---\nname: Named\n---\n")?;
    fs::write(root.join("inner/.wiki/settings.json"), "{}")?;
    for page in [
        "app.config.md",
        "team/_index.md",
        "team/eng/oncall.md",
        "docs/guide.md",
        "same/note.md",
        "same/gone.md",
        "drafts/page.md",
        "ignored/page.md",
        "docs/faq.md",
        "team/eng/faq.md",
    ] {
        fs::write(root.join(page), "")?;
    }
    unix::fs::symlink("../team", root.join("same/note"))?;
    unix::fs::symlink("missing", root.join("same/gone"))?;
    let root = root.to_string_lossy();
    let asked = [
        ("resolve_path", "name", "app.config"),
        ("resolve_path", "name", "same/gone"),
        ("resolve_path", "name", "same/note"),
        ("resolve_path", "name", "oncall"),
        ("resolve_path", "name", "faq"),
        ("resolve_path", "name", "guide/"),
        ("resolve_path", "name", "docs"),
        ("resolve_path", "name", "../x"),
        ("resolve_path", "name", " "),
        ("resolve_folder", "name", "w/team"),
        ("resolve_folder", "name", "team/eng"),
        ("resolve_folder", "name", "/nosuch"),
        ("resolve_folder", "name", "team/eng/oncall"),
        ("resolve_folder", "name", "app.config.md"),
        ("resolve_folder", "name", "drafts/x/.."),
        ("resolve_folder", "name", "ignored"),
        ("resolve_folder", "name", "inner"),
        ("resolve_folder", "name", "/"),
        ("path_to_name", "path", ""),
        ("path_to_name", "path", "app.config.md"),
        ("path_to_name", "path", "same/note"),
        ("target_page", "target", "../w/app.config"),
        ("target_page", "target", "app.config.md"),
        ("target_page", "target", "same/note"),
        ("target_page", "target", "missing"),
    ];
    let requests: Vec<String> = asked
        .iter()
        .map(|(name, parameter, value)| {
            format!(
                r#"{{"name": "{name}", "args": {{"root": "{root}", "{parameter}": "{value}"}}}}"#
            )
        })
        .collect();
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":["app.config.md",[]]}
    {"returned":["same/gone.md",[]]}
    {"returned":["team/_index.md",[]]}
    {"raised":"FileNotFoundError","text":"Wiki entry not found: 'oncall' (did you mean team/eng/oncall?)"}
    {"raised":"FileNotFoundError","text":"Wiki entry not found: 'faq'"}
    {"raised":"FileNotFoundError","text":"Wiki entry not found: 'guide/' (did you mean docs/guide?)"}
    {"raised":"FileNotFoundError","text":"Wiki entry not found: 'docs'"}
    {"raised":"ValueError","text":"Path is outside wiki root: '../x'"}
    {"raised":"FileNotFoundError","text":"Wiki entry not found: ' '"}
    {"raised":"FileNotFoundError","text":"Wiki folder not found: 'w/team' (did you mean team?)"}
    {"returned":["team/eng",null,[]]}
    {"raised":"FileNotFoundError","text":"Wiki folder not found: '/nosuch'"}
    {"raised":"FileNotFoundError","text":"Wiki folder not found: 'team/eng/oncall' (a scope is a folder and this is a page; did you mean team/eng?)"}
    {"raised":"FileNotFoundError","text":"Wiki folder not found: 'app.config.md' (a scope is a folder and this is a page in the wiki root)"}
    {"raised":"ValueError","text":"Path is inside an excluded directory: 'drafts/x/..' (excluded by exclude.patterns 'drafts/' in .wiki/settings.json)"}
    {"raised":"ValueError","text":"Path is inside an excluded directory: 'ignored'"}
    {"returned":["inner",null,[]]}
    {"raised":"ValueError","text":"Path is outside wiki root: '/'"}
    {"returned":["Named",null,null]}
    {"returned":["app.config","app.config",true]}
    {"returned":["same/note","same/note",false]}
    {"returned":"<root>/../w/app.config.md"}
    {"returned":"<root>/app.config.md"}
    {"returned":"<root>/same/note.md"}
    {"returned":null}
    "#);
    Ok(())
}

/// Checks the answers of a resolution that fails, or of a path, as v1's: a
/// root whose exclude block fails its check fails a miss and a scope below
/// it; a folder a miss's walk or a scope's hint cannot list, and a root
/// index that is not UTF-8, cannot be read or holds a `name` v1 cannot read,
/// raise v1's errors; a path that climbs out of the root is no request; and
/// a scope a dot, a pattern or a declared wiki refuses, a page named as a
/// scope and a root's name before a folder that is no scope get v1's lines.
/// v1's answers to the same requests, from the reference side, are the ones
/// below, the sandbox's root written as `[ROOT]`.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_name_that_cannot_resolve_answers_why() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let tree = [
        ("broken/.wiki/settings.json", r#"{"exclude": 1}"#),
        ("broken/page.md", ""),
        ("locked/page.md", ""),
        ("closed/_index.md", ""),
        (
            "fieldidx/_index.md",
            "---\n\u{feff}\u{feff}a: b\n# c\nname: [x]\n---\n",
        ),
        ("shut/a/b/page.md", ""),
        (
            "w/.wiki/settings.json",
            r#"{"exclude": {"patterns": ["drafts/"]}}"#,
        ),
        ("w/app.config.md", ""),
        ("w/notes.txt", ""),
        ("w/team/_index.md", ""),
        ("w/drafts/page.md", ""),
        ("w/.hidden/page.md", ""),
        ("w/inner/.wiki/settings.json", "{}"),
        ("w/inner/area/page.md", ""),
    ];
    for (path, text) in tree {
        fs::create_dir_all(work.join(path).parent().unwrap_or(&work))?;
        fs::write(work.join(path), text)?;
    }
    fs::create_dir(work.join("broken/sub"))?;
    fs::create_dir(work.join("locked/shut"))?;
    fs::create_dir(work.join("badindex"))?;
    fs::create_dir_all(work.join("dirindex/_index.md"))?;
    fs::create_dir(work.join("w/inner/area/deep"))?;
    fs::write(work.join("badindex/_index.md"), b"---\nname: \xe9\n---\n")?;
    fs::set_permissions(work.join("locked/shut"), fs::Permissions::from_mode(0o000))?;
    fs::set_permissions(work.join("shut/a"), fs::Permissions::from_mode(0o311))?;
    fs::set_permissions(
        work.join("closed/_index.md"),
        fs::Permissions::from_mode(0o000),
    )?;
    let work = work.to_string_lossy();
    let asked = [
        ("resolve_path", "broken", "name", "missing"),
        ("resolve_folder", "broken", "name", "sub"),
        ("resolve_path", "locked", "name", "missing"),
        ("path_to_name", "badindex", "path", ""),
        ("path_to_name", "closed", "path", ""),
        ("path_to_name", "dirindex", "path", ""),
        ("path_to_name", "fieldidx", "path", ""),
        ("resolve_folder", "shut", "name", "a/b/page"),
        ("path_to_name", "w", "path", "../x"),
        ("target_page", "w", "target", "/etc/hosts"),
        ("target_page", "w", "target", "notes.txt"),
        ("resolve_path", "w", "name", "app.config.md"),
        ("resolve_path", "w", "name", "team"),
        ("resolve_folder", "w", "name", "inner/area"),
        ("resolve_folder", "w", "name", "inner/area/deep"),
        ("resolve_folder", "w", "name", ".hidden"),
        ("resolve_folder", "w", "name", "drafts/page"),
        ("resolve_folder", "w", "name", "w/drafts"),
        ("resolve_folder", "w", "name", "w/missing/x"),
    ];
    let requests: Vec<String> = asked
        .iter()
        .map(|(name, root, parameter, value)| {
            format!(
                r#"{{"name": "{name}", "args": {{"root": "{work}/{root}", "{parameter}": "{value}"}}}}"#
            )
        })
        .collect();
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    let answered = probe(&sandbox, &requests);
    fs::set_permissions(
        sandbox.work().join("locked/shut"),
        fs::Permissions::from_mode(0o755),
    )?;
    fs::set_permissions(
        sandbox.work().join("closed/_index.md"),
        fs::Permissions::from_mode(0o644),
    )?;
    fs::set_permissions(
        sandbox.work().join("shut/a"),
        fs::Permissions::from_mode(0o755),
    )?;
    assert_snapshot!(answered?, @r#"
    {"raised":"ValueError","text":"The exclude block must be a JSON object in .wiki/settings.json."}
    {"raised":"ValueError","text":"The exclude block must be a JSON object in .wiki/settings.json."}
    {"raised":"PermissionError","text":"[Errno 13] Permission denied: '[ROOT]/work/locked/shut'"}
    {"raised":"PageDecodeError","text":"_index.md: not valid UTF-8 at byte 10; re-save the file as UTF-8"}
    {"raised":"PermissionError","text":"[Errno 13] Permission denied: '[ROOT]/work/closed/_index.md'"}
    {"raised":"IsADirectoryError","text":"[Errno 21] Is a directory: '[ROOT]/work/dirindex/_index.md'"}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"PermissionError","text":"[Errno 13] Permission denied: '[ROOT]/work/shut/a'"}
    {"invalid":"the argument for `path` is not a path below a wiki's root"}
    {"returned":null}
    {"returned":null}
    {"returned":["app.config.md",[]]}
    {"returned":["team/_index.md",[]]}
    {"returned":["inner/area","Path is inside the wiki at: [ROOT]/work/w/inner; nested wikis are not supported.",[]]}
    {"returned":["inner/area/deep","Path is inside the wiki at: [ROOT]/work/w/inner; nested wikis are not supported.",[]]}
    {"raised":"ValueError","text":"Path is inside an excluded directory: '.hidden'"}
    {"raised":"FileNotFoundError","text":"Wiki folder not found: 'drafts/page'"}
    {"raised":"FileNotFoundError","text":"Wiki folder not found: 'w/drafts'"}
    {"raised":"FileNotFoundError","text":"Wiki folder not found: 'w/missing/x'"}
    "#);
    Ok(())
}

/// Checks that a link folder, a target outside the wiki and a row's target
/// answer as v1 answers them: an absent folder noted, the folder that holds
/// a target, the entry a target no folder holds would need, the spelling of
/// what a target names and the index of a folder another wiki indexes, by
/// that wiki's own patterns and fence; the cause of a row's target the walk
/// takes out; and the target from the root a link takes, read from the root
/// and from a page's folder; and the errors of a guest's settings and of
/// the wiki's own. v1's answers to the same requests on the same
/// tree, from the reference side, are the ones below.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_link_folder_and_a_target_answer_as_v1_answers_them() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    fs::write(work.join(".gitignore"), "/guest/ignored/\n/w/fenced/\n")?;
    for folder in [
        "w/.wiki",
        "w/guides",
        "w/drafts",
        "w/fenced",
        "guest/.wiki",
        "guest/area",
        "guest/drafts",
        "guest/ignored",
        "shelf",
        "broken/.wiki",
        "broken/area",
        "bad/.wiki",
        "bad/guides",
    ] {
        fs::create_dir_all(work.join(folder))?;
    }
    fs::write(
        work.join("w/.wiki/settings.json"),
        r#"{"exclude": {"patterns": ["drafts/"]}, "links": {"external": ["../guest", "../shelf", "../absent", "../broken"]}}"#,
    )?;
    let broken = r#"{"exclude": {"patterns": [""]}}"#;
    fs::write(work.join("broken/.wiki/settings.json"), broken)?;
    let bad = r#"{"exclude": {"patterns": [""]}, "links": {"external": 7}}"#;
    fs::write(work.join("bad/.wiki/settings.json"), bad)?;
    fs::write(
        work.join("guest/.wiki/settings.json"),
        r#"{"exclude": {"patterns": ["drafts/"]}}"#,
    )?;
    for file in [
        "w/_index.md",
        "w/guides/_index.md",
        "w/guides/setup.md",
        "w/drafts/page.md",
        "w/fenced/page.md",
        "w/core.md",
        "guest/_index.md",
        "guest/area/_index.md",
        "guest/area/page.md",
        "guest/drafts/_index.md",
        "guest/ignored/_index.md",
        "shelf/notes.md",
        "shelf/file.txt",
        "broken/area/_index.md",
    ] {
        fs::write(work.join(file), "")?;
    }
    unix::fs::symlink("guides/setup.md", work.join("w/linked.md"))?;
    let root = work.join("w");
    let root = root.to_string_lossy();
    let mut requests = vec![format!(
        r#"{{"name": "link_folders", "args": {{"root": "{root}"}}}}"#
    )];
    for target in [
        "../guest/area",
        "../guest/area/page",
        "../guest/drafts",
        "../guest/ignored",
        "../shelf/notes",
        "../shelf/file.txt/below",
        "../absent/page",
        "../elsewhere/page",
        "./guides",
        "../guest",
        "../broken/area",
    ] {
        requests.push(format!(
            r#"{{"name": "external_target", "args": {{"root": "{root}", "target": "{target}"}}}}"#
        ));
    }
    for target in ["drafts/page", "fenced/page", "linked", "guides/setup"] {
        requests.push(format!(
            r#"{{"name": "skip_cause", "args": {{"root": "{root}", "target": "{target}"}}}}"#
        ));
    }
    for (path, target) in [
        ("guides/setup.md", "../core"),
        ("guides/setup.md", "."),
        ("guides/setup.md", "../../x"),
        ("core.md", "./guides"),
        ("core.md", "drafts"),
    ] {
        requests.push(format!(
            r#"{{"name": "canonical_link_target", "args": {{"root": "{root}", "path": "{path}", "target": "{target}"}}}}"#
        ));
    }
    let bad = work.join("bad");
    let bad = bad.to_string_lossy();
    requests.extend([
        format!(r#"{{"name": "link_folders", "args": {{"root": "{bad}"}}}}"#),
        format!(r#"{{"name": "external_target", "args": {{"root": "{bad}", "target": "x"}}}}"#),
        format!(r#"{{"name": "skip_cause", "args": {{"root": "{bad}", "target": ""}}}}"#),
        format!(
            r#"{{"name": "canonical_link_target", "args": {{"root": "{bad}", "path": "", "target": "guides"}}}}"#
        ),
    ]);
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":[null,["../absent"]]}
    {"returned":["../guest",null,"../guest/area/_index","../guest/area/_index",[]]}
    {"returned":["../guest",null,"../guest/area/page",null,[]]}
    {"returned":["../guest",null,"../guest/drafts",null,[]]}
    {"returned":["../guest",null,"../guest/ignored",null,[]]}
    {"returned":["../shelf",null,"../shelf/notes",null,[]]}
    {"returned":["../shelf",null,null,null,[]]}
    {"returned":["../absent",null,null,null,[]]}
    {"returned":[null,"../elsewhere",null,null,[]]}
    {"returned":[null,null,null,null,[]]}
    {"returned":["../guest",null,"../guest/_index","../guest/_index",[]]}
    {"raised":"ValueError","text":"links.external wiki '../broken': Invalid exclude.patterns pattern '': empty or whitespace-only pattern in .wiki/settings.json."}
    {"returned":["pattern","drafts/",[]]}
    {"returned":["gitignore",null,[]]}
    {"returned":["link",null,[]]}
    {"returned":[null,null,[]]}
    {"returned":[null,"core",[]]}
    {"returned":["_index","guides/_index",[]]}
    {"returned":[null,null,[]]}
    {"returned":["guides/_index","guides/_index",[]]}
    {"returned":["drafts","drafts",[]]}
    {"raised":"ValueError","text":"links.external must be a list of folder paths, got 7 in .wiki/settings.json."}
    {"raised":"ValueError","text":"links.external must be a list of folder paths, got 7 in .wiki/settings.json."}
    {"raised":"ValueError","text":"Invalid exclude.patterns pattern '': empty or whitespace-only pattern in .wiki/settings.json."}
    {"raised":"ValueError","text":"Invalid exclude.patterns pattern '': empty or whitespace-only pattern in .wiki/settings.json."}
    "#);
    Ok(())
}

/// Checks that a glob answers as v1's regex for it does: whether it matches a
/// path, the text of a glob that holds no wildcard, the pattern a wiki's list
/// names for each path, and the two patterns v1's translation runs.
#[test]
fn a_glob_answers_as_python_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r#"{"name": "translate", "args": {"pattern": "**/*.tmp", "path": "a/b/x.tmp"}}"#,
        r#"{"name": "translate", "args": {"pattern": "a/**", "path": "a"}}"#,
        r#"{"name": "translate", "args": {"pattern": "[!]-a]x", "path": "^x"}}"#,
        r#"{"name": "translate", "args": {"pattern": "[a-c-e]", "path": "-"}}"#,
        r#"{"name": "translate", "args": {"pattern": "a[.-0]c", "path": "a/c"}}"#,
        r#"{"name": "translate", "args": {"pattern": "x", "path": "a\nb/x"}}"#,
        r#"{"name": "translate", "args": {"pattern": "[z-a]", "path": "q"}}"#,
        r#"{"name": "translate", "args": {"pattern": "[!]", "path": "[!]"}}"#,
        r#"{"name": "translate", "args": {"pattern": "[ab-]", "path": "-"}}"#,
        r#"{"name": "translate", "args": {"pattern": "x[!z-a]", "path": "xq"}}"#,
        r#"{"name": "translate", "args": {"pattern": "a*b*c", "path": "ab"}}"#,
        r#"{"name": "translate", "args": {"pattern": "[b-a!-z]", "path": "-"}}"#,
        r#"{"name": "translate", "args": {"pattern": "a*b*c*d", "path": "axbcyd"}}"#,
        r#"{"name": "literal", "args": {"pattern": "/a/b/"}}"#,
        r#"{"name": "literal", "args": {"pattern": "vendor/"}}"#,
        r#"{"name": "literal", "args": {"pattern": "*.tmp"}}"#,
        r#"{"name": "exclusion_verdict", "args": {"patterns": ["*.md", "a", "a/b", "a"], "paths": ["a/b/c", "x\ny/a/z", "q.md", "", "z"]}}"#,
        r#"{"name": "exclusion_verdict", "args": {"patterns": [], "paths": ["a"]}}"#,
        r#"{"name": "exclusion_verdict", "args": {"patterns": "a", "paths": ["a"]}}"#,
        r#"{"name": "GLOB_STAR_RUN", "args": {"text": "a***b**"}}"#,
        r#"{"name": "GLOB_SET_OPERATOR", "args": {"text": "a&&b~|"}}"#,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r#"
    {"returned":true}
    {"returned":false}
    {"returned":false}
    {"returned":true}
    {"returned":false}
    {"returned":false}
    {"returned":false}
    {"returned":true}
    {"returned":true}
    {"returned":true}
    {"returned":false}
    {"returned":false}
    {"returned":true}
    {"returned":{"items":["a/b",false],"~":"tuple"}}
    {"returned":{"items":["vendor",true],"~":"tuple"}}
    {"returned":null}
    {"returned":["a",null,"*.md",null,null]}
    {"returned":[null]}
    {"invalid":"the argument for `patterns` is not a list of strings"}
    {"returned":{"finditer":[[[[1,4]],[]],[[[5,7]],[]]]}}
    {"returned":{"finditer":[[[[1,2],[1,2]],[]],[[[2,3],[2,3]],[]],[[[4,5],[4,5]],[]],[[[5,6],[5,6]],[]]]}}
    "#);
    Ok(())
}

/// Checks that a settings file answers v1's check of it: the warnings and
/// each policy of a file that passes, v1's error for one that fails, a
/// refusal for a naming pattern outside the regex gateway's set and for a
/// zone no folder of the search path holds a file of, and the rule each
/// name breaks, or v1's error for a naming block that fails. The two
/// patterns of the check answer as Python's do.
#[test]
fn a_settings_file_answers_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let files: [&[u8]; 7] = [
        br#"{"naming": {"validate": ["ascii"], "leading_digits": false, "deny": "$"}, "x": 1, "exclude": {"patterns": [" a"]}}"#,
        br#"{"map": {"desc_limit": 3}, "links": {"external": ["../x", "../x/"]}, "lint": {"strict": true}, "naming": {"pattern": "[a-z]+"}}"#,
        br#"{"timestamp": {"format": "%Y %j"}}"#,
        br#"{"map": {"indent": ["0123456789012345678901234567890123456789", "0123456789012345678901234567890123456789"]}}"#,
        br#"{"naming": {"pattern": "\\N{LATIN SMALL LETTER A}"}}"#,
        br#"{"timestamp": {"timezone": "No/Such_Zone"}}"#,
        b"\xef\xbb\xbf{}",
    ];
    let listed = |data: &[u8]| {
        let bytes: Vec<String> = data.iter().map(ToString::to_string).collect();
        format!("[{}]", bytes.join(", "))
    };
    let mut requests: Vec<String> = files
        .iter()
        .map(|data| {
            format!(
                r#"{{"name": "settings", "args": {{"data": {}}}}}"#,
                listed(data)
            )
        })
        .collect();
    requests.push(format!(
        r#"{{"name": "name_violation", "args": {{"data": {}, "names": ["ok", "1x", "a-b", "_index", ".x", "", "a$"]}}}}"#,
        listed(br#"{"naming": {"validate": ["identifier"]}}"#)
    ));
    requests.push(format!(
        r#"{{"name": "name_violation", "args": {{"data": {}, "names": ["ok"]}}}}"#,
        listed(br#"{"naming": 1}"#)
    ));
    requests.push(r#"{"name": "TIMESTAMP_DIRECTIVE", "args": {"text": "%Y%%%"}}"#.to_owned());
    requests.push(r#"{"name": "TIMESTAMP_TOKEN", "args": {"text": "a%zb%"}}"#.to_owned());
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":[[["naming.leading_digits", "naming.leading_digits is false without 'identifier' in naming.validate (it has no effect)"], ["x", "unknown key 'x' (ignored)"], ["exclude.patterns", "exclude.patterns entry ' a' starts or ends with a space (the space is part of the pattern)"]], [["ascii"], [], ["#", "$", "*", "/", "[", "\\", "]", "|"], null, 1, null, false, ["_index"]], ["%Y-%m-%dT%H:%M:%SZ", null], [-1, "  ", "..."], false, false, [" a"], []]}
    {"returned":[[], [[], [], ["#", "*", "/", "[", "\\", "]", "|"], "[a-z]+", 1, null, true, ["_index"]], ["%Y-%m-%dT%H:%M:%SZ", null], [3, "  ", "..."], false, true, [], [["../x", "[ROOT]/tmp/x"]]]}
    {"raised":"ValueError","text":"Unsupported timestamp.format directive '%j' (must be one of %Y, %m, %d, %H, %M, %S, %z, %%), got \"%Y %j\" in .wiki/settings.json."}
    {"raised":"ValueError","text":"map.indent must be a string, got [\"0123456789012345678901234567890123456789\", \"0123456789012345678901234567890123... in .wiki/settings.json."}
    {"refused":"naming.pattern of .wiki/settings.json is a regex this engine does not run: unsupported construct: named character"}
    {"refused":"Unknown timestamp.timezone 'No/Such_Zone' in .wiki/settings.json."}
    {"raised":"ValueError","text":"Cannot read .wiki/settings.json (it starts with a byte-order mark; remove the mark)."}
    {"returned":[null, null, "fails the 'identifier' rule", "a reserved name", "non-printable or a leading-dot name", "shorter than 1 character(s)", "fails the 'identifier' rule"]}
    {"raised":"ValueError","text":"The naming block must be a JSON object in .wiki/settings.json."}
    {"returned":{"finditer":[[[[0,2]],[]],[[[2,4]],[]],[[[4,5]],[]]]}}
    {"returned":{"finditer":[[[[0,1]],[]],[[[1,3]],[]],[[[3,4]],[]]]}}
    "##);
    Ok(())
}

/// Checks that the plan of a page answers as v1's does: a bare page adopted
/// with the title its heading seeds, or a heading of its name, a byte order
/// mark dropped, where its heading is blank too; a block repaired, its
/// unset title and category removed and the placeholder title seeded where
/// titles are required and the block holds none; a block that never closes,
/// that is no mapping, whose keys no writer reaches or whose repair would
/// break it, kept as it is written; a block a line of byte order marks
/// opens, which raises v1's `IndexError`; a repair that drops the mark
/// before a fence inside the block, so an index reads the block the fence
/// closes; and a stamp in a format of its own. A zone no folder holds is
/// refused, and an instant `WIKI_FREEZE_TIME` may not pin is no request.
#[test]
fn a_page_plan_answers_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "# A heading\n\nBody.\n", "path": "notes/a.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "\ufeffBody.\n", "path": "b.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": true, "text": "---\nname: old\ntitle:\ncategory: null\n---\n\n# Old\n", "path": "c.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "---\nname: x\n", "path": "d.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "---\n- a\n---\n", "path": "e.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "---\n{name: x}\n---\n", "path": "f.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "---\nname: 'a\nb: c\n---\n", "path": "g.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "---\n\ufeff\ufeff\ufeff\nname: n\n---\n", "path": "h.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%d.%m.%Y %H:%M %z", "zone": null, "titles_required": false, "text": "---\ntitle: Mine\n---\n\n# Other\n", "path": "i.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "---\ntags: [a,\ndesc: d\nk: v]\n---\n", "path": "j.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "#  \n\nBody.\n", "path": "k.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": true, "text": "---\nname: l\ntitle: Mine\n---\n\n# Mine\n", "path": "l.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "---\nname: x\n\ufeff---\ndesc: d\n---\n", "path": "m.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 1767323045, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": "Parity/None", "titles_required": false, "text": "# O\n", "path": "o.md"}}"##,
        r##"{"name": "plan_page", "args": {"instant": 253402300800, "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null, "titles_required": false, "text": "# P\n", "path": "p.md"}}"##,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":["2026-01-02T03:04:05Z","---\nname: notes/a\ntitle: A heading\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# A heading\n\nBody.\n",[["page_adopt","Adopted bare page: notes/a.md (frontmatter added; title: seeded from its H1)"]],[["returned",""],["returned","..."],["returned","..."]]]}
    {"returned":["2026-01-02T03:04:05Z","---\nname: b\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# b\n\nBody.\n",[["page_adopt","Adopted bare page: b.md (frontmatter added)"]],[["returned",""],["returned","..."],["returned","..."]]]}
    {"returned":["2026-01-02T03:04:05Z","---\nname: c\ntitle: null\ndesc: ...\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# c\n",[],[["returned",""],["returned","..."],["returned","..."]]]}
    {"returned":["2026-01-02T03:04:05Z","---\nname: x\n",[["frontmatter_malformed","Malformed frontmatter (no closing ---) in d.md"]],[["returned",""],["returned",null],["returned",null]]]}
    {"returned":["2026-01-02T03:04:05Z","---\n- a\n---\n",[["frontmatter_malformed","Malformed frontmatter (not a key: value mapping) in e.md"]],[["returned",""],["returned",null],["returned",null]]]}
    {"returned":["2026-01-02T03:04:05Z","---\n{name: x}\n---\n",[["frontmatter_malformed","Malformed frontmatter (keys are not column-0 key: value lines) in f.md"]],[["returned",""],["returned",null],["returned",null]]]}
    {"returned":["2026-01-02T03:04:05Z","---\nname: g\ndesc: ...\nb: c\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n",[],[["returned",""],["returned","..."],["returned","..."]]]}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":["02.01.2026 03:04 +0000","---\nname: i\ntitle: Mine\ndesc: ...\ncreated: 02.01.2026 03:04 +0000\nupdated: 02.01.2026 03:04 +0000\n---\n\n# Mine\n",[],[["returned",""],["returned","..."],["returned","..."]]]}
    {"returned":["2026-01-02T03:04:05Z","---\ntags: [a,\ndesc: d\nk: v]\n---\n",[["frontmatter_malformed","Malformed frontmatter (its repair would break the YAML) in j.md"]],[["returned",""],["returned","d"],["returned","d"]]]}
    {"returned":["2026-01-02T03:04:05Z","---\nname: k\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# k\n\nBody.\n",[["page_adopt","Adopted bare page: k.md (frontmatter added)"]],[["returned",""],["returned","..."],["returned","..."]]]}
    {"returned":["2026-01-02T03:04:05Z","---\nname: l\ntitle: Mine\ndesc: ...\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# Mine\n",[],[["returned",""],["returned","..."],["returned","..."]]]}
    {"returned":["2026-01-02T03:04:05Z","---\nname: m\n---\ndesc: d\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n",[],[["returned",""],["returned",null],["returned",null]]]}
    {"refused":"no folder of the search path holds a zone file named \"Parity/None\""}
    {"invalid":"the argument for `instant` is not an instant WIKI_FREEZE_TIME may pin"}
    "##);
    Ok(())
}

/// Checks that the plan of a run answers as v1's does, under CPython 3.14.6:
/// a wiki whose root index is missing, whose folder's index holds a row to
/// a page that is gone, one whose target an exclude pattern takes out and
/// one whose desc the page's own replaces, with a category on the page, and
/// beside it an index cut short; the same from its folder, and from a
/// folder that is not there; and the failures of a run, settings that fail
/// their check, a block whose key line holds no colon, in a folder's index
/// and in the root's, which names the wiki, a page that is not UTF-8, a
/// folder the walk cannot list, an index that cannot be read; and a root
/// that holds a NUL and an instant `WIKI_FREEZE_TIME` may not pin, which are
/// no requests.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_run_plan_answers_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let files: &[(&str, &[u8])] = &[
        ("w/.wiki/settings.json", br#"{"exclude": {"patterns": ["drafts/"]}}"#),
        (
            "w/core/_index.md",
            b"---\nname: core\ndesc: Core.\n---\n\n# core\n\n[[_index|..]]\n\n[[core/gone|gone]]: Gone.\n\n[[core/drafts/_index|drafts/]]: Drafts.\n\n[[core/a|a]]: Old.\n\n***\n",
        ),
        (
            "w/core/a.md",
            b"---\nname: core/a\ndesc: The a page.\ncategory: store\ncreated: c\nupdated: u\n---\n\n# core/a\n",
        ),
        ("w/core/drafts/_index.md", b""),
        ("w/cut/_index.md", b"---\nname: cut\n"),
        ("bad/.wiki/settings.json", br#"{"titles": {"required": 7}}"#),
        ("raising/.wiki/settings.json", b"{}"),
        ("raising/x/_index.md", "---\n\u{feff}\u{feff}\u{feff}\nname: n\n---\n".as_bytes()),
        ("unread/.wiki/settings.json", b"{}"),
        ("unread/p.md", b"\xff"),
        ("named/.wiki/settings.json", b"{}"),
        ("named/_index.md", "---\n\u{feff}\u{feff}\u{feff}\nname: n\n---\n".as_bytes()),
        ("unlisted/.wiki/settings.json", b"{}"),
        ("unlisted/shut/p.md", b"---\nname: shut/p\n---\n"),
        ("closed/.wiki/settings.json", b"{}"),
        ("closed/x/_index.md", b"---\nname: x\n---\n"),
    ];
    for (file, data) in files {
        let path = work.join(file);
        fs::create_dir_all(path.parent().unwrap_or(&work))?;
        fs::write(path, data)?;
    }
    let mut requests = Vec::new();
    for (tree, scope, instant) in [
        ("w", "", 1_767_323_045_i64),
        ("w", "core", 1_767_323_045),
        ("w", "missing", 1_767_323_045),
        ("bad", "", 1_767_323_045),
        ("raising", "", 1_767_323_045),
        ("unread", "", 1_767_323_045),
        ("named", "", 1_767_323_045),
        ("unlisted", "", 1_767_323_045),
        ("closed", "", 1_767_323_045),
        ("a\\u0000b", "", 1_767_323_045),
        ("w", "", 253_402_300_800),
    ] {
        let root = work.join(tree);
        let root = root.to_string_lossy();
        requests.push(format!(
            r#"{{"name": "plan", "args": {{"root": "{root}", "scope": "{scope}", "instant": {instant}}}}}"#
        ));
    }
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    let shut = work.join("unlisted/shut");
    let closed = work.join("closed/x/_index.md");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000))?;
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000))?;
    let answered = probe(&sandbox, &requests);
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o755))?;
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o644))?;
    assert_snapshot!(answered?, @r##"
    {"returned":["2026-01-02T03:04:05Z",[["core/a.md",null],["cut/_index.md",null],["core/_index.md","---\nname: core\ndesc: Core.\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# core\n\n[[_index|..]]\n\n[[core/a|[store] a]]: The a page.\n\n***\n"],["_index.md","---\nname: w\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# w\n\n[[core/_index|core/]]: Core.\n\n[[cut/_index|cut/]]: ...\n\n***\n"]],[["index_truncated","Empty or truncated index (no frontmatter) in cut/_index.md; restore it from git or delete it to rebuild"],["link_prune","Pruned link: [[core/gone|gone]] from core/_index.md"],["exclude_skip","Link targets an excluded path: [[core/drafts/_index|drafts/]] in core/_index.md (excluded by exclude.patterns 'drafts/'; excluded paths are not indexed)"],["link_prune","Pruned link: [[core/drafts/_index|drafts/]] from core/_index.md"],["desc_overwrite","Overwrote desc: [[core/a|[store] a]] in core/_index.md (the page frontmatter desc wins; edit it in core/a.md)"],["index_create","New index: _index.md (fill in its desc)"],["link_add","New link: [[core/_index|core/]] in _index.md"],["link_add","New link: [[cut/_index|cut/]] in _index.md"]],[]]}
    {"returned":["2026-01-02T03:04:05Z",[["core/a.md",null],["core/_index.md","---\nname: core\ndesc: Core.\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# core\n\n[[_index|..]]\n\n[[core/a|[store] a]]: The a page.\n\n***\n"]],[["link_prune","Pruned link: [[core/gone|gone]] from core/_index.md"],["exclude_skip","Link targets an excluded path: [[core/drafts/_index|drafts/]] in core/_index.md (excluded by exclude.patterns 'drafts/'; excluded paths are not indexed)"],["link_prune","Pruned link: [[core/drafts/_index|drafts/]] from core/_index.md"],["desc_overwrite","Overwrote desc: [[core/a|[store] a]] in core/_index.md (the page frontmatter desc wins; edit it in core/a.md)"]],[]]}
    {"returned":["2026-01-02T03:04:05Z",[],[],[]]}
    {"raised":"ValueError","text":"titles.required must be a boolean, got 7 in .wiki/settings.json."}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"PageDecodeError","text":"p.md: not valid UTF-8 at byte 0; re-save the file as UTF-8"}
    {"raised":"IndexError","text":"list index out of range"}
    {"raised":"PermissionError","text":"[Errno 13] Permission denied: '[ROOT]/work/unlisted/shut'"}
    {"raised":"PermissionError","text":"[Errno 13] Permission denied: '[ROOT]/work/closed/x/_index.md'"}
    {"invalid":"the tree of the request cannot be built: lstat: embedded null character in path"}
    {"invalid":"the argument for `instant` is not an instant WIKI_FREEZE_TIME may pin"}
    "##);
    Ok(())
}

/// Checks that an index's rows and block answer as v1's do, under CPython
/// 3.14.6: entries whose names the naming policy refuses; a row to a link,
/// one to an excluded page and one to a page git ignores, each pruned with
/// its cause; a child index that is a link out of the root, whose desc
/// stays and whose category labels the row; a page linked by its whole name
/// beside a file of its stem, a file that is no page and a desc a page
/// gives on lines an index reads as structure; blocks kept as they are
/// written; and a placeholder title where titles are required.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn an_index_plan_answers_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let page = |name: &str, extra: &str| {
        format!(
            "---\nname: {name}\ndesc: The {name} page.\n{extra}created: c\nupdated: u\n---\n\n# {name}\n"
        )
    };
    let files: Vec<(&str, String)> = vec![
        (".gitignore", "/w/in/ignored.md\n".to_owned()),
        (
            "w/.wiki/settings.json",
            r#"{"exclude": {"patterns": ["in/skip.md"]}, "naming": {"deny": "|#"}}"#.to_owned(),
        ),
        ("w/ok.md", page("ok", "")),
        ("w/bad|name.md", page("bad|name", "")),
        ("w/bad#dir/p.md", page("bad#dir/p", "")),
        ("w/in/p.md", page("in/p", "")),
        ("w/in/skip.md", page("in/skip", "")),
        ("w/in/ignored.md", page("in/ignored", "")),
        (
            "w/in/_index.md",
            "---\nname: in\n---\n\n# in\n\n[[_index|..]]\n\n[[in/sym|sym]]: S.\n\n[[in/skip|skip]]: K.\n\n[[in/ignored|ignored]]: I.\n\n***\n".to_owned(),
        ),
        ("w/out/real.md", page("out/real", "")),
        ("w/ext/p.md", page("ext/p", "")),
        (
            "outside.md",
            "---\nname: outside\ndesc: Outside.\ncategory: far\n---\n".to_owned(),
        ),
        ("w/rows/Makefile", "all:\n".to_owned()),
        ("w/rows/Makefile.md", page("rows/Makefile", "")),
        ("w/rows/fig.png", "png".to_owned()),
        (
            "w/rows/cat.md",
            "---\nname: rows/cat\ndesc: |-\n  Line one\n  ***\n  [[x|y]]: z\ncategory: store\n---\n".to_owned(),
        ),
        ("t/.wiki/settings.json", r#"{"titles": {"required": true}}"#.to_owned()),
        ("t/f/p.md", page("f/p", "")),
        ("k/.wiki/settings.json", "{}".to_owned()),
        ("k/list/_index.md", "---\n- an item\n---\n".to_owned()),
        ("k/flow/_index.md", "---\n{name: flow}\n---\n".to_owned()),
        ("k/broken/_index.md", "---\ntags: [a,\ndesc: d\nk: v]\n---\n".to_owned()),
    ];
    for (file, text) in &files {
        let path = work.join(file);
        fs::create_dir_all(path.parent().unwrap_or(&work))?;
        fs::write(path, text)?;
    }
    unix::fs::symlink("../out/real.md", work.join("w/in/sym.md"))?;
    unix::fs::symlink("../../outside.md", work.join("w/ext/_index.md"))?;
    let mut requests = Vec::new();
    for (tree, scope) in [("w", ""), ("t", ""), ("k", "")] {
        let root = work.join(tree);
        let root = root.to_string_lossy();
        requests.push(format!(
            r#"{{"name": "plan", "args": {{"root": "{root}", "scope": "{scope}", "instant": 1767323045}}}}"#
        ));
    }
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":["2026-01-02T03:04:05Z",[["bad|name.md",null],["ok.md",null],["bad#dir/p.md",null],["ext/p.md",null],["in/p.md",null],["out/real.md",null],["rows/Makefile.md",null],["rows/cat.md","---\nname: rows/cat\ndesc: |-\n  Line one\n  ***\n  [[x|y]]: z\ncategory: store\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n"],["rows/_index.md","---\nname: rows\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# rows\n\n[[_index|..]]\n\n[[rows/cat|[store] cat]]: Line one\n\\***\n[\\[x|y]]: z\n\n[[rows/Makefile|Makefile]]: ...\n\n[[rows/Makefile.md|Makefile.md]]: The rows/Makefile page.\n\n[[rows/fig.png|fig.png]]: ...\n\n***\n"],["out/_index.md","---\nname: out\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# out\n\n[[_index|..]]\n\n[[out/real|real]]: The out/real page.\n\n***\n"],["in/_index.md","---\nname: in\ndesc: ...\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# in\n\n[[_index|..]]\n\n[[in/p|p]]: The in/p page.\n\n***\n"],["ext/_index.md","---\nname: ext\ndesc: Outside.\ncategory: far\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# ext\n\n[[_index|..]]\n\n[[ext/p|p]]: The ext/p page.\n\n***\n"],["bad#dir/_index.md","---\nname: bad#dir\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# bad#dir\n\n[[_index|..]]\n\n[[bad#dir/p|p]]: The bad#dir/p page.\n\n***\n"],["_index.md","---\nname: w\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# w\n\n[[ext/_index|[far] ext/]]: ...\n\n[[in/_index|in/]]: ...\n\n[[ok|ok]]: The ok page.\n\n[[out/_index|out/]]: ...\n\n[[rows/_index|rows/]]: ...\n\n***\n"]],[["index_create","New index: rows/_index.md (fill in its desc)"],["link_add","New link: [[rows/Makefile|Makefile]] in rows/_index.md"],["link_add","New link: [[rows/Makefile.md|Makefile.md]] in rows/_index.md"],["link_add","New link: [[rows/cat|[store] cat]] in rows/_index.md"],["link_add","New link: [[rows/fig.png|fig.png]] in rows/_index.md"],["index_create","New index: out/_index.md (fill in its desc)"],["link_add","New link: [[out/real|real]] in out/_index.md"],["symlink_skip","Link targets a symlink: [[in/sym|sym]] in in/_index.md (symlinked files are not indexed)"],["link_prune","Pruned link: [[in/sym|sym]] from in/_index.md"],["exclude_skip","Link targets an excluded path: [[in/skip|skip]] in in/_index.md (excluded by exclude.patterns 'in/skip.md'; excluded paths are not indexed)"],["link_prune","Pruned link: [[in/skip|skip]] from in/_index.md"],["gitignore_skip","Link targets a gitignored path: [[in/ignored|ignored]] in in/_index.md (gitignored paths are not indexed)"],["link_prune","Pruned link: [[in/ignored|ignored]] from in/_index.md"],["link_add","New link: [[in/p|p]] in in/_index.md"],["link_add","New link: [[ext/p|p]] in ext/_index.md"],["index_create","New index: bad#dir/_index.md (fill in its desc)"],["link_add","New link: [[bad#dir/p|p]] in bad#dir/_index.md"],["index_create","New index: _index.md (fill in its desc)"],["name_skip","Skipping bad#dir: invalid name (contains a denied character)"],["name_skip","Skipping bad|name.md: invalid name (contains a denied character)"],["link_add","New link: [[ext/_index|[far] ext/]] in _index.md"],["link_add","New link: [[in/_index|in/]] in _index.md"],["link_add","New link: [[out/_index|out/]] in _index.md"],["link_add","New link: [[rows/_index|rows/]] in _index.md"],["link_add","New link: [[ok|ok]] in _index.md"]],[]]}
    {"returned":["2026-01-02T03:04:05Z",[["f/p.md","---\nname: f/p\ntitle: null\ndesc: The f/p page.\ncreated: c\nupdated: u\n---\n\n# f/p\n"],["f/_index.md","---\nname: f\ntitle: null\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# f\n\n[[_index|..]]\n\n[[f/p|p]]: The f/p page.\n\n***\n"],["_index.md","---\nname: t\ntitle: null\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# t\n\n[[f/_index|f/]]: ...\n\n***\n"]],[["index_create","New index: f/_index.md (fill in its desc)"],["link_add","New link: [[f/p|p]] in f/_index.md"],["index_create","New index: _index.md (fill in its desc)"],["link_add","New link: [[f/_index|f/]] in _index.md"]],[]]}
    {"returned":["2026-01-02T03:04:05Z",[["list/_index.md",null],["flow/_index.md",null],["broken/_index.md",null],["_index.md","---\nname: k\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# k\n\n[[broken/_index|broken/]]: d\n\n[[flow/_index|flow/]]: ...\n\n[[list/_index|list/]]: ...\n\n***\n"]],[["frontmatter_malformed","Malformed frontmatter (not a key: value mapping) in list/_index.md"],["frontmatter_malformed","Malformed frontmatter (keys are not column-0 key: value lines) in flow/_index.md"],["frontmatter_malformed","Malformed frontmatter (its repair would break the YAML) in broken/_index.md"],["index_create","New index: _index.md (fill in its desc)"],["link_add","New link: [[broken/_index|broken/]] in _index.md"],["link_add","New link: [[flow/_index|flow/]] in _index.md"],["link_add","New link: [[list/_index|list/]] in _index.md"]],[]]}
    "##);
    Ok(())
}

/// Checks that the readers of a block's stamps answer as v1's do, each
/// under CPython 3.14.6 and the same search path: the `updated` stamp of no
/// text, of a text with no block, of a block and of a field whose key line
/// holds no colon, which raises v1's `IndexError`; the moment of a stamp
/// with no offset inside the hour a zone's spring skips and the hour its
/// autumn repeats, at the offset before each, of a stamp with an offset,
/// whose zone is the policy's only where it is UTC's, and of a stamp that
/// does not read; a zone no folder holds, refused, a zone file v1 refuses,
/// a key `zoneinfo` takes for no zone, and a format v1 does not take; the
/// stamps a merge settles, where the later by the clock wins across the
/// hour the spring skips; and whether a file's last write is the stamping
/// write, across the hour the autumn repeats, to the microsecond with a
/// fraction carried into the next second, and before the epoch.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_stamp_reads_back_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let zones = sandbox.work().join("zones");
    fs::create_dir_all(zones.join("Parity"))?;
    // A zone of TZif data seven hours west of UTC, and six from the spring
    // of 2020 to its autumn: the two transitions, the type each leads to,
    // and the two types.
    let mut zone = b"TZif".to_vec();
    zone.extend([0; 16]);
    for count in [0_u32, 0, 0, 2, 2, 8] {
        zone.extend(count.to_be_bytes());
    }
    for instant in [1_583_658_000_i32, 1_604_217_600] {
        zone.extend(instant.to_be_bytes());
    }
    zone.extend([1, 0]);
    zone.extend((-25_200_i32).to_be_bytes());
    zone.extend([0, 0]);
    zone.extend((-21_600_i32).to_be_bytes());
    zone.extend(b"\x01\x04MST\x00MDT\x00");
    fs::write(zones.join("Parity/Shifting"), &zone)?;
    fs::write(zones.join("Parity/Text"), "no zone")?;
    let requests = [
        r##"{"name": "updated_stamp", "args": {"text": null}}"##,
        r##"{"name": "updated_stamp", "args": {"text": "Text.\n"}}"##,
        r##"{"name": "updated_stamp", "args": {"text": "---\nname: page\nupdated: u\n---\n"}}"##,
        r##"{"name": "updated_stamp", "args": {"text": "---\n\ufeff\ufeff\ufeff\nupdated:\n  - a\n---\n"}}"##,
        r##"{"name": "stamp_instant", "args": {"stamp": "2020-03-08T02:30:00", "format": "%Y-%m-%dT%H:%M:%S", "zone": "Parity/Shifting"}}"##,
        r##"{"name": "stamp_instant", "args": {"stamp": "2020-11-01T01:30:00", "format": "%Y-%m-%dT%H:%M:%S", "zone": "Parity/Shifting"}}"##,
        r##"{"name": "stamp_instant", "args": {"stamp": "2026-01-02T03:04:05+0530", "format": "%Y-%m-%dT%H:%M:%S%z", "zone": null}}"##,
        r##"{"name": "stamp_instant", "args": {"stamp": "2026-01-02T03:04:05+0000", "format": "%Y-%m-%dT%H:%M:%S%z", "zone": null}}"##,
        r##"{"name": "stamp_instant", "args": {"stamp": "yesterday", "format": "%Y-%m-%d", "zone": null}}"##,
        r##"{"name": "stamp_instant", "args": {"stamp": "2026-01-02", "format": "%Y-%m-%d", "zone": "Parity/None"}}"##,
        r##"{"name": "stamp_instant", "args": {"stamp": "2026-01-02", "format": "%Y-%m-%d", "zone": "Parity/Text"}}"##,
        r##"{"name": "stamp_instant", "args": {"stamp": "2026-01-02", "format": "%Y-%m-%d", "zone": "Parity/../Parity/Shifting"}}"##,
        r##"{"name": "stamp_instant", "args": {"stamp": "2026-01-02", "format": "%j", "zone": null}}"##,
        r##"{"name": "settle_stamps", "args": {"base": "---\nname: page\nupdated: 2026-01-01T00:00:00Z\n---\n", "ours": "---\nname: page\ncreated: 2026-01-02T00:00:00Z\nupdated: 2026-01-01T00:00:00Z\n---\n", "theirs": "---\nname: page\ncreated: 2026-01-01T00:00:00Z\nupdated: 2026-01-02T00:00:00Z\n---\n", "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null}}"##,
        r##"{"name": "settle_stamps", "args": {"base": "---\nupdated: 2020-03-08T02:30:00\n---\n", "ours": "---\nupdated: 2020-03-08T02:30:00\n---\n", "theirs": "---\nupdated: 2020-03-08T03:10:00\n---\n", "format": "%Y-%m-%dT%H:%M:%S", "zone": "Parity/Shifting"}}"##,
        r##"{"name": "settle_stamps", "args": {"base": "---\nupdated: 2026-01-01T00:00:00Z\n---\n", "ours": "---\n\ufeff\ufeff\ufeff\nupdated: 2026-01-01T00:00:00Z\n---\n", "theirs": "---\nupdated: 2026-01-02T00:00:00Z\n---\n", "format": "%Y-%m-%dT%H:%M:%SZ", "zone": null}}"##,
        r##"{"name": "last_write_stamped", "args": {"stamp": "2020-11-01T01:30:00", "seconds": 1604219410, "nanoseconds": 0, "format": "%Y-%m-%dT%H:%M:%S", "zone": "Parity/Shifting"}}"##,
        r##"{"name": "last_write_stamped", "args": {"stamp": "2020-01-01T07:00:00", "seconds": 1577862059, "nanoseconds": 999999000, "format": "%Y-%m-%dT%H:%M:%S", "zone": null}}"##,
        r##"{"name": "last_write_stamped", "args": {"stamp": "2020-01-01T07:00:00", "seconds": 1577862059, "nanoseconds": 999999600, "format": "%Y-%m-%dT%H:%M:%S", "zone": null}}"##,
        r##"{"name": "last_write_stamped", "args": {"stamp": "1969-12-31T23:59:30", "seconds": -2, "nanoseconds": 500000000, "format": "%Y-%m-%dT%H:%M:%S", "zone": null}}"##,
        r##"{"name": "last_write_stamped", "args": {"stamp": "2020-01-01", "seconds": 1577862000, "nanoseconds": 0, "format": "%Y-%m-%d", "zone": "Parity/None"}}"##,
        r##"{"name": "last_write_stamped", "args": {"stamp": "2020-01-01", "seconds": 0, "nanoseconds": 1000000000, "format": "%Y-%m-%d", "zone": null}}"##,
    ];
    let path = sandbox.work().join("requests");
    fs::write(&path, requests.join("\n") + "\n")?;
    let mut command = sandbox.command(&["_probe"]);
    command.env("PYTHONTZPATH", &zones).stdin(File::open(path)?);
    assert_snapshot!(sandbox.observe(command)?, @r##"
    {"returned":null}
    {"returned":null}
    {"returned":"u"}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":[[2020,3,8,2,30,0],-25200000000,1583659800000000,true]}
    {"returned":[[2020,11,1,1,30,0],-21600000000,1604215800000000,true]}
    {"returned":[[2026,1,2,3,4,5],19800000000,1767303245000000,false]}
    {"returned":[[2026,1,2,3,4,5],0,1767323045000000,true]}
    {"returned":null}
    {"refused":"no folder of the search path holds a zone file named \"Parity/None\""}
    {"raised":"ValueError","text":"it holds no TZif data"}
    {"returned":null}
    {"invalid":"the argument for `format` is not a format of the directives v1 takes"}
    {"returned":["---\nname: page\ncreated: 2026-01-01T00:00:00Z\nupdated: 2026-01-02T00:00:00Z\n---\n","---\nname: page\ncreated: 2026-01-01T00:00:00Z\nupdated: 2026-01-02T00:00:00Z\n---\n"]}
    {"returned":["---\nupdated: 2020-03-08T03:10:00\n---\n","---\nupdated: 2020-03-08T03:10:00\n---\n"]}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":true}
    {"returned":true}
    {"returned":false}
    {"returned":true}
    {"refused":"no folder of the search path holds a zone file named \"Parity/None\""}
    {"invalid":"the argument for `nanoseconds` is not a count of nanoseconds below a second"}
    "##);
    Ok(())
}

/// Checks that the write of one file answers as v1's does: a file that
/// holds the text the plan read is written and stamped; one that holds the
/// planned text is left, silently; one that holds another text, or is gone,
/// is left with the notice; one whose line ends alone change is written and
/// not stamped; a new file is written; and a restamp that meets a field
/// whose first line holds no colon raises v1's `IndexError`.
#[test]
fn a_write_of_one_file_answers_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r##"{"name": "apply_plan", "args": {"baseline": "---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "planned": "---\nname: page\ndesc: Another.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "disk": "---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "now": "2026-01-02T03:04:05Z"}}"##,
        r##"{"name": "apply_plan", "args": {"baseline": "---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "planned": "---\nname: page\ndesc: Another.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "disk": "---\nname: page\ndesc: Another.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "now": "2026-01-02T03:04:05Z"}}"##,
        r##"{"name": "apply_plan", "args": {"baseline": "---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "planned": "---\nname: page\ndesc: Another.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "disk": "---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\nx\n", "now": "2026-01-02T03:04:05Z"}}"##,
        r##"{"name": "apply_plan", "args": {"baseline": "---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "planned": "---\nname: page\ndesc: Another.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "disk": null, "now": "2026-01-02T03:04:05Z"}}"##,
        r##"{"name": "apply_plan", "args": {"baseline": "---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "planned": "---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "disk": "---\r\nname: page\r\ndesc: A page.\r\nupdated: 2025-01-01T00:00:00Z\r\n---\r\n\r\n# page\r\n", "now": "2026-01-02T03:04:05Z"}}"##,
        r##"{"name": "apply_plan", "args": {"baseline": null, "planned": "---\nname: page\ndesc: Another.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n", "disk": null, "now": "2026-01-02T03:04:05Z"}}"##,
        r##"{"name": "apply_plan", "args": {"baseline": "a\n", "planned": "---\n\ufeff\ufeff\ufeff\nupdated: u\n---\n", "disk": "a\n", "now": "2026-01-02T03:04:05Z"}}"##,
    ];
    // A file's mode is the one a new file takes, which the umask decides,
    // so it reads as `new`.
    let new = File::create(sandbox.work().join("new"))?
        .metadata()?
        .permissions()
        .mode()
        & 0o777;
    let answers = probe(&sandbox, &requests)?
        .to_string()
        .replace(&format!("],{new},"), "],new,");
    assert_snapshot!(answers, @r##"
    {"returned":["---\nname: page\ndesc: Another.\nupdated: 2026-01-02T03:04:05Z\n---\n\n# page\n",true,[],new,0]}
    {"returned":["---\nname: page\ndesc: Another.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n",false,[],new,0]}
    {"returned":["---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\nx\n",false,[["write_skip","Skipping page.md: changed during update; re-run `wiki update`"]],new,0]}
    {"returned":[null,false,[["write_skip","Skipping page.md: changed during update; re-run `wiki update`"]],null,0]}
    {"returned":["---\nname: page\ndesc: A page.\nupdated: 2025-01-01T00:00:00Z\n---\n\n# page\n",true,[],new,0]}
    {"returned":["---\nname: page\ndesc: Another.\nupdated: 2026-01-02T03:04:05Z\n---\n\n# page\n",true,[],new,0]}
    {"raised":"IndexError","text":"list index out of range"}
    "##);
    Ok(())
}

/// Checks that the scan of a page for merge conflict markers answers as
/// v1's does: the lines a marker opens, inside fenced code too, but not a
/// line of six; whether a page holds a conflict, which a `no-lint` region
/// hides and fenced code does not; and the pattern a marker line matches.
#[test]
fn a_conflict_scan_answers_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r##"{"name": "conflict_marker_lines", "args": {"text": "# C\n\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> branch\n<<<<<<\n```\n<<<<<<<\n```\n"}}"##,
        r##"{"name": "merge_hint_lines", "args": {"text": "---\n<!-- redo the merge, and delete this line when resolving -->\nname: c\n---\ndelete this line when resolving --\n"}}"##,
        r##"{"name": "conflicted", "args": {"text": "# C\n\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> branch\n"}}"##,
        r##"{"name": "conflicted", "args": {"text": "# T\n\n<!-- start: no-lint -->\n<<<<<<< HEAD\n<!-- end: no-lint -->\n"}}"##,
        r##"{"name": "conflicted", "args": {"text": "# T\n\n```\n<<<<<<< HEAD\n```\n"}}"##,
        r##"{"name": "CONFLICT_MARKER", "args": {"text": "<<<<<<< HEAD"}}"##,
        r##"{"name": "CONFLICT_MARKER", "args": {"text": "<<<<<<"}}"##,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":[3,7,10]}
    {"returned":[2]}
    {"returned":true}
    {"returned":false}
    {"returned":true}
    {"returned":{"match":[[[0,8],[0,7],[7,8]],[]]}}
    {"returned":{"match":null}}
    "##);
    Ok(())
}

/// Checks that the checks of one file answer as v1's do, under CPython
/// 3.14.6: a page with a nested and a dangling region, a diff, a desc a
/// comment cut, a missing title, a stamp that does not read and the two
/// wrap mangles, one in the desc's lines; an index whose rows lack a period
/// and whose content below the delimiter holds controls; a quoted LaTeX
/// desc, a title that is a list and a stamp that is one; a block a strict
/// reader rejects; a block a line of byte order marks opens, which raises
/// v1's `IndexError`; a text whose carriage returns alone differ from the
/// planned text; a final newline alone; a block the planner refuses; a
/// diff whose blank context at its end goes, a stamp that reads, one that is
/// a list and a control with no letter of its own; a bad escape's remedy; a
/// mapping indented as a whole, whose fields no line places; and a format
/// v1 does not take.
#[test]
fn a_file_lint_answers_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        r##"{"name": "lint_file", "args": {"text": "---\nname: a\ndesc: a well-\n  known # cut\ncreated: soon\n---\n\n# A\n\nText\n- wrapped\n<!-- start: no-lint -->\n<!-- start: no-lint -->\n", "path": "notes/a.md", "planned": "---\nname: a\ndesc: a well-\n  known # cut\ncreated: soon\n---\n\n# A\n\nText\n- wrapped\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": true}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\nname: b\ndesc: ...\n---\n\n# B\n\n[[../_index|..]]: Up\n[[c|c]]: No period\n[[d|d]]: ...\n***\n\nNote \f here and \u0001 there.\n", "path": "b/_index.md", "planned": "---\nname: b\ndesc: ...\n---\n\n# B\n\n[[../_index|..]]: Up\n[[c|c]]: No period\n[[d|d]]: ...\n***\n\nNote \f here and \u0001 there.\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\nname: c\ndesc: \"\\frac{a}{b}.\"\ntitle: [x, y]\nupdated:\n  - 2026\n---\n\n# \u0001C\n\nA \u000b.\n", "path": "c.md", "planned": "---\nname: c\ndesc: \"\\frac{a}{b}.\"\ntitle: [x, y]\nupdated:\n  - 2026\n---\n\n# \u0001C\n\nA \u000b.\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\nname: d\ndesc: a: b\n---\n", "path": "d.md", "planned": "---\nname: d\ndesc: a: b\n---\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\n\ufeff\ufeff\ufeff\ndesc:\n  - a\n---\n", "path": "e.md", "planned": "---\n\ufeff\ufeff\ufeff\ndesc:\n  - a\n---\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\r\nname: f\r\ndesc: F.\r\n---\r\n", "path": "f.md", "planned": "---\nname: f\ndesc: F.\n---\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\nname: g\ndesc: G.\n---", "path": "g.md", "planned": "---\nname: g\ndesc: G.\n---\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\nname: h\ndesc: H.\ntags: [a,\n---\n", "path": "h.md", "planned": "---\nname: h\ndesc: H.\ntags: [a,\n---\n", "refusal": "its repair would break the YAML", "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\nname: \"\\x01\"\ndesc: ''\ncreated: 2026-01-02T03:04:05Z\nupdated: [2026, 1]\n---\n\n# K\n\nText\n\n\n", "path": "k.md", "planned": "---\nname: \"\\x01\"\ndesc: ''\ncreated: 2026-01-02T03:04:05Z\nupdated: [2026, 1]\n---\n\n# K\n\nOther\n\n\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\ndesc: \"bad \\q escape.\"\n---\n", "path": "l.md", "planned": "---\ndesc: \"bad \\q escape.\"\n---\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "---\n  name: x\n  desc: \"\\f\"\n  title: [a]\n  created: [b]\n---\n", "path": "m.md", "planned": "---\n  name: x\n  desc: \"\\f\"\n  title: [a]\n  created: [b]\n---\n", "refusal": null, "format": "%Y-%m-%dT%H:%M:%SZ", "titles_required": false}}"##,
        r##"{"name": "lint_file", "args": {"text": "# N\n", "path": "n.md", "planned": "# N\n", "refusal": null, "format": "%Q", "titles_required": false}}"##,
    ];
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "region_marker"], ["path", "notes/a.md"], ["text", "notes/a.md: Nested '<!-- start: no-lint -->' (line 13)"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "region_marker"], ["path", "notes/a.md"], ["text", "notes/a.md: Dangling '<!-- start: no-lint -->' (line 12)"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "requires_update"], ["path", "notes/a.md"], ["text", "notes/a.md: Requires update\n    @@ -9,5 +9,3 @@\n\n     Text\n     - wrapped\n    -<!-- start: no-lint -->\n    -<!-- start: no-lint -->"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "missing_period"], ["path", "notes/a.md"], ["text", "notes/a.md: Missing period in desc (the text after ' #' is a YAML comment; quote the value if it was meant as text)"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "missing_title"], ["path", "notes/a.md"], ["text", "notes/a.md: Missing title (author a value)"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "unparseable_stamp"], ["path", "notes/a.md"], ["field", "created"], ["value", "soon"], ["text", "notes/a.md: Unparseable created: stamp 'soon' (expected timestamp format '%Y-%m-%dT%H:%M:%SZ'; a changed timestamp.format needs existing stamps rewritten by hand)"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "hyphen_dangle"], ["path", "notes/a.md"], ["line", 3], ["text", "notes/a.md: Hyphen dangle (line 3): the line break splits a hyphenated word; rejoin the wrapped line"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "wrapped_marker"], ["path", "notes/a.md"], ["line", 11], ["text", "notes/a.md: Wrapped list marker (line 11): the line reads as a list item; rejoin the wrapped line or open a real list after a blank line"]]}], []]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "missing_period"], ["path", "b/_index.md"], ["target", "c"], ["label", "c"], ["text", "b/_index.md: Missing period in [[c|c]]"]]}], [{"~": "map", "items": [["severity", "note"], ["kind", "desc_missing"], ["path", "b/_index.md"], ["text", "b/_index.md: Needs desc"]]}, {"~": "map", "items": [["severity", "note"], ["kind", "content_control_character"], ["path", "b/_index.md"], ["line", 13], ["character", "U+000C"], ["count", 2], ["text", "b/_index.md: Control character in content (line 13): U+000C, the first of 2"]]}]]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "unparseable_stamp"], ["path", "c.md"], ["field", "updated"], ["value", "- 2026"], ["text", "c.md: Unparseable updated: stamp '- 2026' (expected timestamp format '%Y-%m-%dT%H:%M:%SZ'; a changed timestamp.format needs existing stamps rewritten by hand)"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "control_character"], ["path", "c.md"], ["field", "desc"], ["line", 3], ["characters", ["U+000C"]], ["text", "c.md: Control character in desc (line 3): U+000C (\\f); a backslash starts an escape inside double quotes, so write LaTeX in single quotes or a block scalar, or double each backslash"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "nonscalar_field"], ["path", "c.md"], ["field", "title"], ["line", 4], ["text", "c.md: Mapping or list in title (line 4): a strict reader finds no text there, so quote the value or write it as a >- block"]]}], [{"~": "map", "items": [["severity", "note"], ["kind", "content_control_character"], ["path", "c.md"], ["line", 11], ["character", "U+000B"], ["count", 1], ["text", "c.md: Control character in content (line 11): U+000B"]]}]]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "missing_period"], ["path", "d.md"], ["text", "d.md: Missing period in desc"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "invalid_yaml"], ["path", "d.md"], ["line", 3], ["reason", "mapping values are not allowed in this context"], ["text", "d.md: Invalid YAML frontmatter (line 3): mapping values are not allowed in this context; a strict reader drops the whole block, so quote or rewrite the value"]]}], []]}
    {"raised":"IndexError","text":"list index out of range"}
    {"returned":[[], []]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "requires_update"], ["path", "g.md"], ["text", "g.md: Requires update (final newline differs)"]]}], []]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "malformed_frontmatter"], ["path", "h.md"], ["text", "h.md: Malformed frontmatter (its repair would break the YAML)"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "invalid_yaml"], ["path", "h.md"], ["line", 4], ["reason", "did not find expected node content"], ["text", "h.md: Invalid YAML frontmatter (line 4): did not find expected node content; a strict reader drops the whole block, so quote or rewrite the value"]]}], []]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "requires_update"], ["path", "k.md"], ["text", "k.md: Requires update\n    @@ -7,6 +7,6 @@\n\n     # K\n\n    -Text\n    +Other"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "unparseable_stamp"], ["path", "k.md"], ["field", "updated"], ["value", "[2026, 1]"], ["text", "k.md: Unparseable updated: stamp '[2026, 1]' (expected timestamp format '%Y-%m-%dT%H:%M:%SZ'; a changed timestamp.format needs existing stamps rewritten by hand)"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "control_character"], ["path", "k.md"], ["field", "name"], ["line", 2], ["characters", ["U+0001"]], ["text", "k.md: Control character in name (line 2): U+0001; a backslash starts an escape inside double quotes, so write LaTeX in single quotes or a block scalar, or double each backslash"]]}], []]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "invalid_yaml"], ["path", "l.md"], ["line", 2], ["reason", "found unknown escape character"], ["text", "l.md: Invalid YAML frontmatter (line 2): found unknown escape character; a backslash starts an escape inside double quotes, so write LaTeX in single quotes or a block scalar, or double each backslash"]]}], []]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "missing_period"], ["path", "m.md"], ["text", "m.md: Missing period in desc"]]}], []]}
    {"invalid":"the argument for `format` is not a format of the directives v1 takes"}
    "##);
    Ok(())
}

/// Checks that the checks of a file's wikilinks answer as v1's do: given
/// prose with a relative link, a stale one with display text and an
/// outside one, and a stale link under `lint.strict`; a page's own body and
/// an index's own text below its delimiter, with a guest's directory link;
/// a guest whose settings fail; the wiki's own settings that fail; and the
/// spans of `WIKILINK`. v1's answers to the same requests on the same tree,
/// from the reference side, are the ones below.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_files_wikilinks_answer_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    for folder in [
        "w/.wiki",
        "w/guides",
        "guest/.wiki",
        "guest/area",
        "broken/.wiki",
        "broken/area",
        "bad/.wiki",
    ] {
        fs::create_dir_all(work.join(folder))?;
    }
    for (file, text) in [
        (
            "w/.wiki/settings.json",
            r#"{"links": {"external": ["../guest", "../broken"]}}"#,
        ),
        ("w/_index.md", "# W\n\n***\n\n[[nothing]] and [[guides]]\n"),
        (
            "w/guides/setup.md",
            "---\nname: setup\n---\n\n# Setup\n\n[[../guest/area]] and [[gone]]\n",
        ),
        ("guest/.wiki/settings.json", "{}"),
        ("guest/_index.md", ""),
        ("guest/area/_index.md", ""),
        (
            "broken/.wiki/settings.json",
            r#"{"exclude": {"patterns": [""]}}"#,
        ),
        ("broken/area/_index.md", ""),
        ("bad/.wiki/settings.json", r#"{"links": {"external": 7}}"#),
    ] {
        fs::write(work.join(file), text)?;
    }
    let root = work.join("w");
    let root = root.to_string_lossy();
    let bad = work.join("bad");
    let bad = bad.to_string_lossy();
    let requests = [
        format!(
            r#"{{"name": "lint_stale_links", "args": {{"root": "{root}", "path": "page.md", "content": "[[./guides/setup]] [[nothing|N]] [[../elsewhere/x]]", "strict": false}}}}"#
        ),
        format!(
            r#"{{"name": "lint_stale_links", "args": {{"root": "{root}", "path": "page.md", "content": "[[nothing]] `[[code]]`", "strict": true}}}}"#
        ),
        format!(
            r#"{{"name": "lint_stale_links", "args": {{"root": "{root}", "path": "guides/setup.md", "content": null, "strict": false}}}}"#
        ),
        format!(
            r#"{{"name": "lint_stale_links", "args": {{"root": "{root}", "path": "_index.md", "content": null, "strict": false}}}}"#
        ),
        format!(
            r#"{{"name": "lint_stale_links", "args": {{"root": "{root}", "path": "page.md", "content": "[[gone]] [[../broken/area]]", "strict": false}}}}"#
        ),
        format!(
            r#"{{"name": "lint_stale_links", "args": {{"root": "{bad}", "path": "page.md", "content": "[[x]]", "strict": false}}}}"#
        ),
        r#"{"name": "WIKILINK", "args": {"text": "[[a|b]] [[c\\|d]] [[e]] [[open\nline"}}"#
            .to_owned(),
    ];
    let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
    assert_snapshot!(probe(&sandbox, &requests)?, @r##"
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "relative_link"], ["path", "page.md"], ["target", "./guides/setup"], ["canonical", "guides/setup"], ["text", "page.md: Link [[./guides/setup]] points inside the wiki through './' or '../' (use [[guides/setup]])"]]}, {"~": "map", "items": [["severity", "issue"], ["kind", "outside_link"], ["path", "page.md"], ["target", "../elsewhere/x"], ["folder", "../elsewhere"], ["text", "page.md: Link [[../elsewhere/x]] points outside every links.external folder (add '../elsewhere' to links.external in .wiki/settings.json to allow it)"]]}], [{"~": "map", "items": [["severity", "note"], ["kind", "link_stale"], ["path", "page.md"], ["target", "nothing|N"], ["text", "page.md: Stale link [[nothing|N]]"]]}]]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "link_stale"], ["path", "page.md"], ["target", "nothing"], ["text", "page.md: Stale link [[nothing]]"]]}], []]}
    {"returned":[[{"~": "map", "items": [["severity", "issue"], ["kind", "directory_link"], ["path", "guides/setup.md"], ["target", "../guest/area"], ["canonical", "../guest/area/_index"], ["text", "guides/setup.md: Link [[../guest/area]] targets a folder, not a page (use [[../guest/area/_index]])"]]}], [{"~": "map", "items": [["severity", "note"], ["kind", "link_stale"], ["path", "guides/setup.md"], ["target", "gone"], ["text", "guides/setup.md: Stale link [[gone]]"]]}]]}
    {"returned":[[], [{"~": "map", "items": [["severity", "note"], ["kind", "link_stale"], ["path", "_index.md"], ["target", "nothing"], ["text", "_index.md: Stale link [[nothing]]"]]}]]}
    {"raised":"ValueError","text":"links.external wiki '../broken': Invalid exclude.patterns pattern '': empty or whitespace-only pattern in .wiki/settings.json."}
    {"raised":"ValueError","text":"links.external must be a list of folder paths, got 7 in .wiki/settings.json."}
    {"returned":{"finditer":[[[[0,5],[2,3],[4,5]],[]],[[[8,14],[10,12],[13,14]],[]],[[[17,20],[19,20],null],[]],[[[23,34],[25,34],null],[]]]}}
    "##);
    Ok(())
}
