//! The plan of a run and the scan of a file for merge conflict markers, each
//! function under the name the reference side's names state, and the
//! scan's pattern under the name its row of `parity/format_map.toml`
//! states.
//!
//! A page is planned as stage A plans it: its name read from an empty file
//! at its path, below a wiki's root of its own that is removed once the
//! page is planned, and its stamp the one the run's clock writes of a
//! pinned instant under the request's timestamp policy, which is read as
//! the probe of the stamps reads one.

use std::any;
use std::fs;
use std::io;

use serde_json::Value;
use serde_json::json;
use wiki_core::clock;
use wiki_core::conflict;
use wiki_core::name;
use wiki_core::plan;
use wiki_core::plan::PagePlan;
use wiki_core::plan::PlanPageError;
use wiki_pytext::time::DateTime;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::format::patterns;
use crate::app::probe::format::patterns::Operation;
use crate::app::probe::pytext::path as tree;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::stamp;

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "plan_page",
        home: || any::type_name_of_val(&plan::plan_page),
        answer: plan_page,
    },
    ProbeEntry {
        name: "conflict_marker_lines",
        home: || any::type_name_of_val(&conflict::conflict_marker_lines),
        answer: |arguments| {
            let text = arguments.text("text")?;
            let lines = conflict::conflict_marker_lines(text);
            Ok(ProbeOutcome::Returned(json!(lines)))
        },
    },
    ProbeEntry {
        name: "conflicted",
        home: || any::type_name_of_val(&conflict::is_conflicted),
        answer: |arguments| {
            let text = arguments.text("text")?;
            Ok(ProbeOutcome::Returned(json!(conflict::is_conflicted(text))))
        },
    },
];

/// The patterns, with the operations v1 calls on each.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[PatternEntry {
    name: "CONFLICT_MARKER",
    home: "wiki_core::conflict::CONFLICT_MARKER",
    text: Some(|| conflict::CONFLICT_MARKER.as_str()),
    flags: || conflict::CONFLICT_MARKER.flags(),
    operations: &[Operation::Match],
    answer: |arguments| {
        patterns::operated(&conflict::CONFLICT_MARKER, &[Operation::Match], arguments)
    },
}];

/// Answers the plan of the page `path` whose text is `text`, stamped at
/// the pinned instant `instant`, in seconds since the epoch, under the
/// timestamp policy of `format` in `zone`, a key of `zoneinfo` or `None` for
/// UTC, and the titles policy `titles_required`.
///
/// The answer lists the stamp, the planned text, each notice as its kind
/// and its line, and what an index reads of the planned block: its category
/// and its desc as a write leaves the block, and its desc as it stands, each
/// as `["returned", value]` or `["raised", "IndexError", text]`. A plan that
/// meets a field whose first line holds no colon raises v1's `IndexError`.
fn plan_page(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let path = arguments.relative_path("path")?;
    let instant = arguments.wide_integer("instant")?;
    let titles_required = arguments.boolean("titles_required")?;
    let policy = match stamp::policy(arguments)? {
        Ok(policy) => policy,
        Err(outcome) => return Ok(outcome),
    };
    // NOTE: The clock takes an instant the command line pins, which falls in
    // the years Python's datetime holds in any zone.
    if DateTime::fromtimestamp(instant, &policy.zone).is_err() {
        return Err(InvalidRequestError::WrongType {
            name: "instant",
            expected: "an instant WIKI_FREEZE_TIME may pin",
        });
    }
    let now = clock::utc_now(&policy, Some(instant));
    let folder = tree::fresh(arguments.temp()).map_err(InvalidRequestError::Unbuilt)?;
    let outcome = (|| {
        let page = folder.join(path.as_str());
        if let Some(parent) = page.parent() {
            fs::create_dir_all(parent).map_err(InvalidRequestError::Unbuilt)?;
        }
        fs::write(&page, b"").map_err(InvalidRequestError::Unbuilt)?;
        let name = name::path_to_name(&folder, &path)
            .map_err(|error| InvalidRequestError::Unbuilt(io::Error::other(error.to_string())))?;
        let planned = match plan::plan_page(&path, &name, text, &now, titles_required) {
            Ok(planned) => planned,
            Err(PlanPageError::NoKeyLine { .. }) => return Ok(probe::past_list()),
        };
        Ok(ProbeOutcome::Returned(answered(&now, planned)))
    })();
    let removed = fs::remove_dir_all(&folder);
    let outcome = outcome?;
    removed.map_err(InvalidRequestError::Unbuilt)?;
    Ok(outcome)
}

/// Returns the answer of a plan stamped `now`.
fn answered(now: &str, planned: PagePlan) -> Value {
    let notices: Vec<Value> = planned
        .notices
        .iter()
        .map(|notice| json!([notice.kind(), notice.description()]))
        .collect();
    let fields = planned.fields;
    let category = field(fields.category.map(Value::from));
    let desc = field(fields.desc.map(Value::from));
    let planned_desc = field(fields.planned_desc.map(Value::from));
    json!([now, planned.text, notices, [category, desc, planned_desc]])
}

/// Returns a field as the answer gives it: its value, or the `IndexError`
/// v1 raises where its read meets a field whose first line holds no colon.
fn field<E>(read: Result<Value, E>) -> Value {
    match read {
        Ok(value) => json!(["returned", value]),
        Err(_) => json!(["raised", "IndexError", "list index out of range"]),
    }
}
