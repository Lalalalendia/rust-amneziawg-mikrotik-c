use std::collections::BTreeMap;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};

use crate::config::general::Mode;
use crate::config::input::ConfigInput;
use crate::config::profile_set::{ProfileAdmission, ProfileSet};
use crate::config::validation::JunkBudget;
use crate::protocol::wire::WireProfile;
use crate::runtime::server::ServerCore;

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

pub(super) fn profiles(values: &BTreeMap<String, String>, mode: Mode) -> ProfileSet<'_> {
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

pub(super) fn server_values() -> BTreeMap<String, String> {
    let mut config = values();
    config.insert(
        "AWG_CLIENT_PUBS".into(),
        format!("{},{}", STANDARD.encode([2; 32]), STANDARD.encode([3; 32])),
    );
    config
}

// Distinct, nonzero synthetic public values, including peer slot 255.
pub(super) fn scale_public(peer: u8) -> [u8; 32] {
    let mut public = [0x55; 32];
    public[0] = peer;
    public
}

pub(super) fn scale_values(count: usize) -> BTreeMap<String, String> {
    assert!((1..=256).contains(&count));
    let mut config = values();
    let list = (0..count)
        .map(|peer| STANDARD.encode(scale_public(u8::try_from(peer).unwrap())))
        .collect::<Vec<_>>()
        .join(",");
    config.insert("AWG_CLIENT_PUBS".into(), list);
    config
}

pub(super) fn core() -> ServerCore {
    ServerCore::new(&profiles(&server_values(), Mode::Server), TTL).unwrap()
}

pub(super) fn client(peer: u8, profile: u8) -> WireProfile {
    client_with_key([peer + 2; 32], profile)
}

pub(super) fn client_with_key(public: [u8; 32], profile: u8) -> WireProfile {
    let mut config = values();
    config.insert("AWG_CLIENT_PUB".into(), STANDARD.encode(public));
    WireProfile::new(
        &profiles(&config, Mode::Normal),
        Mode::Normal,
        usize::from(profile),
    )
    .unwrap()
}

pub(super) fn handshake(kind: u32, sender: u32, receiver: u32, public: u8) -> Vec<u8> {
    handshake_with_key(kind, sender, receiver, [public; 32])
}

pub(super) fn handshake_with_key(
    kind: u32,
    sender: u32,
    receiver: u32,
    public: [u8; 32],
) -> Vec<u8> {
    let length = if kind == 1 { 148 } else { 92 };
    let mut native = vec![0x5a; length];
    native[..4].copy_from_slice(&kind.to_le_bytes());
    native[4..8].copy_from_slice(&sender.to_le_bytes());
    if kind == 2 {
        native[8..12].copy_from_slice(&receiver.to_le_bytes());
    }
    // Integration fixtures use the existing public codec API; independent
    // MAC1 vectors and recipient verification remain in the protocol tests.
    let mut config = values();
    config.insert("AWG_SERVER_PUB".into(), STANDARD.encode(public));
    config.insert("AWG_CLIENT_PUB".into(), STANDARD.encode([9; 32]));
    let profiles = profiles(&config, Mode::Normal);
    let send = WireProfile::new(&profiles, Mode::Normal, 0).unwrap();
    let receive = WireProfile::new(&profiles, Mode::Reverse, 0).unwrap();
    let wire = encode(&send, &native);
    let result = receive.decode(&wire, &mut native).unwrap();
    assert_eq!(result.length, length);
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
