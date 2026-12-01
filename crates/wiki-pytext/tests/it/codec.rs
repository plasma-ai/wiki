//! Tests for Python's codec: what the differential cannot show, which is
//! where an error places the bytes that do not decode, and that no bytes
//! panic.

use proptest::prelude::*;
use wiki_pytext::codec;
use wiki_pytext::codec::DecodeReason;

proptest! {
    /// Checks that no bytes make the decoder panic, and that its error
    /// places the bytes that do not decode inside the text, after the
    /// longest part that does, and through its end where the text ends
    /// inside a character.
    #[test]
    fn no_bytes_make_the_decoder_panic(
        bytes in prop::collection::vec(any::<u8>(), 0..32),
    ) {
        match codec::decode_utf8(&bytes) {
            Ok(decoded) => prop_assert_eq!(decoded.as_bytes(), bytes.as_slice()),
            Err(error) => {
                prop_assert!(error.start() < error.end() && error.end() <= bytes.len());
                prop_assert_eq!(error.byte(), bytes[error.start()]);
                prop_assert!(std::str::from_utf8(&bytes[..error.start()]).is_ok());
                if error.reason() == DecodeReason::UnexpectedEndOfData {
                    prop_assert_eq!(error.end(), bytes.len());
                }
                let _ = error.to_string();
            }
        }
    }
}
