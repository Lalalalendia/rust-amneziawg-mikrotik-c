//! Synthetic known-answer and boundary tests. No network or protocol traffic.
//! Reference: src/test_chacha20.c; RFC 8439.

use awg_proxy_rust::crypto::stream::{StreamExhausted, apply_at, keystream_at};

fn hex<const N: usize>(value: &str) -> [u8; N] {
    assert_eq!(value.len(), N * 2);
    std::array::from_fn(|index| {
        let start = index * 2;
        u8::from_str_radix(&value[start..start + 2], 16).unwrap()
    })
}

fn key() -> [u8; 32] {
    hex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")
}

#[test]
fn rfc8439_block() {
    let nonce = hex("000000090000004a00000000");
    let expected = hex(concat!(
        "10f1e7e4d13b5915500fdd1fa32071c4",
        "c7d1f4c733c068030422aa9ac3d46c4e",
        "d2826446079faa0914c2d705d98b02a2",
        "b5129cd1de164eb9cbd083e8a2503c4e"
    ));
    let mut output = [0x55; 64];
    keystream_at(&key(), &nonce, 1, &mut output).unwrap();
    assert_eq!(output, expected);
}

#[test]
fn rfc8439_encrypt() {
    let nonce = hex("000000000000004a00000000");
    let mut output = *b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
    let expected = hex(concat!(
        "6e2e359a2568f98041ba0728dd0d6981",
        "e97e7aec1d4360c20a27afccfd9fae0b",
        "f91b65c5524733ab8f593dabcd62b357",
        "1639d624e65152ab8f530c359f0861d8",
        "07ca0dbf500d6a6156a38e088a22b65e",
        "52bc514d16ccf806818ce91ab7793736",
        "5af90bbf74a35be6b40b8eedf2785e42",
        "874d"
    ));
    apply_at(&key(), &nonce, 1, &mut output).unwrap();
    assert_eq!(output, expected);
}

#[test]
fn xor_is_keystream_from_zero() {
    let nonce = hex("a0a1a2a3a4a5a6a7a8a9aaab");
    let plain = std::array::from_fn::<_, 200, _>(|index| u8::try_from(index).unwrap());
    let mut actual = plain;
    let mut stream = [0; 200];
    apply_at(&key(), &nonce, 0, &mut actual).unwrap();
    keystream_at(&key(), &nonce, 0, &mut stream).unwrap();
    for ((value, input), mask) in actual.into_iter().zip(plain).zip(stream) {
        assert_eq!(value, input ^ mask);
    }
}

#[test]
fn block_matches_keystream_head() {
    let nonce = [1, 8, 15, 22, 29, 36, 43, 50, 57, 64, 71, 78];
    let mut whole = [0; 128];
    let mut first = [0; 64];
    let mut second = [0; 64];
    keystream_at(&key(), &nonce, 0, &mut whole).unwrap();
    keystream_at(&key(), &nonce, 0, &mut first).unwrap();
    keystream_at(&key(), &nonce, 1, &mut second).unwrap();
    assert_eq!(whole[..64], first);
    assert_eq!(whole[64..], second);
}

#[test]
fn roundtrip_all_lengths() {
    let nonce = [0x5a; 12];
    let mut bytes = (0..=u8::MAX).cycle();
    let plain = std::array::from_fn::<_, 300, _>(|_| bytes.next().unwrap().wrapping_mul(3));
    for length in 0..=plain.len() {
        let mut actual = plain;
        apply_at(&key(), &nonce, 0, &mut actual[..length]).unwrap();
        assert_eq!(actual[length..], plain[length..]);
        if length > 0 {
            assert_ne!(actual[..length], plain[..length]);
        }
        apply_at(&key(), &nonce, 0, &mut actual[..length]).unwrap();
        assert_eq!(actual, plain);
    }
}

#[test]
fn nonce_separation() {
    let first = [0; 12];
    let mut second = first;
    second[11] = 1;
    let mut left = [0; 64];
    let mut right = [0; 64];
    keystream_at(&key(), &first, 0, &mut left).unwrap();
    keystream_at(&key(), &second, 0, &mut right).unwrap();
    assert_ne!(left, right);
}

#[test]
fn exhaustion_is_rejected_without_mutating_output() {
    let mut output = [0x55; 65];
    let counter = u32::MAX - 1;
    assert_eq!(
        apply_at(&key(), &[0; 12], counter, &mut output),
        Err(StreamExhausted)
    );
    assert_eq!(
        keystream_at(&key(), &[0; 12], counter, &mut output),
        Err(StreamExhausted)
    );
    assert_eq!(output, [0x55; 65]);
    keystream_at(&key(), &[0; 12], counter, &mut output[..64]).unwrap();
    let mut last = [0x55];
    assert_eq!(
        apply_at(&key(), &[0; 12], u32::MAX, &mut last),
        Err(StreamExhausted)
    );
    assert_eq!(last, [0x55]);
    apply_at(&key(), &[0; 12], u32::MAX, &mut []).unwrap();
}
