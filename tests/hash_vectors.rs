//! Known-answer tests from the pinned upstream C test suite.
//! Original reference: src/test_blake2s.c, MIT license.

use awg_proxy_rust::crypto::hash::{blake2s128_mac, blake2s256, blake2s256_parts};

fn hex<const N: usize>(value: &str) -> [u8; N] {
    assert_eq!(value.len(), N * 2);
    std::array::from_fn(|index| {
        let start = index * 2;
        u8::from_str_radix(&value[start..start + 2], 16).unwrap()
    })
}

fn sequence<const N: usize>() -> [u8; N] {
    let mut bytes = (0..=u8::MAX).cycle();
    std::array::from_fn(|_| bytes.next().unwrap())
}

#[test]
fn blake2s_256_empty() {
    assert_eq!(
        blake2s256(b""),
        hex("69217a3079908094e11121d042354a7c1f55b6482ca1a51e1b250dfd1ed0eef9")
    );
}

#[test]
fn blake2s_256_abc() {
    assert_eq!(
        blake2s256(b"abc"),
        hex("508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982")
    );
}

#[test]
fn blake2s_256_long() {
    assert_eq!(
        blake2s256(&sequence::<200>()),
        hex("6d244e1a06ce4ef578dd0f63aff0936706735119ca9c8d22d86c801414ab9741")
    );
}

#[test]
fn blake2s_256_exact_block() {
    assert_eq!(
        blake2s256(&sequence::<64>()),
        hex("56f34e8b96557e90c1f24b52d0c89d51086acf1b00f634cf1dde9233b8eaaa3e")
    );
}

#[test]
fn blake2s_256_two_blocks() {
    assert_eq!(
        blake2s256(&sequence::<128>()),
        hex("1fa877de67259d19863a2a34bcc6962a2b25fcbf5cbecd7ede8f1fa36688a796")
    );
}

#[test]
fn blake2s_128_keyed() {
    assert_eq!(
        blake2s128_mac(&sequence::<32>(), b"test data for keyed blake2s"),
        hex("b0c007dc5d354f7b3c65c08ff124ba08")
    );
}

#[test]
fn blake2s_128_keyed_empty() {
    let key = sequence::<32>().map(|byte| byte + 0x80);
    assert_eq!(
        blake2s128_mac(&key, b""),
        hex("111595da88fc8f625eca3f6a1043234c")
    );
}

#[test]
fn blake2s_128_keyed_long() {
    let key = sequence::<32>().map(|byte| byte * 3);
    assert_eq!(
        blake2s128_mac(&key, &sequence::<300>()),
        hex("b112a0843c4677eb4e326d4e9aaaeff5")
    );
}

#[test]
fn blake2s_incremental() {
    let data = sequence::<200>();
    let expected = hex("6d244e1a06ce4ef578dd0f63aff0936706735119ca9c8d22d86c801414ab9741");
    assert_eq!(
        blake2s256_parts(&[&data[..63], &data[63..64], &data[64..]]),
        expected
    );
    for split in 0..=data.len() {
        assert_eq!(
            blake2s256_parts(&[&data[..split], b"", &data[split..]]),
            expected,
            "split at {split}"
        );
    }
    assert_eq!(blake2s256_parts(&[]), blake2s256(b""));
}
