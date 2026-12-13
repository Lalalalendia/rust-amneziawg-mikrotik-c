use base64::{Engine as _, engine::general_purpose::STANDARD};

use super::ServerCodecs;
use super::fixtures::{admission, handshake, peer_list, profiles, values};
use crate::config::general::Mode;
use crate::config::input::ConfigInput;
use crate::config::keys::{MAX_SERVER_PEERS, PeerFileContents};
use crate::config::profile_set::ProfileSet;
use crate::protocol::native::NativeMessage;
use crate::protocol::wire::FrameError;

#[test]
fn configured_peer_order_is_preserved_without_legacy_fallback() {
    let mut config = values();
    config.insert("AWG_CLIENT_PUB".into(), STANDARD.encode([9; 32]));
    config.insert("AWG_CLIENT_PUBS".into(), peer_list());
    config.insert("AWG_CLIENT_PUBS_FILE".into(), "fixture".into());
    let file = format!("{},{}", STANDARD.encode([3; 32]), STANDARD.encode([4; 32]));
    let admitted = ProfileSet::parse(
        &ConfigInput::new(&config),
        Mode::Server,
        admission(Some(PeerFileContents {
            path: "fixture",
            text: &file,
        })),
    )
    .unwrap();
    let server = ServerCodecs::new(&admitted).unwrap();
    assert_eq!(server.peer_count(), 3);
    for (public, expected) in [(2, Some(0)), (3, Some(1)), (4, Some(2)), (9, None)] {
        let bytes = handshake(2, &[public; 32]);
        assert_eq!(
            server.intended_peer(&NativeMessage::parse(&bytes, 1500).unwrap()),
            expected
        );
    }

    config.remove("AWG_CLIENT_PUBS");
    config.remove("AWG_CLIENT_PUBS_FILE");
    let single = ServerCodecs::new(&profiles(&config, Mode::Server)).unwrap();
    assert_eq!(single.peer_count(), 1);
    let native = handshake(1, &[9; 32]);
    assert_eq!(
        single.intended_peer(&NativeMessage::parse(&native, 1500).unwrap()),
        Some(0)
    );
    let mut output = [0x7d; 1500];
    assert_eq!(
        single.encode(1, 0, &native, &mut output, 1500),
        Err(FrameError::Profile)
    );
    assert_eq!(
        single.encode(0, 2, &native, &mut output, 1500),
        Err(FrameError::Profile)
    );
    assert_eq!(output, [0x7d; 1500]);
}

fn public(index: u16) -> [u8; 32] {
    let mut key = [0x55; 32];
    key[..2].copy_from_slice(&index.to_le_bytes());
    key
}

#[test]
fn full_peer_table_and_four_layouts_are_bounded() {
    let mut config = values();
    let list = (0..256_u16)
        .map(|i| STANDARD.encode(public(i)))
        .collect::<Vec<_>>()
        .join(",");
    config.insert("AWG_CLIENT_PUBS".into(), list);
    for stage in 2..=3 {
        for kind in 1..=4 {
            config.insert(
                format!("AWG_FB{stage}_H{kind}"),
                (100 * (stage + 1) + kind).to_string(),
            );
            config.insert(format!("AWG_FB{stage}_S{kind}"), "0".into());
        }
    }
    let server = ServerCodecs::new(&profiles(&config, Mode::Server)).unwrap();
    assert_eq!(server.peer_count(), MAX_SERVER_PEERS);
    assert_eq!(server.profile_count(), 4);
    let native = handshake(1, &public(255));
    assert_eq!(
        server.intended_peer(&NativeMessage::parse(&native, 1500).unwrap()),
        Some(255)
    );
    let mut wire = [0; 1500];
    server.encode(255, 3, &native, &mut wire, 1500).unwrap();
    assert_eq!(wire[..4], 401_u32.to_le_bytes());

    config.insert("AWG_CLIENT_PUBS".into(), STANDARD.encode([0; 32]));
    assert!(matches!(
        ServerCodecs::new(&profiles(&config, Mode::Server)),
        Err(FrameError::Profile)
    ));
    config.insert("AWG_CLIENT_PUBS".into(), peer_list());
    config.insert("AWG_SERVER_PUB".into(), STANDARD.encode([0; 32]));
    assert!(matches!(
        ServerCodecs::new(&profiles(&config, Mode::Server)),
        Err(FrameError::Profile)
    ));
}
