//! Structural admission under malformed and unaligned synthetic input.

use awg_proxy_rust::protocol::native::{MessageError, MessageKind, NativeHeader, NativeMessage};

const SHAPES: [(MessageKind, usize); 4] = [
    (MessageKind::Initiation, 148),
    (MessageKind::Response, 92),
    (MessageKind::Cookie, 64),
    (MessageKind::Transport, 32),
];

#[test]
fn every_nonzero_high_type_byte_is_rejected() {
    let mut storage = [0; 148];
    let mut cases = 0;
    for (kind, length) in SHAPES {
        for position in 1..4 {
            for byte in 1..=u8::MAX {
                storage[..4].copy_from_slice(&kind.type_word().to_le_bytes());
                storage[position] = byte;
                assert_eq!(
                    NativeMessage::parse(&storage[..length], 1500).unwrap_err(),
                    MessageError::UnknownType
                );
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 3060);
}

#[test]
fn native_views_work_at_every_small_alignment() {
    let mut storage = [0xff; 164];
    for (kind, length) in SHAPES {
        for offset in 0..16 {
            let input = &mut storage[offset..offset + length];
            input[..4].copy_from_slice(&kind.type_word().to_le_bytes());
            input[4..].fill(0xff);
            let view = NativeMessage::parse(input, 1500).unwrap();
            assert_eq!(view.kind(), kind);
            assert_eq!(view.as_bytes().as_ptr(), input.as_ptr());
            match view.header() {
                NativeHeader::Initiation { sender } => assert_eq!(sender, u32::MAX),
                NativeHeader::Response { sender, receiver } => {
                    assert_eq!(sender, u32::MAX);
                    assert_eq!(receiver, u32::MAX);
                }
                NativeHeader::Cookie { receiver } => assert_eq!(receiver, u32::MAX),
                NativeHeader::Transport { receiver, counter } => {
                    assert_eq!(receiver, u32::MAX);
                    assert_eq!(counter, u64::MAX);
                }
            }
        }
    }
}

#[test]
fn all_caller_limits_up_to_reference_capacity() {
    let mut storage = [0; 1500];
    let mut cases = 0;
    for (kind, length) in SHAPES {
        storage[..4].copy_from_slice(&kind.type_word().to_le_bytes());
        for limit in 0..=1500 {
            let result = NativeMessage::parse(&storage[..length], limit);
            if limit < length {
                assert_eq!(result.unwrap_err(), MessageError::Oversized);
            } else {
                assert_eq!(result.unwrap().kind(), kind);
            }
            cases += 1;
        }
    }
    assert_eq!(cases, 6004);
}
