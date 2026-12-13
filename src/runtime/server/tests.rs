use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD};

use super::{ClientApproval, ServerCore, ServerError};
use crate::config::general::Mode;
use crate::config::input::ConfigInput;
use crate::config::profile_set::{ProfileAdmission, ProfileSet};
use crate::config::validation::JunkBudget;
use crate::crypto::hash::{blake2s128_mac, blake2s256_parts};
use crate::protocol::wire::{FrameError, WireProfile};
use crate::session::delivery::Target;
use crate::session::{Route, SessionError, Ticket};

const TTL: Duration = Duration::from_secs(60);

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

fn core() -> ServerCore {
    let mut config = values();
    config.insert(
        "AWG_CLIENT_PUBS".into(),
        format!("{},{}", STANDARD.encode([2; 32]), STANDARD.encode([3; 32])),
    );
    ServerCore::new(&profiles(&config, Mode::Server), TTL).unwrap()
}

fn client(peer: u8, profile: u8) -> WireProfile {
    let mut config = values();
    config.insert("AWG_CLIENT_PUB".into(), STANDARD.encode([peer + 2; 32]));
    WireProfile::new(&profiles(&config, Mode::Normal), Mode::Normal, usize::from(profile))
        .unwrap()
}

fn route(peer: u8, profile: u8, address: &str) -> Route {
    Route {
        peer,
        profile,
        address: address.parse().unwrap(),
    }
}

fn handshake(kind: u32, sender: u32, receiver: u32, public: u8) -> Vec<u8> {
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

fn data(receiver: u32, counter: u64) -> [u8; 48] {
    let mut native = [0x6a; 48];
    native[..4].copy_from_slice(&4_u32.to_le_bytes());
    native[4..8].copy_from_slice(&receiver.to_le_bytes());
    native[8..16].copy_from_slice(&counter.to_le_bytes());
    native
}

fn encode(codec: &WireProfile, native: &[u8]) -> Vec<u8> {
    let mut wire = [0; 1500];
    let converted = codec.encode(native, &mut wire, 1500).unwrap();
    wire[..converted.length].to_vec()
}

fn admit(core: &mut ServerCore, client_index: u32, source: Route, now: Instant) -> Ticket {
    let codec = client(source.peer, source.profile);
    let native = handshake(1, client_index, 0, 1);
    let wire = encode(&codec, &native);
    let mut output = [0; 1500];
    let plan = core
        .receive(source, &wire, &mut output, now, |message, actual| {
            assert!(actual == source);
            assert_eq!(message.as_bytes(), native.as_slice());
            Some(ClientApproval::Initiation)
        })
        .unwrap();
    assert!(core.resolve_ingress(&plan, now) == Some(source));
    plan.ticket()
}

fn establish(core: &mut ServerCore, ticket: Ticket, peer: u8, ci: u32, si: u32, now: Instant) {
    let native = handshake(2, si, ci, peer + 2);
    let mut wire = [0; 1500];
    let plan = core
        .prepare_delivery(&native, Target::Session(ticket), &mut wire, 1500, now)
        .unwrap();
    assert!(core.resolve_delivery(&plan, now).is_some());
    assert!(core.capture_ingress(ticket, now).is_some());
}

#[test]
fn two_peers_use_distinct_profiles_and_correct_native_destinations() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let b = route(1, 1, "[::1]:202");
    let first = admit(&mut server, 10, a, now);
    let second = admit(&mut server, 20, b, now);
    establish(&mut server, first, 0, 10, 100, now);
    establish(&mut server, second, 1, 20, 200, now);

    for (source, ticket, ci, si) in [(a, first, 10, 100), (b, second, 20, 200)] {
        let codec = client(source.peer, source.profile);
        let incoming = data(si, 1);
        let wire = encode(&codec, &incoming);
        let binding = server.capture_ingress(ticket, now).unwrap();
        let mut output = [0; 1500];
        let plan = server
            .receive(source, &wire, &mut output, now, |_, _| {
                Some(ClientApproval::Transport(binding))
            })
            .unwrap();
        assert_eq!(plan.native(), incoming.as_slice());
        assert!(server.resolve_ingress(&plan, now) == Some(source));

        let native = data(ci, 2);
        let mut wire = [0; 1500];
        let prepared = server
            .prepare_delivery(&native, Target::Session(ticket), &mut wire, 1500, now)
            .unwrap();
        let (actual, encoded) = server.resolve_delivery(&prepared, now).unwrap();
        assert!(actual == source);
        let word = 104 + 100 * u32::from(source.profile);
        assert_eq!(encoded[..4], word.to_le_bytes());
        let mut decoded = [0; 1500];
        let converted = codec.decode(encoded, &mut decoded).unwrap();
        assert_eq!(&decoded[..converted.length], native.as_slice());
    }
}

