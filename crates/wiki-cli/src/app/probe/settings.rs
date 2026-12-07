//! A wiki's settings: the check of a settings file, the policies it gives,
//! the rule a name breaks under it, and the patterns of the check, each
//! under the name its row of `parity/format_map.toml` or the reference
//! side's names state.
//!
//! A request gives the bytes of a settings file, which the probe writes
//! into a wiki of its own below the folder for temporary files and removes
//! once it is read. An error of v1's is answered as v1's `ValueError`, with
//! its text. Input the engine refuses where v1 runs it is a refusal: a
//! user's regex outside the gateway's set and a zone whose file no folder of
//! the search path holds, which v1 may read from the `tzdata` package (D3),
//! and a format whose stamps the gateway cannot read back.

use std::any;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use wiki_core::settings;
use wiki_core::settings::CheckSettingsError;
use wiki_core::settings::Settings;
use wiki_core::settings::ValidateNameError;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Value;
use wiki_pytext::path;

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

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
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

/// The patterns, with the operations v1 calls on each.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[
    PatternEntry {
        name: "TIMESTAMP_DIRECTIVE",
        home: "wiki_core::settings::TIMESTAMP_DIRECTIVE",
        text: Some(|| settings::TIMESTAMP_DIRECTIVE.as_str()),
        flags: || settings::TIMESTAMP_DIRECTIVE.flags(),
        operations: &[Operation::Finditer],
        answer: |arguments| {
            patterns::operated(
                &settings::TIMESTAMP_DIRECTIVE,
                &[Operation::Finditer],
                arguments,
            )
        },
    },
    PatternEntry {
        name: "TIMESTAMP_TOKEN",
        home: "wiki_core::settings::TIMESTAMP_TOKEN",
        text: Some(|| settings::TIMESTAMP_TOKEN.as_str()),
        flags: || settings::TIMESTAMP_TOKEN.flags(),
        operations: &[Operation::Finditer],
        answer: |arguments| {
            patterns::operated(
                &settings::TIMESTAMP_TOKEN,
                &[Operation::Finditer],
                arguments,
            )
        },
    },
];

/// Answers what the check makes of the settings file of the bytes `data`,
/// as v1's `_validate_settings` and `_warn_settings` do: the first error,
/// or the warnings and each policy as v1 holds it, in a list in the order
/// of the check.
///
/// A warning is its key and its reason. The naming policy lists its rules,
/// its allowed and its denied characters, its pattern's text, its least and
/// greatest lengths, its flag and its reserved names, a set in the order of
/// its code points; the timestamp policy its format and the key of its zone,
/// `None` for UTC; the map policy its desc limit, `-1` for none, its indent
/// and its ellipsis; then the two flags, the exclude patterns, and each link
/// folder with the folder it names, `<root>` for the wiki's resolved root.
fn checked(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let data = arguments.bytes("data")?;
    in_wiki(arguments, &data, |settings, root| {
        Ok(match policies(settings, root) {
            Ok(answer) => ProbeOutcome::Written(json::dumps(&answer, DumpOptions::default())),
            Err(error) => failed(&error),
        })
    })
}

/// Answers the rule each name of `names` breaks under the settings file of
/// the bytes `data`, `None` for a valid name, as v1's `_name_violation` does.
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
                Err(ValidateNameError::Settings(error)) => return Ok(failed(&error)),
                Err(error @ ValidateNameError::Search { .. }) => {
                    return Ok(ProbeOutcome::Refused(probe::chain(&error)));
                }
            }
        }
        Ok(ProbeOutcome::Written(json::dumps(
            &Value::List(violations),
            DumpOptions::default(),
        )))
    })
}

/// Writes `data` as the settings file of a wiki of its own below the folder
/// for temporary files, answers what `read` makes of the wiki's settings and
/// its resolved root, and removes the wiki.
#[expect(
    clippy::disallowed_methods,
    reason = "the probe writes a file of a tree of its own, which nothing reads yet"
)]
fn in_wiki(
    arguments: &Arguments<'_>,
    data: &[u8],
    read: impl FnOnce(&Settings, &Path) -> Result<ProbeOutcome, InvalidRequestError>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let cwd = arguments.cwd().ok_or_else(|| {
        InvalidRequestError::Unbuilt(io::Error::other("the working folder cannot be read"))
    })?;
    let folder = tree::fresh(arguments.temp()).map_err(InvalidRequestError::Unbuilt)?;
    let outcome = (|| {
        fs::create_dir(folder.join(".wiki")).map_err(InvalidRequestError::Unbuilt)?;
        fs::write(folder.join(settings::SETTINGS), data).map_err(InvalidRequestError::Unbuilt)?;
        let root = path::realpath(&folder, cwd)
            .map_err(|error| InvalidRequestError::Unbuilt(io::Error::other(error)))?;
        let settings = Settings::new(root.clone(), arguments.tzpath().to_vec());
        read(&settings, &root)
    })();
    let removed = fs::remove_dir_all(&folder);
    let outcome = outcome?;
    removed.map_err(InvalidRequestError::Unbuilt)?;
    Ok(outcome)
}

/// Returns the answer of a settings error: a refusal for input the engine
/// does not run, and v1's `ValueError` for any other.
pub(in crate::app::probe) fn failed(error: &CheckSettingsError) -> ProbeOutcome {
    match error {
        CheckSettingsError::UnsupportedPattern(_)
        | CheckSettingsError::UnreadFormat { .. }
        | CheckSettingsError::UnknownZone { missing: true, .. } => {
            ProbeOutcome::Refused(probe::chain(error))
        }
        CheckSettingsError::Unreadable(_)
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

/// Returns the warnings and the policies of `settings`, as [`checked`]
/// answers them, for the wiki at `root`.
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
