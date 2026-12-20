//! The notices of the engine: each kind under the name `lint --json` gives
//! it, made with its fields, and rendered as v1's event and `lint --json`
//! render it.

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

/// The entry, under the name of the reference side's function.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "notice",
    home: || any::type_name_of_val(&Notice::row),
    answer: notice,
}];

/// Answers the line, the row of `lint --json` and the name of the level of
/// the notice of `kind` that `fields` give, as a tuple.
///
/// A field that is optional in v1's event may be left out or `None`, and a
/// malformed frontmatter's reason may be left out, which gives v1's default.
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

/// The fields of a request's notice, which its kind takes one by one.
struct Fields<'a>(Vec<(&'a str, &'a Value)>);

impl Fields<'_> {
    /// Takes the field `name`, a text.
    fn text(&mut self, name: &'static str) -> Result<String, InvalidRequestError> {
        match self.take(name) {
            Some(Value::String(text)) => Ok(text.clone()),
            _ => Err(wrong(name, "a string")),
        }
    }

    /// Takes the field `name`, a text, `None` or left out.
    fn optional_text(&mut self, name: &'static str) -> Result<Option<String>, InvalidRequestError> {
        match self.take(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(wrong(name, "a string or null")),
        }
    }

    /// Takes the field `name`, a count: an integer that is not negative.
    fn count(&mut self, name: &'static str) -> Result<usize, InvalidRequestError> {
        self.take(name)
            .and_then(Value::as_u64)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or_else(|| wrong(name, "a count"))
    }

    /// Checks that the kind took every field the request gives.
    fn finish(self) -> Result<(), InvalidRequestError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(wrong("fields", "the fields of the kind"))
        }
    }

    /// Removes the field `name`, and returns its value where it is given.
    fn take(&mut self, name: &str) -> Option<&Value> {
        let at = self.0.iter().position(|(key, _)| *key == name)?;
        Some(self.0.remove(at).1)
    }
}

/// Returns the refusal of a request whose field `name` is not `expected`.
fn wrong(name: &'static str, expected: &'static str) -> InvalidRequestError {
    InvalidRequestError::WrongType { name, expected }
}
