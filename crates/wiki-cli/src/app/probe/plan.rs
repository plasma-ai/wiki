//! The plan of a run and the scan of a file for merge conflict markers, each
//! function under the name the reference side's names state, and the
//! scan's pattern under the name its row of the format map states.
//!
//! A page is planned as stage A plans it: its name read from an empty file
//! at its path, below a wiki's root of its own that is removed once the
//! page is planned, and its stamp the one the run's clock writes of a
//! pinned instant under the request's timestamp policy, which is read as
//! the probe of the stamps reads one. A run's plan is made of a tree on
//! disk, which the harness gives both sides at the same absolute path,
//! under the wiki's own settings.

use std::any;
use std::fs;
use std::io;
use std::path::Path;

use serde_json::Value;
use serde_json::json;
use wiki_core::Run;
use wiki_core::clock;
use wiki_core::conflict;
use wiki_core::name;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::plan::PagePlan;
use wiki_core::plan::Plan;
use wiki_core::plan::PlanError;
use wiki_core::plan::PlanPageError;
use wiki_core::read::ReadError;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::path;
use wiki_pytext::time::DateTime;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::format::patterns;
use crate::app::probe::format::patterns::Operation;
use crate::app::probe::pytext::path as tree;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::settings;
use crate::app::probe::stamp;
use crate::app::probe::walk;

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "plan_page",
        home: || any::type_name_of_val(&plan::plan_page),
        answer: plan_page,
    },
    ProbeEntry {
        name: "plan",
        home: || any::type_name_of_val(&plan::plan),
        answer: planned_run,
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
        name: "merge_hint_lines",
        home: || any::type_name_of_val(&conflict::merge_hint_lines),
        answer: |arguments| {
            let text = arguments.text("text")?;
            let lines = conflict::merge_hint_lines(text);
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
#[expect(
    clippy::disallowed_methods,
    reason = "the probe writes a file of a tree of its own, which nothing reads yet"
)]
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
        fs::create_dir_all(page.parent().unwrap_or(&folder))
            .map_err(InvalidRequestError::Unbuilt)?;
        fs::write(&page, b"").map_err(InvalidRequestError::Unbuilt)?;
        let name = name::entry_name(&folder, &path);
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

/// Answers the plan of the wiki at `root` from its folder `scope`, stamped
/// at the pinned instant `instant`, in seconds since the epoch, under the
/// wiki's own settings, as v1's `_plan` makes it after `update` checks the
/// settings.
///
/// The answer lists the stamp; each file of the plan in its order, as its
/// path and the text a write gives it, or `None` where that is the text
/// read; each notice of the plan as its kind and its line; and the kind of
/// each notice the walk and the plan emit as they run, in their order. A
/// failure of the settings, of the walk or of the plan is answered as v1
/// raises it. `scope` is any folder below the root, as v1's `_plan` takes
/// one, one below a link out of the root among them: no command's check of
/// a typed name comes first.
fn planned_run(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = arguments.text("root")?;
    let scope = arguments.relative_path("scope")?;
    let instant = arguments.wide_integer("instant")?;
    let cwd = arguments.cwd().ok_or_else(|| {
        InvalidRequestError::Unbuilt(io::Error::other("the working folder cannot be read"))
    })?;
    let root = path::realpath(Path::new(root), cwd)
        .map_err(|error| InvalidRequestError::Unbuilt(io::Error::other(error)))?;
    let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
    let checked = settings
        .validate()
        .and_then(|()| Ok((settings.timestamp()?, settings.titles_required()?)));
    let (policy, titles_required) = match checked {
        Ok(checked) => checked,
        Err(error) => return Ok(settings::failed(&error)),
    };
    // NOTE: The clock takes an instant the command line pins, which falls in
    // the years Python's datetime holds in any zone.
    if DateTime::fromtimestamp(instant, &policy.zone).is_err() {
        return Err(InvalidRequestError::WrongType {
            name: "instant",
            expected: "an instant WIKI_FREEZE_TIME may pin",
        });
    }
    let now = clock::utc_now(policy, Some(instant));
    let context = arguments.context();
    let mut listing = Listing::new(root, PatternSource::Settings(&settings), arguments.git());
    let Run {
        result,
        mut notices,
    } = listing.walk(&scope, context);
    let tree = match result {
        Ok(tree) => tree,
        Err(error) => return Ok(walk::failed(&error)),
    };
    let Run {
        result,
        notices: emitted,
    } = plan::plan(
        &mut listing,
        &settings,
        tree,
        now.clone(),
        titles_required,
        &Listed::default(),
        context,
    );
    notices.extend(emitted);
    let plan = match result {
        Ok(plan) => plan,
        Err(error) => return Ok(failed(&error)),
    };
    let kinds: Vec<&str> = notices.iter().map(Notice::kind).collect();
    Ok(ProbeOutcome::Returned(json!([
        now,
        files(&plan),
        described(plan.notices()),
        kinds
    ])))
}

/// Returns each file of `plan` as the answer of a run's plan lists it.
fn files(plan: &Plan) -> Vec<Value> {
    plan.files()
        .map(|(position, path)| {
            let written = plan
                .kept(position)
                .filter(|kept| kept.is_rewritten())
                .map(|kept| kept.text());
            json!([path.as_str(), written])
        })
        .collect()
}

/// Returns each of `notices` as its kind and its line.
fn described(notices: &[Notice]) -> Vec<Value> {
    notices
        .iter()
        .map(|notice| json!([notice.kind(), notice.description()]))
        .collect()
}

/// Returns the answer of a plan that fails, as v1 raises the failure: a
/// refusal where the engine refuses what v1 runs.
fn failed(error: &PlanError) -> ProbeOutcome {
    match error {
        PlanError::Read(read) => ProbeOutcome::Raised {
            exception: match read {
                ReadError::Decode { .. } => PythonException::PageDecodeError,
                ReadError::Os { error, .. } => PythonException::of_os_error(error),
                ReadError::NotFile { .. } => PythonException::ValueError,
            },
            text: error.to_string(),
        },
        PlanError::Page(PlanPageError::NoKeyLine { .. })
        | PlanError::Index(PlanPageError::NoKeyLine { .. }) => probe::past_list(),
        PlanError::Walk(error) => walk::failed(error),
        error => ProbeOutcome::Refused(probe::chain(error)),
    }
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
