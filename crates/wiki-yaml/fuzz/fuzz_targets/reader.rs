//! Fuzz target: the reader reads any text to its end without a crash, a
//! panic or a fault that AddressSanitizer reports.

#![no_main]
#![forbid(unsafe_code)]

use libfuzzer_sys::fuzz_target;
use wiki_yaml::Reader;

/// The longest text the target reads, in bytes: four times libyaml's raw
/// buffer of 16,384 bytes, so a text fills the buffer again and a character
/// can be cut by its end. A longer text makes each run slower.
const LONGEST: usize = 65_536;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = str::from_utf8(data)
        && text.len() <= LONGEST
    {
        Reader::new(text).for_each(drop);
    }
});
