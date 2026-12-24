//! Tests for UTF-8 page reads and byte positions in diagnostics.

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::codec;
use wiki_pytext::codec::DecodeReason;

use crate::support::TestResult;

/// Checks that reading normalizes carriage returns and reports whether the file needs repair.
#[test_case("", "", false; "empty file")]
#[test_case("é\n\n", "é\n\n", false; "already normalized")]
#[test_case("a\rb", "a\nb", true; "bare carriage return")]
#[test_case("a\r\nb\rc\u{2028}d\n\r\r\n", "a\nb\nc\u{2028}d\n\n\n", true; "mixed line endings")]
fn reads_report_carriage_returns(input: &str, expected: &str, changed: bool) -> TestResult {
    let (text, repair) = codec::read_text_with_crlf(input.as_bytes().to_vec())?;
    assert_eq!(text, expected);
    assert_eq!(repair, changed);
    assert_eq!(codec::read_text(input.as_bytes())?, expected);
    Ok(())
}

/// Checks that a decode error names the original bytes before newline conversion.
#[test_case(b"\xff", 5, DecodeReason::InvalidStartByte, "byte 0xff in position 4: invalid start byte"; "invalid start")]
#[test_case(b"\xed\xa0\x80", 5, DecodeReason::InvalidContinuationByte, "byte 0xed in position 4: invalid continuation byte"; "encoded surrogate")]
#[test_case(b"\xe2\x82x", 6, DecodeReason::InvalidContinuationByte, "bytes in position 4-5: invalid continuation byte"; "bad continuation")]
#[test_case(b"\xe2\x82", 6, DecodeReason::UnexpectedEndOfData, "bytes in position 4-5: unexpected end of data"; "truncated sequence")]
fn errors_locate_the_first_bad_sequence(
    tail: &[u8],
    end: usize,
    reason: DecodeReason,
    diagnostic: &str,
) {
    let bytes = ["é\r\n".as_bytes(), tail].concat();
    let error = codec::read_text(&bytes).expect_err("invalid UTF-8");
    assert_eq!(error.start()..error.end(), 4..end);
    assert_eq!(error.byte(), tail[0]);
    assert_eq!(error.reason(), reason);
    assert_eq!(
        error.to_string(),
        format!("'utf-8' codec can't decode {diagnostic}")
    );
    assert_eq!(
        codec::read_text_owned(bytes).expect_err("invalid UTF-8"),
        error
    );
}

proptest! {
    /// Checks that decoding a filename with surrogate escapes preserves every byte.
    #[test]
    fn surrogate_escapes_are_lossless(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let mut restored = Vec::new();
        for point in codec::decode_surrogateescape(&bytes) {
            if let Some(c) = char::from_u32(point) {
                restored.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            } else {
                prop_assert!((0xdc80..=0xdcff).contains(&point));
                restored.push(u8::try_from(point - 0xdc00).expect("a surrogate escape holds a byte"));
            }
        }
        prop_assert_eq!(restored, bytes);
    }
}
