//! Page plans, scoped wiki plans and merge conflict markers.
//!
//! A single page takes its name from a temporary file and its timestamp
//! policy from the request. A scoped plan uses the supplied wiki's settings.
//! Both use a pinned instant in seconds since the Unix epoch.

use std::any;
use std::fs;
use std::path::Path;

use serde_json::Value;
use serde_json::json;
use wiki_core::Run;
use wiki_core::clock;
use wiki_core::conflict;
use wiki_core::name;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::plan::PagePlan;
use wiki_core::plan::Plan;
use wiki_core::plan::PlanError;
use wiki_core::plan::PlanPageError;
use wiki_core::settings::TimestampPolicy;
use wiki_core::walk::Listing;
use wiki_pytext::time::DateTime;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::format::patterns::gateway;
use crate::app::probe::notice;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::settings;
use crate::app::probe::stamp;
use crate::app::probe::tree;
use crate::app::probe::walk;

pub(super) const ENTRIES: &[ProbeEntry] = &[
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

pub(super) const PATTERNS: &[PatternEntry] = &[gateway!(
    CONFLICT_MARKER,
    wiki_core::conflict::CONFLICT_MARKER,
    [Match]
)];

/// Reports the planned text, notices and fields available to the parent index.
///
/// Each field carries its own value or `IndexError`, since the index reads
/// fields independently.
#[expect(
    clippy::disallowed_methods,
    reason = "the probe sets up a private fixture before the engine reads it"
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
    let now = pinned_stamp(&policy, instant)?;
    tree::in_temp(arguments, |folder| {
        let page = folder.join(path.as_str());
        fs::create_dir_all(page.parent().unwrap_or(folder))
            .map_err(InvalidRequestError::Unbuilt)?;
        fs::write(&page, b"").map_err(InvalidRequestError::Unbuilt)?;
        let name = name::entry_name(folder, &path);
        let planned = match plan::plan_page(&path, &name, text, &now, titles_required) {
            Ok(planned) => planned,
            Err(PlanPageError::NoKeyLine { .. }) => return Ok(probe::past_list()),
        };
        Ok(ProbeOutcome::Returned(page_reply(&now, planned)))
    })
}

/// Plans a scope directly after validating the wiki's settings.
///
/// The probe skips command-line name resolution, so a scope may be below
/// a symlink out of the tree. Plan notices include their text. Notices from
/// the walk and planning pass contribute their kinds in emission order.
fn planned_run(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let root = arguments.text("root")?;
    let scope = arguments.relative_path("scope")?;
    let instant = arguments.wide_integer("instant")?;
    let root = tree::resolve(Path::new(root), arguments.cwd()?)?;
    let settings = arguments.config.settings(root);
    let checked = settings
        .validate()
        .and_then(|()| Ok((settings.timestamp()?, settings.titles_required()?)));
    let (policy, titles_required) = match checked {
        Ok(checked) => checked,
        Err(error) => return Ok(settings::failed(&error)),
    };
    let now = pinned_stamp(policy, instant)?;
    let context = arguments.context;
    let mut listing = Listing::from_settings(&settings, &arguments.config.git);
    let Run {
        result,
        mut notices,
    } = listing.walk(&scope, context);
    let tree = match result {
        Ok(tree) => tree,
        Err(error) => return Ok(walk::failed(&error)),
    };
    let planned = plan::plan(
        &mut listing,
        &settings,
        tree,
        now.clone(),
        titles_required,
        &Listed::default(),
        context,
    );
    notices.extend(planned.notices);
    let plan = match planned.result {
        Ok(plan) => plan,
        Err(error) => return Ok(failed(&error)),
    };
    Ok(ProbeOutcome::Returned(json!([
        now,
        files(&plan),
        notice::described(plan.notices()),
        notice::kinds(&notices)
    ])))
}

/// Returns files in planning order, with null for unchanged text.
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

/// Checks the clock's precondition in the requested zone before formatting.
fn pinned_stamp(policy: &TimestampPolicy, instant: i64) -> Result<String, InvalidRequestError> {
    if DateTime::fromtimestamp(instant, &policy.zone).is_err() {
        return Err(InvalidRequestError::WrongType {
            name: "instant",
            expected: "an instant WIKI_FREEZE_TIME may pin",
        });
    }
    Ok(clock::utc_now(policy, Some(instant)))
}

fn failed(error: &PlanError) -> ProbeOutcome {
    match error {
        PlanError::Read(read) => ProbeOutcome::Raised {
            exception: PythonException::of_read_error(read),
            text: error.to_string(),
        },
        PlanError::Page(PlanPageError::NoKeyLine { .. })
        | PlanError::Index(PlanPageError::NoKeyLine { .. }) => probe::past_list(),
        PlanError::Walk(error) => walk::failed(error),
        error => ProbeOutcome::Refused(probe::chain(error)),
    }
}

fn page_reply(now: &str, planned: PagePlan) -> Value {
    let notices = notice::described(&planned.notices);
    let fields = planned.fields;
    let category = field(fields.category.map(Value::from));
    let desc = field(fields.desc.map(Value::from));
    let planned_desc = field(fields.planned_desc.map(Value::from));
    json!([now, planned.text, notices, [category, desc, planned_desc]])
}

/// A field with no colon on its first line raises `IndexError` when read.
fn field<E>(read: Result<Value, E>) -> Value {
    match read {
        Ok(value) => json!(["returned", value]),
        Err(_) => json!([
            "raised",
            PythonException::IndexError.name(),
            probe::LIST_INDEX_ERROR
        ]),
    }
}
