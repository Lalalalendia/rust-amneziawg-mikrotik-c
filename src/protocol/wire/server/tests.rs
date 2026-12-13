use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD};

use super::ServerCodecs;
use crate::config::general::Mode;
use crate::config::input::ConfigInput;
use crate::config::keys::{MAX_SERVER_PEERS, PeerFileContents};
use crate::config::profile_set::{ProfileAdmission, ProfileSet};
use crate::config::validation::JunkBudget;
use crate::crypto::hash::{blake2s128_mac, blake2s256_parts};
use crate::protocol::native::NativeMessage;
use crate::protocol::wire::{FrameError, WireProfile};

fn values() -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    for field in ["JC", "JMIN", "JMAX", "S1", "S2", "S3", "S4"] {
        values.insert(format!("AWG_{field}"), "0".into());
    }
    values.insert("AWG_SERVER_PUB".into(), STANDARD.encode([1; 32]));
    for i in 1..=4 {
        values.insert(format!("AWG_H{i}"), (100 + i).to_string());
        values.insert(format!("AWG_FB_H{i}"), (200 + i).to_string());
        values.insert(format!("AWG_FB_S{i}"), "0".into());
    }
    values
}

fn admission(peer_file: Option<PeerFileContents<'_>>) -> ProfileAdmission<'_> {
    ProfileAdmission {
        junk: JunkBudget {
            max_packets: 0,
            max_datagram_bytes: 0,
            max_total_bytes: 0,
        },
        peer_file,
    }
}

fn profiles(values: &BTreeMap<String, String>, mode: Mode) -> ProfileSet<'_> {
    ProfileSet::parse(&ConfigInput::new(values), mode, admission(None)).unwrap()
}

fn peer_list() -> String {
    format!("{},{}", STANDARD.encode([2; 32]), STANDARD.encode([3; 32]))
}

fn handshake(kind: u32, public: &[u8; 32]) -> Vec<u8> {
    let (length, offset) = if kind == 1 { (148, 116) } else { (92, 60) };
    let mut bytes = vec![0x5a; length];
    bytes[..4].copy_from_slice(&kind.to_le_bytes());
    let key = blake2s256_parts(&[b"mac1----", public]);
    let mac = blake2s128_mac(&key, &bytes[..offset]);
    bytes[offset..offset + 16].copy_from_slice(&mac);
    bytes
}

#[test]
fn shared_layouts_use_only_the_selected_recipient_mac() {
    let mut config = values();
    config.insert("AWG_CLIENT_PUBS".into(), peer_list());
    let server = ServerCodecs::new(&profiles(&config, Mode::Server)).unwrap();
    assert_eq!(server.peer_count(), 2);
    assert_eq!(server.profile_count(), 2);
    for peer in 0..2_u8 {
        let public = [peer + 2; 32];
        let key = blake2s256_parts(&[b"mac1----", &public]);
        let mut client_config = values();
        client_config.insert("AWG_CLIENT_PUB".into(), STANDARD.encode(public));
        let client_profiles = profiles(&client_config, Mode::Normal);
        for profile in 0..2_u8 {
            let client =
                WireProfile::new(&client_profiles, Mode::Normal, usize::from(profile)).unwrap();
            for kind in [1_u32, 2] {
                let native = handshake(kind, &public);
                let message = NativeMessage::parse(&native, 1500).unwrap();
                assert_eq!(server.intended_peer(&message), Some(peer));
                let mut wire = [0; 1500];
                let conversion = server
                    .encode(peer, profile, &native, &mut wire, 1500)
                    .unwrap();
                let expected = 100 * (u32::from(profile) + 1) + kind;
                assert_eq!(wire[..4], expected.to_le_bytes());
                let offset = if kind == 1 { 116 } else { 60 };
                assert_eq!(
                    wire[offset..offset + 16],
                    blake2s128_mac(&key, &wire[..offset])
                );
                let mut decoded = [0; 1500];
                let result = client
                    .decode(&wire[..conversion.length], &mut decoded)
                    .unwrap();
                assert_eq!(&decoded[..result.length], native.as_slice());

                let mut untouched = [0x7d; 1500];
                assert_eq!(
                    server.encode(1 - peer, profile, &native, &mut untouched, 1500),
                    Err(FrameError::InvalidNative)
                );
                assert_eq!(untouched, [0x7d; 1500]);
            }
        }
    }
}

#[test]
fn client_frames_restore_common_server_mac_for_both_profiles() {
    let mut config = values();
    config.insert("AWG_CLIENT_PUBS".into(), peer_list());
    let server = ServerCodecs::new(&profiles(&config, Mode::Server)).unwrap();
    for peer in [2_u8, 3] {
        let mut client_config = values();
        client_config.insert("AWG_CLIENT_PUB".into(), STANDARD.encode([peer; 32]));
        let client_profiles = profiles(&client_config, Mode::Normal);
        for profile in 0..2_u8 {
            let client =
                WireProfile::new(&client_profiles, Mode::Normal, usize::from(profile)).unwrap();
            let native = handshake(1, &[1; 32]);
            let mut wire = [0; 1500];
            let encoded = client.encode(&native, &mut wire, 1500).unwrap();
            let mut decoded = [0; 1500];
            let result = server
                .decode(profile, &wire[..encoded.length], &mut decoded)
                .unwrap();
            assert_eq!(&decoded[..result.length], native.as_slice());
            assert_eq!(
                server.intended_peer(NativeMessage::parse(&native, 1500).as_ref().unwrap()),
                None
            );
        }
    }
}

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
