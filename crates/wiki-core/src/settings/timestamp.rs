//! Stamp formats and time zones for frontmatter.

use std::path::PathBuf;

use wiki_pytext::json::Value;
use wiki_pytext::text;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::TimeZone;

use crate::settings;
use crate::settings::CheckSettingsError;

/// The default's literal `Z` asserts UTC. A named zone needs its actual offset.
const UTC_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";
const ZONED_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%:z";

/// The documented character limit keeps the generated regex within the
/// stamp reader's compilation budget.
const MAX_FORMAT_CHARS: usize = 1_024;

/// The format and time zone for frontmatter stamps.
#[derive(Debug)]
pub struct TimestampPolicy {
    /// The parsed stamp format.
    pub format: Format,
    /// The zone in which to write stamps.
    pub zone: TimeZone,
}

impl TimestampPolicy {
    pub(super) fn parse(
        block: &[(String, Value)],
        tzpath: &[PathBuf],
    ) -> Result<Self, CheckSettingsError> {
        let authored = settings::get(block, "format");
        let timezone = settings::get(block, "timezone");
        let format_text = match authored {
            Some(value) => settings::string(value, "timestamp.format")?,
            None if matches!(timezone, Some(Value::Str(key)) if !key.is_empty()) => ZONED_FORMAT,
            None => UTC_FORMAT,
        };
        let format = parse_format(format_text)?;

        let zone_key = match timezone {
            None | Some(Value::Null) => None,
            Some(Value::Str(key)) => Some(key).filter(|key| !key.is_empty()),
            Some(value) => {
                return Err(settings::wrong(
                    "timestamp.timezone",
                    "be a string or null",
                    value,
                ));
            }
        };
        let zone = match zone_key {
            Some(key) => load_zone(key, tzpath)?,
            None => TimeZone::UTC,
        };
        Ok(Self { format, zone })
    }

    /// A missing year or an invalid stamp cannot establish revision order.
    pub(crate) fn parse_stamp(&self, stamp: &str) -> Option<DateTime> {
        DateTime::strptime(stamp, &self.format).ok().flatten()
    }
}

fn parse_format(format: &str) -> Result<Format, CheckSettingsError> {
    let invalid = |rule| CheckSettingsError::Value {
        key: "timestamp.format",
        rule,
        value: settings::as_json(format),
    };
    if format.chars().count() > MAX_FORMAT_CHARS {
        return Err(invalid("be 1024 characters or fewer"));
    }
    if text::strip(format).is_empty() || format.contains(['\n', '\r']) {
        return Err(invalid("render a single non-empty line"));
    }
    if format.contains('\0') {
        return Err(invalid("not hold a NUL character"));
    }
    Format::new(format).map_err(|reason| CheckSettingsError::TimestampFormat {
        reason,
        format: settings::as_json(format),
    })
}

fn load_zone(key: &str, tzpath: &[PathBuf]) -> Result<TimeZone, CheckSettingsError> {
    TimeZone::load(key, tzpath).map_err(|error| match error.reason() {
        Some(reason) => CheckSettingsError::UnusableZone {
            key: key.to_owned(),
            reason,
        },
        None => CheckSettingsError::UnknownZone {
            key: key.to_owned(),
        },
    })
}
