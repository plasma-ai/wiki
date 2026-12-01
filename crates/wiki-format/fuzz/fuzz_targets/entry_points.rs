//! Fuzz target: every public entry point of the format reads any text
//! without a crash, a panic or a fault that AddressSanitizer reports.

#![no_main]
#![forbid(unsafe_code)]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    wiki_format::fuzz::check(data);
});
