use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::fixtures::{client, core, data, encode, handshake};
use crate::protocol::native::NativeMessage;
use crate::runtime::server::ServerCore;
use crate::runtime::server::bootstrap::Bootstrap;
use crate::session::provisional::Candidate;

fn setup(bootstrap: &mut Bootstrap, server: &ServerCore, peer: u8, now: Instant) -> Candidate {
    let source = Candidate {
        profile: peer,
        address: ([127, 0, 0, 1], 1000 + u16::from(peer)).into(),
    };
    let ci = 10 + u32::from(peer);
    let si = 100 + u32::from(peer);
    let initiation = handshake(1, ci, 0, 1);
    let wire = encode(&client(peer, peer), &initiation);
    let token = bootstrap
        .forward_initiation(server, source, &wire, &mut [0; 1500], now, |bytes| {
            Ok(bytes.len())
        })
        .unwrap();
    let response = handshake(2, si, ci, peer + 2);
    let native = NativeMessage::parse(&response, 1500).unwrap();
    bootstrap
        .forward_response(server, token, &native, &mut [0; 1500], now, |_, wire| {
            Ok(wire.len())
        })
        .unwrap();
    source
}

#[test]
fn fixed_provisional_routes_forward_each_payload_without_confirming_a_peer() {
    let now = Instant::now();
    let server = core();
    let mut bootstrap = Bootstrap::new(&server).unwrap();
    let routes = [
        setup(&mut bootstrap, &server, 0, now),
        setup(&mut bootstrap, &server, 1, now),
    ];
    let mut output = [0; 1500];
    for peer in 0..2_u8 {
        let source = routes[usize::from(peer)];
        let incoming = data(100 + u32::from(peer), 3);
        let wire = encode(&client(peer, peer), &incoming);
        bootstrap
            .forward_static_client(&server, source, &wire, &mut output, now, |bytes| {
                assert_eq!(bytes, incoming);
                Ok(bytes.len())
            })
            .unwrap();
        let outgoing = data(10 + u32::from(peer), 4);
        let native = NativeMessage::parse(&outgoing, 1500).unwrap();
        bootstrap
            .forward_static_native(&server, &native, &mut output, now, |address, wire| {
                assert_eq!(address, source.address);
                let mut decoded = [0; 1500];
                let converted = client(peer, peer).decode(wire, &mut decoded).unwrap();
                assert_eq!(&decoded[..converted.length], outgoing);
                Ok(wire.len())
            })
            .unwrap();
        assert!(server.sessions.lookup(10 + u32::from(peer), now).is_none());
    }
}

#[test]
fn movement_cross_peer_profile_foreign_core_and_expiry_are_rejected() {
    let now = Instant::now();
    let server = core();
    let mut bootstrap = Bootstrap::new(&server).unwrap();
    let a = setup(&mut bootstrap, &server, 0, now);
    let b = setup(&mut bootstrap, &server, 1, now);
    let mut output = [0; 1500];
    let incoming = data(100, 3);
    let mut moved = a;
    moved.address = SocketAddr::from(([127, 0, 0, 1], 1999));
    for wrong in [b, moved, Candidate { profile: 1, ..a }] {
        let wire = encode(&client(0, wrong.profile), &incoming);
        assert!(
            bootstrap
                .forward_static_client(&server, wrong, &wire, &mut output, now, |_| {
                    panic!("wrong route")
                })
                .is_err()
        );
    }
    let wire = encode(&client(0, 0), &incoming);
    let native_bytes = data(10, 4);
    let native = NativeMessage::parse(&native_bytes, 1500).unwrap();
    let deadline = now + Duration::from_secs(15);
    assert!(
        bootstrap
            .forward_static_client(&server, a, &wire, &mut output, deadline, |_| {
                panic!("expired route")
            })
            .is_err()
    );
    assert!(
        bootstrap
            .forward_static_native(&server, &native, &mut output, deadline, |_, _| {
                panic!("expired route")
            })
            .is_err()
    );
    assert!(
        bootstrap
            .forward_static_native(&core(), &native, &mut output, now, |_, _| {
                panic!("foreign owner")
            })
            .is_err()
    );
    assert!(server.sessions.lookup(10, now).is_none());
    assert!(server.sessions.lookup(11, now).is_none());
}
