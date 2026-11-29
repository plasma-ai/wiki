//! Fuzz target: the reader reads any text to its end without a crash, a
//! panic or a fault that AddressSanitizer reports.

#![no_main]
#![forbid(unsafe_code)]

use libfuzzer_sys::fuzz_target;
use wiki_yaml::Reader;

/// The longest text the target reads, in bytes: a frontmatter block is far
/// shorter, and a longer text makes each run slower and finds nothing new.
const LONGEST: usize = 16_384;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = str::from_utf8(data)
        && text.len() <= LONGEST
    {
        Reader::new(text).for_each(drop);
    }
});
