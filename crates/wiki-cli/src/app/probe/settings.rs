//! Settings validation, effective policies and name checks.
//!
//! The request supplies the bytes of a temporary settings file. Unsupported
//! patterns and missing zone files are refusals. Other settings errors
//! raise Python's `ValueError`.

use std::any;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use wiki_core::settings;
use wiki_core::settings::CheckSettingsError;
use wiki_core::settings::Settings;
use wiki_core::settings::ValidateNameError;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Value;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::format::patterns::gateway;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::tree;

pub(super) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "settings",
        home: || any::type_name_of_val(&Settings::validate),
        answer: checked,
    },
    ProbeEntry {
        name: "name_violation",
        home: || any::type_name_of_val(&Settings::name_violation),
        answer: name_violation,
    },
];

pub(super) const PATTERNS: &[PatternEntry] = &[
    gateway!(
        TIMESTAMP_DIRECTIVE,
        wiki_core::settings::TIMESTAMP_DIRECTIVE,
        [Finditer]
    ),
    gateway!(
        TIMESTAMP_TOKEN,
        wiki_core::settings::TIMESTAMP_TOKEN,
        [Finditer]
    ),
];

/// Returns the first validation error or the warnings and effective policies.
///
/// Reserved names follow code point order. A null zone denotes UTC, -1
/// means no description limit and `<root>` stands for the resolved wiki root.
fn checked(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let data = arguments.bytes("data")?;
    in_wiki(arguments, &data, |settings, root| {
        match policies(settings, root) {
            Ok(answer) => ProbeOutcome::Written(json::dumps(&answer, DumpOptions::default())),
            Err(error) => failed(&error),
        }
    })
}

/// Returns the violated rule for each name, or null for a valid name.
fn name_violation(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let data = arguments.bytes("data")?;
    let names = arguments.texts("names")?;
    in_wiki(arguments, &data, |settings, _| {
        let mut violations = Vec::new();
        for name in &names {
            match settings.name_violation(name) {
                Ok(violation) => violations.push(
                    violation.map_or(Value::Null, |violation| Value::Str(violation.to_string())),
                ),
                Err(ValidateNameError::Settings(error)) => return failed(&error),
                Err(error @ ValidateNameError::Search { .. }) => {
                    return ProbeOutcome::Refused(probe::chain(&error));
                }
            }
        }
        ProbeOutcome::Written(json::dumps(
            &Value::List(violations),
            DumpOptions::default(),
        ))
    })
}

/// Reads the supplied bytes as a settings file in a temporary wiki.
#[expect(
    clippy::disallowed_methods,
    reason = "the probe sets up a private fixture before the engine reads it"
)]
fn in_wiki(
    arguments: &Arguments<'_>,
    data: &[u8],
    read: impl FnOnce(&Settings, &Path) -> ProbeOutcome,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let cwd = arguments.cwd()?;
    tree::in_temp(arguments, |folder| {
        fs::create_dir(folder.join(".wiki")).map_err(InvalidRequestError::Unbuilt)?;
        fs::write(folder.join(settings::SETTINGS), data).map_err(InvalidRequestError::Unbuilt)?;
        let root = tree::resolve(folder, cwd)?;
        let settings = arguments.config.settings(root.clone());
        Ok(read(&settings, &root))
    })
}

pub(super) fn failed(error: &CheckSettingsError) -> ProbeOutcome {
    match error {
        CheckSettingsError::UnsupportedPattern(_)
        | CheckSettingsError::UnknownZone { missing: true, .. } => {
            ProbeOutcome::Refused(probe::chain(error))
        }
        CheckSettingsError::Changed
        | CheckSettingsError::Unreadable(_)
        | CheckSettingsError::Malformed(_)
        | CheckSettingsError::NotAnObject
        | CheckSettingsError::Block(_)
        | CheckSettingsError::Value { .. }
        | CheckSettingsError::Predicate(_)
        | CheckSettingsError::Lengths { .. }
        | CheckSettingsError::InvalidPattern(_)
        | CheckSettingsError::PatternDigits(_)
        | CheckSettingsError::Directive { .. }
        | CheckSettingsError::OffsetDigit { .. }
        | CheckSettingsError::ReadBack { .. }
        | CheckSettingsError::UnknownZone { missing: false, .. }
        | CheckSettingsError::UnusableZone { .. }
        | CheckSettingsError::ExcludePattern { .. }
        | CheckSettingsError::LinkFolder { .. } => ProbeOutcome::Raised {
            exception: PythonException::ValueError,
            text: error.to_string(),
        },
    }
}

fn policies(settings: &Settings, root: &Path) -> Result<Value, CheckSettingsError> {
    settings.validate()?;
    let warnings = settings
        .warnings()?
        .into_iter()
        .filter_map(|notice| {
            if let wiki_core::notice::Notice::SettingsWarning { key, reason, .. } = notice {
                Some(Value::List(vec![Value::Str(key), Value::Str(reason)]))
            } else {
                None
            }
        })
        .collect();
    let naming = settings.naming()?;
    let characters = |chars: &BTreeSet<char>| {
        Value::List(chars.iter().map(|&char| Value::Str(char.into())).collect())
    };
    let naming = Value::List(vec![
        Value::List(
            naming
                .validate
                .iter()
                .map(|predicate| Value::Str(predicate.name().to_owned()))
                .collect(),
        ),
        characters(&naming.allow),
        characters(&naming.deny),
        naming.pattern.as_ref().map_or(Value::Null, |pattern| {
            Value::Str(pattern.as_str().to_owned())
        }),
        Value::Int(naming.min_length.clone()),
        naming.max_length.clone().map_or(Value::Null, Value::Int),
        Value::Bool(naming.leading_digits),
        Value::List(naming.reserved.iter().cloned().map(Value::Str).collect()),
    ]);
    let timestamp = settings.timestamp()?;
    let timestamp = Value::List(vec![
        Value::Str(timestamp.format_text.clone()),
        timestamp.zone_key.clone().map_or(Value::Null, Value::Str),
    ]);
    let map = settings.map()?;
    let map = Value::List(vec![
        Value::Int(map.desc_limit.clone().unwrap_or_else(|| (-1_i64).into())),
        Value::Str(map.indent.clone()),
        Value::Str(map.ellipsis.clone()),
    ]);
    let exclude = settings
        .exclude()?
        .patterns
        .iter()
        .cloned()
        .map(Value::Str)
        .collect();
    let root = root.to_string_lossy();
    let links = settings
        .links()?
        .iter()
        .map(|link| {
            let joined = tree::rooted(&link.joined.to_string_lossy(), &root);
            Value::List(vec![Value::Str(link.folder.clone()), Value::Str(joined)])
        })
        .collect();
    Ok(Value::List(vec![
        Value::List(warnings),
        naming,
        timestamp,
        map,
        Value::Bool(settings.titles_required()?),
        Value::Bool(settings.lint_strict()?),
        Value::List(exclude),
        Value::List(links),
    ]))
}
