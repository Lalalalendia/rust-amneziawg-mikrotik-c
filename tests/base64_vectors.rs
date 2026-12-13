//! Reference decoder vectors. Production key admission is tested separately
//! in key_config.rs and config_input_parity.rs.

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};

#[test]
fn decode_valid() {
    assert_eq!(STANDARD.decode("SGVsbG8=").unwrap(), b"Hello");
    assert_eq!(
        STANDARD
            .decode("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
            .unwrap(),
        [0; 32]
    );
    assert_eq!(STANDARD.decode("/+/+").unwrap(), [0xff, 0xef, 0xfe]);
}

#[test]
fn decode_padding() {
    assert_eq!(STANDARD.decode("YQ==").unwrap(), b"a");
    assert_eq!(STANDARD_NO_PAD.decode("YQ").unwrap(), b"a");
    assert_eq!(STANDARD.decode("YWI=").unwrap(), b"ab");
    assert_eq!(STANDARD_NO_PAD.decode("YWI").unwrap(), b"ab");
}

#[test]
fn decode_invalid() {
    assert!(STANDARD_NO_PAD.decode("A").is_err());
    assert!(STANDARD.decode("A@AA").is_err());
    let mut output = [0; 2];
    let input = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    assert!(STANDARD.decode_slice(input, &mut output).is_err());
}
