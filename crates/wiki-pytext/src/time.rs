//! Python's `datetime` and `zoneinfo`, as v1 writes a timestamp and reads one
//! back.
//!
//! A [`Format`] holds the directives v1 takes in a timestamp format, `%Y`,
//! `%m`, `%d`, `%H`, `%M`, `%S`, `%z` and `%%`, with literal text around
//! them. [`DateTime::strftime`] writes a [`DateTime`] in a format as CPython
//! 3.14's `datetime.strftime` does, and [`DateTime::strptime`] reads one as
//! its `datetime.strptime` does: by the pattern `_strptime` builds from the
//! format, run through the regex gateway. A [`TzInfo`] is UTC or a zone of
//! `zoneinfo`, built from the file that names it on `zoneinfo`'s search
//! path, once [`tzif::refusal`] finds its data can write stamps.

mod datetime;
mod format;
pub mod tzif;
mod zone;

pub use crate::time::datetime::DateTime;
pub use crate::time::datetime::OutOfRangeError;
pub use crate::time::datetime::StrftimeError;
pub use crate::time::datetime::StrptimeError;
pub use crate::time::datetime::UtcOffset;
pub use crate::time::format::Directive;
pub use crate::time::format::Format;
pub use crate::time::format::InvalidFormatError;
pub use crate::time::zone::TzInfo;
pub use crate::time::zone::ZoneInfoError;
pub use crate::time::zone::tzpath;
