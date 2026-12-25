//! Stamp formats and time zones. Check the format's syntax before looking
//! up the zone, then check that stamps written in that zone read back.

use std::path::PathBuf;
use std::sync::LazyLock;

use wiki_pytext::json::Value;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::InvalidFormatError;
use wiki_pytext::time::StrptimeError;
use wiki_pytext::time::TzInfo;
use wiki_pytext::time::ZoneInfoError;

use crate::settings;
use crate::settings::CheckSettingsError;

/// The comparison probe's directive pattern. A final `%` counts on its own.
pub static TIMESTAMP_DIRECTIVE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        "%(?::z|.?)",
        Flags {
            dot_all: true,
            ..Flags::default()
        },
    )
    .expect("the gateway should compile the timestamp directive")
});

/// One directive or one literal character in a valid stamp format.
pub static TIMESTAMP_TOKEN: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        "%:z|%.|[^%]",
        Flags {
            dot_all: true,
            ..Flags::default()
        },
    )
    .expect("the gateway should compile the timestamp token")
});

/// The default's literal `Z` asserts UTC. A named zone needs its actual offset.
const UTC_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";
const ZONED_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%:z";

/// The documented character limit keeps the generated regex within the
/// stamp reader's compilation budget.
const MAX_FORMAT_CHARS: usize = 1_024;

/// Unix seconds for 2023-11-25T22:14:56Z and 2023-12-13T10:12:34Z.
/// Nonzero digits expose ambiguous boundaries between adjacent numeric
/// fields. The hours differ by twelve to exercise a two-digit hour across zones.
const PROBE_SECONDS: [i64; 2] = [1_700_950_496, 1_702_462_354];

/// The format and time zone for frontmatter stamps.
#[derive(Debug)]
pub struct TimestampPolicy {
    /// The parsed stamp format.
    pub format: Format,
    /// The authored format or the default for this zone.
    pub format_text: String,
    /// The zone in which to write stamps.
    pub zone: TzInfo,
    /// The zone name, or `None` for the default UTC zone.
    pub zone_key: Option<String>,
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
            None => TzInfo::UTC,
        };
        let policy = Self {
            format,
            format_text: format_text.to_owned(),
            zone,
            zone_key: zone_key.cloned(),
        };
        if authored.is_some() {
            policy.check_readback()?;
        }
        Ok(policy)
    }

    /// A date-only format can lose time information. Lint needs the same
    /// text back, even when the parsed instant differs from the original.
    fn check_readback(&self) -> Result<(), CheckSettingsError> {
        for seconds in PROBE_SECONDS {
            let stamp = DateTime::fromtimestamp(seconds, &self.zone)
                .expect("a probe instant should fit in Python's datetime")
                .strftime(&self.format);
            match DateTime::strptime(&stamp, &self.format) {
                Ok(moment) if moment.strftime(&self.format) == stamp => continue,
                Err(StrptimeError::Uncompiled(error)) => {
                    panic!("a format within the length limit should compile: {error}")
                }
                _ => {
                    return Err(CheckSettingsError::ReadBack {
                        stamp,
                        format: settings::quoted(&self.format_text),
                    });
                }
            }
        }
        Ok(())
    }
}

fn parse_format(format: &str) -> Result<Format, CheckSettingsError> {
    let invalid = |rule| CheckSettingsError::Value {
        key: "timestamp.format",
        rule,
        value: settings::quoted(format),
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
    let parsed = Format::new(format).map_err(|InvalidFormatError::Unsupported { directive }| {
        CheckSettingsError::Directive {
            directive,
            format: settings::quoted(format),
        }
    })?;

    // A reader can take the next two digits as offset seconds. The probes
    // alone cannot detect this for every stamp the format might write.
    let mut tokens = TIMESTAMP_TOKEN
        .finditer(format)
        .map(|token| token.as_str())
        .peekable();
    while let Some(token) = tokens.next() {
        if matches!(token, "%z" | "%:z")
            && let Some(&next) = tokens.peek()
            && (matches!(next, "%Y" | "%m" | "%d" | "%H" | "%M" | "%S")
                || next.starts_with(|char: char| char.is_ascii_digit()))
        {
            return Err(CheckSettingsError::OffsetDigit {
                offset: token.to_owned(),
                pair: format!("{token}{next}"),
                format: settings::quoted(format),
            });
        }
    }
    Ok(parsed)
}

fn load_zone(key: &str, tzpath: &[PathBuf]) -> Result<TzInfo, CheckSettingsError> {
    TzInfo::zoneinfo(key, tzpath).map_err(|error| match error.reason() {
        Some(reason) => CheckSettingsError::UnusableZone {
            key: key.to_owned(),
            reason,
        },
        None => CheckSettingsError::UnknownZone {
            key: key.to_owned(),
            missing: matches!(error, ZoneInfoError::NotFound { .. }),
        },
    })
}
