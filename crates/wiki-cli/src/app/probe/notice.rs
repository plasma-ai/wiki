//! Notice fields and their human-readable and JSON representations.

use std::any;

use serde_json::Value;
use wiki_core::notice;
use wiki_core::notice::Level;
use wiki_core::notice::Notice;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;

use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::TAG;
use crate::app::probe::TUPLE;
use crate::app::probe::pytext;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(super) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "notice",
    home: || any::type_name_of_val(&Notice::row),
    answer: notice,
}];

/// Returns the notice text, its `lint --json` row and the level name.
///
/// Optional fields may be absent or null. The default reason for malformed
/// frontmatter is an unclosed block.
fn notice(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let kind = arguments.text("kind")?;
    let mut fields = Fields(arguments.mapping("fields")?);
    let notice = match kind {
        "index_create" => Notice::IndexCreate {
            path: fields.text("path")?,
        },
        "page_adopt" => Notice::PageAdopt {
            path: fields.text("path")?,
            title: fields.optional_text("title")?,
        },
        "restamp" => Notice::Restamp {
            path: fields.text("path")?,
        },
        "link_add" => Notice::LinkAdd {
            path: fields.text("path")?,
            target: fields.text("target")?,
            label: fields.text("label")?,
        },
        "link_prune" => Notice::LinkPrune {
            path: fields.text("path")?,
            target: fields.text("target")?,
            label: fields.text("label")?,
        },
        "desc_overwrite" => Notice::DescOverwrite {
            path: fields.text("path")?,
            target: fields.text("target")?,
            label: fields.text("label")?,
            page: fields.optional_text("page")?,
        },
        "name_skip" => Notice::NameSkip {
            path: fields.text("path")?,
            reason: fields.text("reason")?,
        },
        "symlink_skip" => Notice::SymlinkSkip {
            path: fields.text("path")?,
            target: fields.text("target")?,
            label: fields.text("label")?,
        },
        "exclude_skip" => Notice::ExcludeSkip {
            path: fields.text("path")?,
            target: fields.text("target")?,
            label: fields.text("label")?,
            pattern: fields.text("pattern")?,
        },
        "gitignore_skip" => Notice::GitignoreSkip {
            path: fields.text("path")?,
            target: fields.text("target")?,
            label: fields.text("label")?,
        },
        "git_fence_unavailable" => Notice::GitFenceUnavailable,
        "path_untrackable" => Notice::PathUntrackable {
            path: fields.text("path")?.into_bytes(),
            source: fields.text("source")?.into_bytes(),
            line: fields.count("line")?,
            pattern: fields.text("pattern")?.into_bytes(),
        },
        "merge_driver_unconfigured" => Notice::MergeDriverUnconfigured,
        "page_merge_unmapped" => Notice::PageMergeUnmapped,
        "write_skip" => Notice::WriteSkip {
            path: fields.text("path")?,
        },
        "read_skip" => Notice::ReadSkip {
            path: fields.text("path")?,
        },
        "frontmatter_malformed" => Notice::FrontmatterMalformed {
            path: fields.text("path")?,
            reason: fields
                .optional_text("reason")?
                .unwrap_or_else(|| notice::UNCLOSED.to_owned()),
        },
        "index_truncated" => Notice::IndexTruncated {
            path: fields.text("path")?,
        },
        "index_markerless" => Notice::IndexMarkerless {
            path: fields.text("path")?,
        },
        "settings_restore" => Notice::SettingsRestore {
            path: fields.text("path")?,
        },
        "settings_warning" => Notice::SettingsWarning {
            path: fields.text("path")?,
            key: fields.text("key")?,
            reason: fields.text("reason")?,
        },
        "cache_restore" => Notice::CacheRestore {
            path: fields.text("path")?,
        },
        "desc_missing" => Notice::DescMissing {
            path: fields.text("path")?,
        },
        "desc_long" => Notice::DescLong {
            path: fields.text("path")?,
            length: fields.count("length")?,
        },
        "content_empty" => Notice::ContentEmpty {
            path: fields.text("path")?,
        },
        "crlf_notice" => Notice::CrlfNotice {
            path: fields.text("path")?,
        },
        "content_control_character" => Notice::ContentControlCharacter {
            path: fields.text("path")?,
            line: fields.count("line")?,
            character: fields.text("character")?,
            count: fields.count("count")?,
        },
        "link_stale" => Notice::LinkStale {
            path: fields.text("path")?,
            target: fields.text("target")?,
            canonical: fields.optional_text("canonical")?,
        },
        "link_folder_missing" => Notice::LinkFolderMissing {
            folder: fields.text("folder")?,
        },
        "resolver_notice" => {
            let text = fields.text("text")?;
            Notice::ResolverNotice {
                diagnostic: text.clone(),
                text,
            }
        }
        _ => {
            return Err(InvalidRequestError::WrongType {
                name: "kind",
                expected: "a kind of notice",
            });
        }
    };
    fields.finish()?;
    let level = match notice.level() {
        Level::Info => "INFO",
        Level::Warning => "WARNING",
    };
    let items = vec![
        json::Value::Str(notice.description()),
        pytext::json::answered(notice.row()),
        json::Value::Str(level.to_owned()),
    ];
    let answer = json::Value::Dict(vec![
        (TAG.to_owned(), json::Value::Str(TUPLE.to_owned())),
        ("items".to_owned(), json::Value::List(items)),
    ]);
    Ok(ProbeOutcome::Written(json::dumps(
        &answer,
        DumpOptions::default(),
    )))
}

/// Returns notice kinds in emission order, including duplicates.
pub(super) fn kinds(notices: &[Notice]) -> Vec<&'static str> {
    notices.iter().map(Notice::kind).collect()
}

/// Pairs each notice with the line the command reports.
pub(super) fn described(notices: &[Notice]) -> Vec<Value> {
    notices
        .iter()
        .map(|notice| serde_json::json!([notice.kind(), notice.description()]))
        .collect()
}

/// Notice fields that have not yet been consumed.
struct Fields<'a>(Vec<(&'a str, &'a Value)>);

impl Fields<'_> {
    fn text(&mut self, name: &'static str) -> Result<String, InvalidRequestError> {
        match self.take(name) {
            Some(Value::String(text)) => Ok(text.clone()),
            _ => Err(wrong(name, "a string")),
        }
    }

    fn optional_text(&mut self, name: &'static str) -> Result<Option<String>, InvalidRequestError> {
        match self.take(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(wrong(name, "a string or null")),
        }
    }

    fn count(&mut self, name: &'static str) -> Result<usize, InvalidRequestError> {
        self.take(name)
            .and_then(Value::as_u64)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or_else(|| wrong(name, "a count"))
    }

    /// Rejects fields that do not belong to this kind of notice.
    fn finish(self) -> Result<(), InvalidRequestError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(wrong("fields", "the fields of the kind"))
        }
    }

    fn take(&mut self, name: &str) -> Option<&Value> {
        let at = self.0.iter().position(|(key, _)| *key == name)?;
        Some(self.0.remove(at).1)
    }
}

fn wrong(name: &'static str, expected: &'static str) -> InvalidRequestError {
    InvalidRequestError::WrongType { name, expected }
}