#[test]
fn bad_recipient_or_insufficient_output_does_not_bind_session() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let ticket = admit(&mut server, 10, a, now);
    let wrong = handshake(2, 100, 10, 3);
    let correct = handshake(2, 100, 10, 2);
    let mut output = [0; 1500];
    assert_eq!(
        server
            .prepare_delivery(&wrong, Target::Session(ticket), &mut output, 1500, now)
            .err(),
        Some(ServerError::Wire(FrameError::InvalidNative))
    );
    assert!(server.capture_ingress(ticket, now).is_none());
    assert_eq!(
        server
            .prepare_delivery(&correct, Target::Session(ticket), &mut output[..8], 1500, now)
            .err(),
        Some(ServerError::Wire(FrameError::Size))
    );
    assert!(server.capture_ingress(ticket, now).is_none());
    establish(&mut server, ticket, 0, 10, 100, now);

    let invalid = data(11, 0);
    assert_eq!(
        server
            .prepare_delivery(&invalid, Target::Session(ticket), &mut output, 1500, now)
            .err(),
        Some(ServerError::Session(SessionError::Ownership))
    );
}

#[test]
fn migration_invalidates_prepared_output_and_leaves_other_client_intact() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let b = Route { peer: 1, ..a };
    let first = admit(&mut server, 10, a, now);
    let second = admit(&mut server, 20, b, now);
    establish(&mut server, first, 0, 10, 100, now);
    establish(&mut server, second, 1, 20, 200, now);
    let native_a = data(10, 1);
    let native_b = data(20, 1);
    let mut wire_a = [0; 1500];
    let mut wire_b = [0; 1500];
    let plan_a = server
        .prepare_delivery(&native_a, Target::Session(first), &mut wire_a, 1500, now)
        .unwrap();
    let plan_b = server
        .prepare_delivery(&native_b, Target::Session(second), &mut wire_b, 1500, now)
        .unwrap();

    let moved = Route {
        address: "[::1]:303".parse().unwrap(),
        ..a
    };
    let binding = server.capture_ingress(first, now).unwrap();
    let wire = encode(&client(0, 0), &data(100, 2));
    let mut output = [0; 1500];
    assert_eq!(
        server
            .receive(moved, &wire, &mut output, now, |_, _| None)
            .err(),
        Some(ServerError::Declined)
    );
    assert!(server.resolve_delivery(&plan_a, now).is_some());
    let approved = server
        .receive(moved, &wire, &mut output, now, |_, _| {
            Some(ClientApproval::Transport(binding))
        })
        .unwrap();
    assert!(server.resolve_ingress(&approved, now) == Some(moved));
    assert!(server.resolve_delivery(&plan_a, now).is_none());
    assert!(server.resolve_delivery(&plan_b, now).unwrap().0 == b);
    assert_eq!(server.expire(now + TTL), 2);
    assert!(server.resolve_delivery(&plan_b, now + TTL).is_none());
}

#[test]
fn server_initiation_requires_recipient_match_and_current_peer() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let b = route(1, 1, "127.0.0.1:202");
    admit(&mut server, 10, a, now);
    admit(&mut server, 20, b, now);
    let native = handshake(1, 500, 0, 3);
    let mut output = [0; 1500];
    assert_eq!(
        server
            .prepare_delivery(&native, Target::Initiate(0), &mut output, 1500, now)
            .err(),
        Some(ServerError::Wire(FrameError::InvalidNative))
    );
    let plan = server
        .prepare_delivery(&native, Target::Initiate(1), &mut output, 1500, now)
        .unwrap();
    let (actual, wire) = server.resolve_delivery(&plan, now).unwrap();
    assert!(actual == b);
    assert_eq!(wire[..4], 201_u32.to_le_bytes());
    let later = now + Duration::from_secs(1);
    admit(&mut server, 21, b, later);
    assert!(server.resolve_delivery(&plan, later).is_none());
}
