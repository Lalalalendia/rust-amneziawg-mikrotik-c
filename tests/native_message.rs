use awg_proxy_rust::protocol::native::{MessageError, MessageKind, NativeHeader, NativeMessage};

fn frame<const N: usize>(word: u32) -> [u8; N] {
    let mut bytes = [0; N];
    bytes[..4].copy_from_slice(&word.to_le_bytes());
    bytes
}

#[test]
fn exact_native_headers_are_read_without_payload_copies() {
    let mut init = frame::<148>(1);
    let mut response = frame::<92>(2);
    let mut cookie = frame::<64>(3);
    let mut transport = frame::<32>(4);
    let sender = 0x1234_5678u32;
    let receiver = 0x9abc_def0u32;
    let counter = 0x0123_4567_89ab_cdefu64;
    init[4..8].copy_from_slice(&sender.to_le_bytes());
    response[4..8].copy_from_slice(&sender.to_le_bytes());
    response[8..12].copy_from_slice(&receiver.to_le_bytes());
    cookie[4..8].copy_from_slice(&receiver.to_le_bytes());
    transport[4..8].copy_from_slice(&receiver.to_le_bytes());
    transport[8..16].copy_from_slice(&counter.to_le_bytes());
    let cases: [(&[u8], NativeHeader); 4] = [
        (&init, NativeHeader::Initiation { sender }),
        (&response, NativeHeader::Response { sender, receiver }),
        (&cookie, NativeHeader::Cookie { receiver }),
        (&transport, NativeHeader::Transport { receiver, counter }),
    ];
    for (bytes, expected) in cases {
        let message = NativeMessage::parse(bytes, 1500).unwrap();
        assert_eq!(message.header(), expected);
        assert_eq!(message.kind(), expected.kind());
        assert_eq!(message.as_bytes().as_ptr(), bytes.as_ptr());
        assert_eq!(message.as_bytes(), bytes);
    }
}

#[test]
fn every_length_through_reference_buffer_boundary() {
    let mut storage = [0; 1501];
    let cases = [
        (MessageKind::Initiation, 148, false),
        (MessageKind::Response, 92, false),
        (MessageKind::Cookie, 64, false),
        (MessageKind::Transport, 32, true),
    ];
    for (kind, size, variable) in cases {
        storage[..4].copy_from_slice(&kind.type_word().to_le_bytes());
        for length in 0..=storage.len() {
            let actual = NativeMessage::parse(&storage[..length], 1500).map(|view| view.kind());
            let expected = if length > 1500 {
                Err(MessageError::Oversized)
            } else if length < 4 {
                Err(MessageError::Truncated)
            } else if length == size || (variable && length > size) {
                Ok(kind)
            } else {
                Err(MessageError::WrongLength)
            };
            assert_eq!(actual, expected, "{kind:?} length {length}");
        }
    }
}

#[test]
fn full_type_word_is_checked_instead_of_low_byte_only() {
    for word in [0, 5, 256, 257, 65_537, 16_777_217, u32::MAX] {
        let bytes = frame::<148>(word);
        assert_eq!(
            NativeMessage::parse(&bytes, 1500).unwrap_err(),
            MessageError::UnknownType
        );
    }
}

#[test]
fn caller_limit_is_independent_of_structural_type() {
    let bytes = frame::<1501>(4);
    assert_eq!(
        NativeMessage::parse(&bytes, 1500).unwrap_err(),
        MessageError::Oversized
    );
    let admitted = NativeMessage::parse(&bytes, bytes.len()).unwrap();
    assert_eq!(admitted.kind(), MessageKind::Transport);
    assert_eq!(
        NativeMessage::parse(&bytes[..1], 0).unwrap_err(),
        MessageError::Oversized
    );
}

#[test]
fn diagnostic_output_does_not_expose_metadata_or_payload() {
    let mut bytes = frame::<32>(4);
    bytes[4..].fill(0x5a);
    let message = NativeMessage::parse(&bytes, 1500).unwrap();
    assert_eq!(
        format!("{message:?}"),
        "NativeMessage { kind: Transport, length: 32, .. }"
    );
    assert_eq!(
        format!("{:?}", message.header()),
        "NativeHeader { kind: Transport, .. }"
    );
}

fn decision(result: Result<NativeMessage<'_>, MessageError>) -> &'static str {
    match result {
        Ok(message) => match message.kind() {
            MessageKind::Initiation => "initiation",
            MessageKind::Response => "response",
            MessageKind::Cookie => "cookie",
            MessageKind::Transport => "transport",
        },
        Err(MessageError::Oversized) => "oversized",
        Err(MessageError::Truncated) => "truncated",
        Err(MessageError::UnknownType) => "unknown_type",
        Err(MessageError::WrongLength) => "wrong_length",
    }
}

#[test]
fn shared_reference_shape_cases() {
    let fixture = include_str!("fixtures/native_message_shapes.tsv");
    let mut storage = [0; 1501];
    let mut count = 0;
    for line in fixture.lines().skip(1) {
        let row: [&str; 6] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let word: u32 = row[1].parse().unwrap();
        let length: usize = row[2].parse().unwrap();
        let limit: usize = row[3].parse().unwrap();
        storage[..4].copy_from_slice(&word.to_le_bytes());
        let actual = decision(NativeMessage::parse(&storage[..length], limit));
        assert_eq!(actual, row[5], "{}", row[0]);
        count += 1;
    }
    assert_eq!(count, 43);
}
