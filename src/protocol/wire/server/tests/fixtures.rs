use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD};

use crate::config::general::Mode;
use crate::config::input::ConfigInput;
use crate::config::keys::PeerFileContents;
use crate::config::profile_set::{ProfileAdmission, ProfileSet};
use crate::config::validation::JunkBudget;
use crate::crypto::hash::{blake2s128_mac, blake2s256_parts};

pub(super) fn values() -> BTreeMap<String, String> {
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

pub(super) fn admission(peer_file: Option<PeerFileContents<'_>>) -> ProfileAdmission<'_> {
    ProfileAdmission {
        junk: JunkBudget {
            max_packets: 0,
            max_datagram_bytes: 0,
            max_total_bytes: 0,
        },
        peer_file,
    }
}

pub(super) fn profiles(values: &BTreeMap<String, String>, mode: Mode) -> ProfileSet<'_> {
    ProfileSet::parse(&ConfigInput::new(values), mode, admission(None)).unwrap()
}

pub(super) fn peer_list() -> String {
    format!("{},{}", STANDARD.encode([2; 32]), STANDARD.encode([3; 32]))
}

pub(super) fn handshake(kind: u32, public: &[u8; 32]) -> Vec<u8> {
    let (length, offset) = if kind == 1 { (148, 116) } else { (92, 60) };
    let mut bytes = vec![0x5a; length];
    bytes[..4].copy_from_slice(&kind.to_le_bytes());
    let key = blake2s256_parts(&[b"mac1----", public]);
    let mac = blake2s128_mac(&key, &bytes[..offset]);
    bytes[offset..offset + 16].copy_from_slice(&mac);
    bytes
}

