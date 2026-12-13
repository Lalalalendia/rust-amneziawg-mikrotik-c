use base64::{Engine as _, engine::general_purpose::STANDARD};

use super::ServerCodecs;
use crate::config::general::Mode;
use crate::crypto::hash::{blake2s128_mac, blake2s256_parts};
use crate::protocol::native::NativeMessage;
use crate::protocol::wire::{FrameError, WireProfile};

mod fixtures;
use fixtures::{handshake, peer_list, profiles, values};
mod registry;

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
fn shared_server_codec_round_trips_ranged_padded_transport() {
    let mut config = values();
    config.insert("AWG_CLIENT_PUBS".into(), peer_list());
    config.insert("AWG_H4".into(), "400-431".into());
    config.insert("AWG_S4".into(), "16".into());
    let server = ServerCodecs::new(&profiles(&config, Mode::Server)).unwrap();
    for peer in 0..2_u8 {
        let mut client_config = config.clone();
        client_config.remove("AWG_CLIENT_PUBS");
        client_config.insert("AWG_CLIENT_PUB".into(), STANDARD.encode([peer + 2; 32]));
        let client_profiles = profiles(&client_config, Mode::Normal);
        let client = WireProfile::new(&client_profiles, Mode::Normal, 0).unwrap();
        for size in [32, 64, 148, 512, 1400] {
            let mut native = vec![0x5a; size];
            native[..4].copy_from_slice(&4_u32.to_le_bytes());
            let mut wire = [0x7d; 1500];
            let encoded = server.encode(peer, 0, &native, &mut wire, 1500).unwrap();
            assert_eq!(encoded.length, size + 16);
            let word = u32::from_le_bytes(wire[16..20].try_into().unwrap());
            assert!((400..=431).contains(&word));
            assert!(wire[encoded.length..].iter().all(|byte| *byte == 0x7d));
            let mut restored = [0x7d; 1500];
            let decoded = client
                .decode(&wire[..encoded.length], &mut restored)
                .unwrap();
            assert_eq!(decoded.length, size);
            assert_eq!(&restored[..size], native.as_slice());

            let encoded = client.encode(&native, &mut wire, 1500).unwrap();
            let decoded = server
                .decode(0, &wire[..encoded.length], &mut restored)
                .unwrap();
            assert_eq!(&restored[..decoded.length], native.as_slice());
        }
    }
    let mut native = [0x5a; 64];
    native[..4].copy_from_slice(&4_u32.to_le_bytes());
    let mut untouched = [0x7d; 1500];
    assert_eq!(
        server.encode(2, 0, &native, &mut untouched, 1500),
        Err(FrameError::Profile)
    );
    assert_eq!(untouched, [0x7d; 1500]);
}
