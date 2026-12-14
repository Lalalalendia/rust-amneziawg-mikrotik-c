use std::time::{Duration, Instant};

use super::fixtures::{client, core, data, encode, handshake};
use crate::protocol::native::NativeMessage;
use crate::runtime::server::ServerCore;
use crate::runtime::server::bootstrap::Bootstrap;
use crate::session::provisional::{Candidate, Token};

fn source(peer: u8) -> Candidate {
    Candidate {
        profile: peer,
        address: ([127, 0, 0, 1], 1000 + u16::from(peer)).into(),
    }
}

fn open(
    boot: &mut Bootstrap,
    core: &ServerCore,
    route: Candidate,
    index: u32,
    now: Instant,
) -> Token {
    let native = handshake(1, index, 0, 1);
    let wire = encode(&client(route.profile, route.profile), &native);
    boot.forward_initiation(core, route, &wire, &mut [0; 1500], now, |bytes| {
        Ok(bytes.len())
    })
    .unwrap()
}

fn reply(
    boot: &mut Bootstrap,
    core: &ServerCore,
    token: Token,
    peer: u8,
    indices: (u32, u32),
    now: Instant,
) {
    let bytes = handshake(2, indices.1, indices.0, peer + 2);
    let native = NativeMessage::parse(&bytes, 1500).unwrap();
    boot.forward_response(core, token, &native, &mut [0; 1500], now, |_, wire| {
        Ok(wire.len())
    })
    .unwrap();
}

fn exchange(
    boot: &Bootstrap,
    core: &ServerCore,
    route: Candidate,
    indices: (u32, u32),
    now: Instant,
) {
    let incoming = data(indices.1, 3);
    let wire = encode(&client(route.profile, route.profile), &incoming);
    boot.forward_static_client(core, route, &wire, &mut [0; 1500], now, |bytes| {
        assert_eq!(bytes, incoming);
        Ok(bytes.len())
    })
    .unwrap();
    let outgoing = data(indices.0, 4);
    let native = NativeMessage::parse(&outgoing, 1500).unwrap();
    boot.forward_static_native(core, &native, &mut [0; 1500], now, |address, wire| {
        assert_eq!(address, route.address);
        let mut output = [0; 1500];
        let converted = client(route.profile, route.profile)
            .decode(wire, &mut output)
            .unwrap();
        assert_eq!(&output[..converted.length], outgoing);
        Ok(wire.len())
    })
    .unwrap();
}

#[test]
fn leases_survive_candidate_expiry_and_same_address_rekey_without_refresh() {
    let now = Instant::now();
    let core = core();
    let mut boot = Bootstrap::with_static_leases(&core).unwrap();
    let a = source(0);
    let b = source(1);
    let first = open(&mut boot, &core, a, 10, now);
    reply(&mut boot, &core, first, 0, (10, 100), now);
    let second = open(&mut boot, &core, b, 20, now);
    reply(&mut boot, &core, second, 1, (20, 200), now);

    let repeated = now + Duration::from_secs(14);
    reply(&mut boot, &core, first, 0, (10, 100), repeated);
    let later = now + Duration::from_secs(16);
    assert_eq!(boot.expire(later), 2);
    assert!(boot.sent_response(&core, first, 10, later).is_none());
    exchange(&boot, &core, a, (10, 100), later);
    exchange(&boot, &core, b, (20, 200), later);

    let new = open(&mut boot, &core, a, 11, later);
    reply(&mut boot, &core, new, 0, (11, 101), later);
    exchange(&boot, &core, a, (10, 100), later);
    exchange(&boot, &core, a, (11, 101), later);
    assert!(core.sessions.lookup(11, later).is_none());

    let deadline = now + Duration::from_secs(180);
    let bytes = data(10, 5);
    let message = NativeMessage::parse(&bytes, 1500).unwrap();
    assert!(
        boot.forward_static_native(&core, &message, &mut [0; 1500], deadline, |_, _| {
            panic!("expired original lease")
        })
        .is_err()
    );
    exchange(&boot, &core, a, (11, 101), deadline);
}

#[test]
fn failed_send_and_live_index_or_address_conflict_preserve_old_routes() {
    let now = Instant::now();
    let core = core();
    let mut boot = Bootstrap::with_static_leases(&core).unwrap();
    let a = source(0);
    let b = source(1);
    let first = open(&mut boot, &core, a, 10, now);
    reply(&mut boot, &core, first, 0, (10, 100), now);
    let second = open(&mut boot, &core, b, 20, now);
    let bytes = handshake(2, 200, 20, 3);
    let response = NativeMessage::parse(&bytes, 1500).unwrap();
    assert!(
        boot.forward_response(&core, second, &response, &mut [0; 1500], now, |_, _| {
            Err(std::io::ErrorKind::WouldBlock.into())
        })
        .is_err()
    );
    let bytes = data(20, 4);
    let native = NativeMessage::parse(&bytes, 1500).unwrap();
    assert!(
        boot.forward_static_native(&core, &native, &mut [0; 1500], now, |_, _| {
            panic!("failed response created a lease")
        })
        .is_err()
    );

    let later = now + Duration::from_secs(16);
    boot.expire(later);
    let reused = handshake(1, 10, 0, 1);
    let wire = encode(&client(0, 0), &reused);
    assert!(
        boot.forward_initiation(&core, a, &wire, &mut [0; 1500], later, |_| {
            panic!("live index reused")
        })
        .is_err()
    );
    let moved = Candidate {
        address: "127.0.0.1:3030".parse().unwrap(),
        ..a
    };
    let token = open(&mut boot, &core, moved, 11, later);
    let bytes = handshake(2, 101, 11, 2);
    let response = NativeMessage::parse(&bytes, 1500).unwrap();
    assert!(
        boot.forward_response(&core, token, &response, &mut [0; 1500], later, |_, _| {
            panic!("unapproved static route move")
        })
        .is_err()
    );
    exchange(&boot, &core, a, (10, 100), later);
    assert!(core.sessions.lookup(10, later).is_none());
}

#[test]
fn fresh_handshake_at_new_port_keeps_old_and_other_peer_routes_immutable() {
    let now = Instant::now();
    let core = core();
    let mut boot = Bootstrap::with_rehandshake_leases(&core).unwrap();
    let a = source(0);
    let b = source(1);
    let moved = Candidate {
        address: "127.0.0.1:3030".parse().unwrap(),
        ..a
    };
    let first = open(&mut boot, &core, a, 10, now);
    reply(&mut boot, &core, first, 0, (10, 100), now);
    let other = open(&mut boot, &core, b, 20, now);
    reply(&mut boot, &core, other, 1, (20, 200), now);

    let later = now + Duration::from_secs(16);
    let wire = encode(&client(0, 0), &data(100, 3));
    assert!(
        boot.forward_static_client(&core, moved, &wire, &mut [0; 1500], later, |_| {
            panic!("transport alone changed address")
        })
        .is_err()
    );
    exchange(&boot, &core, a, (10, 100), later);
    let fresh = open(&mut boot, &core, moved, 11, later);
    reply(&mut boot, &core, fresh, 0, (11, 101), later);
    exchange(&boot, &core, moved, (11, 101), later);
    exchange(&boot, &core, a, (10, 100), later);
    exchange(&boot, &core, b, (20, 200), later);
    let wire = encode(&client(0, 0), &data(101, 3));
    assert!(
        boot.forward_static_client(&core, a, &wire, &mut [0; 1500], later, |_| {
            panic!("old address acquired new route")
        })
        .is_err()
    );
    assert!(core.sessions.lookup(11, later).is_none());
}
