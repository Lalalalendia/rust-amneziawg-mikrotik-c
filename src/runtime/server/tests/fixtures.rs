use std::collections::BTreeMap;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};

use super::ServerCore;
use crate::config::general::Mode;
use crate::config::input::ConfigInput;
use crate::config::profile_set::{ProfileAdmission, ProfileSet};
use crate::config::validation::JunkBudget;
use crate::crypto::hash::{blake2s128_mac, blake2s256_parts};
use crate::protocol::wire::WireProfile;

pub(super) const TTL: Duration = Duration::from_secs(60);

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

fn profiles(values: &BTreeMap<String, String>, mode: Mode) -> ProfileSet<'_> {
    ProfileSet::parse(
        &ConfigInput::new(values),
        mode,
        ProfileAdmission {
            junk: JunkBudget {
                max_packets: 0,
                max_datagram_bytes: 0,
                max_total_bytes: 0,
            },
            peer_file: None,
        },
    )
    .unwrap()
}

pub(super) fn core() -> ServerCore {
    let mut config = values();
    config.insert(
        "AWG_CLIENT_PUBS".into(),
        format!("{},{}", STANDARD.encode([2; 32]), STANDARD.encode([3; 32])),
    );
    ServerCore::new(&profiles(&config, Mode::Server), TTL).unwrap()
}

pub(super) fn client(peer: u8, profile: u8) -> WireProfile {
    let mut config = values();
    config.insert("AWG_CLIENT_PUB".into(), STANDARD.encode([peer + 2; 32]));
    WireProfile::new(
        &profiles(&config, Mode::Normal),
        Mode::Normal,
        usize::from(profile),
    )
    .unwrap()
}

pub(super) fn handshake(kind: u32, sender: u32, receiver: u32, public: u8) -> Vec<u8> {
    let (length, offset) = if kind == 1 { (148, 116) } else { (92, 60) };
    let mut native = vec![0x5a; length];
    native[..4].copy_from_slice(&kind.to_le_bytes());
    native[4..8].copy_from_slice(&sender.to_le_bytes());
    if kind == 2 {
        native[8..12].copy_from_slice(&receiver.to_le_bytes());
    }
    let key = blake2s256_parts(&[b"mac1----", &[public; 32]]);
    let mac = blake2s128_mac(&key, &native[..offset]);
    native[offset..offset + 16].copy_from_slice(&mac);
    native
}

pub(super) fn data(receiver: u32, counter: u64) -> [u8; 48] {
    let mut native = [0x6a; 48];
    native[..4].copy_from_slice(&4_u32.to_le_bytes());
    native[4..8].copy_from_slice(&receiver.to_le_bytes());
    native[8..16].copy_from_slice(&counter.to_le_bytes());
    native
}

pub(super) fn encode(codec: &WireProfile, native: &[u8]) -> Vec<u8> {
    let mut wire = [0; 1500];
    let converted = codec.encode(native, &mut wire, 1500).unwrap();
    wire[..converted.length].to_vec()
}

