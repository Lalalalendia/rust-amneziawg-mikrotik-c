use std::time::{Duration, Instant};

use super::{ClientApproval, ServerCore, ServerError};
use crate::protocol::wire::FrameError;
use crate::session::delivery::Target;
use crate::session::{Route, SessionError, Ticket};

mod bootstrap;
mod bootstrap_leases;
mod bootstrap_reply;
mod bootstrap_static;
mod control;
mod fixtures;
mod handshakes;
mod ingress_control;
mod queues;
mod udp;
use fixtures::{TTL, client, core, data, encode, handshake};

fn route(peer: u8, profile: u8, address: &str) -> Route {
    Route {
        peer,
        profile,
        address: address.parse().unwrap(),
    }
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
            .prepare_delivery(
                &correct,
                Target::Session(ticket),
                &mut output[..8],
                1500,
                now
            )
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
