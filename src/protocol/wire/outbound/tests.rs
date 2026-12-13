use zeroize::Zeroizing;

use super::super::profile::{FrameError, MAX_FRAME, WireProfile};
use super::{COMBINED_PAD_MAX, DRAW_BYTES, draw_and_pad};
use crate::config::number::NumberRange;
use crate::crypto::entropy::EntropyUnavailable;
use crate::protocol::native::MessageKind;

fn range(low: u32, high: u32) -> NumberRange {
    NumberRange { low, high }
}

fn profile(padding: usize, ranged: bool, hp: bool) -> WireProfile {
    WireProfile {
        headers: [
            range(100, 100),
            range(200, 200),
            range(300, 300),
            range(400, if ranged { 431 } else { 400 }),
        ],
        padding: [16, 16, 16, padding],
        key: hp.then(|| Zeroizing::new([0x33; 32])),
        outgoing: None,
        incoming: None,
        trailers: false,
        disable_cookies: false,
        prelude: false,
    }
}

#[test]
fn one_request_keeps_draw_and_padding_disjoint() {
    for size in [1, 12, 16, COMBINED_PAD_MAX] {
        let mut calls = 0;
        let mut padding = vec![0x55; size];
        let number = draw_and_pad(range(400, 430), &mut padding, |bytes| {
            calls += 1;
            assert_eq!(bytes.len(), DRAW_BYTES + size);
            bytes[..DRAW_BYTES].copy_from_slice(&u64::MAX.to_le_bytes());
            for (index, byte) in bytes[DRAW_BYTES..].iter_mut().enumerate() {
                *byte = index as u8;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(number, 400 + (u64::MAX % 31) as u32);
        assert!(padding.iter().enumerate().all(|(i, b)| *b == i as u8));
    }
}

#[test]
fn failure_does_not_publish_partial_random_bytes() {
    let mut padding = [0x55; 16];
    let mut calls = 0;
    let result = draw_and_pad(range(400, 431), &mut padding, |bytes| {
        calls += 1;
        bytes[..12].fill(0xaa);
        Err(EntropyUnavailable)
    });
    assert_eq!(result, Err(FrameError::Entropy));
    assert_eq!(calls, 1);
    assert_eq!(padding, [0x55; 16]);
}

#[test]
fn bounded_scratch_and_full_word_range() {
    let mut oversized = [0x55; COMBINED_PAD_MAX + 1];
    let result = draw_and_pad(range(1, 2), &mut oversized, |_| {
        panic!("source must not be called for oversized request")
    });
    assert_eq!(result, Err(FrameError::Size));
    assert_eq!(oversized, [0x55; COMBINED_PAD_MAX + 1]);
    let mut padding = [0; 16];
    let word = draw_and_pad(range(0, u32::MAX), &mut padding, |bytes| {
        bytes.fill(0xff);
        Ok(())
    })
    .unwrap();
    assert_eq!(word, u32::MAX);
    assert_eq!(padding, [0xff; 16]);
}

fn transport_round_trip(padding: usize, ranged: bool, hp: bool) {
    let codec = profile(padding, ranged, hp);
    for size in [32, 64, 148, 512, 1200, MAX_FRAME - padding] {
        let mut native = vec![0x59; size];
        native[..4].copy_from_slice(&4u32.to_le_bytes());
        let mut wire = [0x55; MAX_FRAME];
        let encoded = codec.encode(&native, &mut wire, MAX_FRAME).unwrap();
        assert_eq!(encoded.length, size + padding);
        assert_eq!(encoded.kind, MessageKind::Transport);
        assert!(!encoded.prelude_required);
        assert!(wire[encoded.length..].iter().all(|b| *b == 0x55));
        let mut restored = [0x55; MAX_FRAME];
        let decoded = codec
            .decode(&wire[..encoded.length], &mut restored)
            .unwrap();
        assert_eq!(decoded.kind, MessageKind::Transport);
        assert_eq!(decoded.length, size);
        assert_eq!(&restored[..size], native.as_slice());
        assert!(restored[size..].iter().all(|b| *b == 0x55));
    }
}

#[test]
fn transport_candidate_and_legacy_boundaries_round_trip() {
    for padding in [0, 1, 12, 16, 64, 65, 256] {
        for ranged in [false, true] {
            transport_round_trip(padding, ranged, false);
            if padding >= 12 {
                transport_round_trip(padding, ranged, true);
            }
        }
    }
}

#[test]
fn size_checks_precede_mutation_and_short_nonce_error_clears_packet() {
    let mut native = [0x59; 64];
    native[..4].copy_from_slice(&4u32.to_le_bytes());
    let codec = profile(16, true, true);
    let mut wire = [0x55; 80];
    assert_eq!(
        codec.encode(&native, &mut wire[..79], 80),
        Err(FrameError::Size)
    );
    assert_eq!(wire, [0x55; 80]);

    // Internal invalid profile: production admission rejects HP padding <12.
    let codec = profile(1, true, true);
    assert_eq!(codec.encode(&native, &mut wire, 80), Err(FrameError::Size));
    assert_eq!(&wire[..65], &[0; 65]);
    assert_eq!(&wire[65..], &[0x55; 15]);
}
