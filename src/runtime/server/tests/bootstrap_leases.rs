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

#[test]
fn server_initiation_targets_exact_peer_and_keeps_absolute_pending_deadline() {
    let now = Instant::now();
    let core = core();
    let mut boot = Bootstrap::with_server_initiation_leases(&core).unwrap();
    let a = source(0);
    let b = source(1);
    let first = open(&mut boot, &core, a, 10, now);
    reply(&mut boot, &core, first, 0, (10, 100), now);
    let second = open(&mut boot, &core, b, 20, now);
    reply(&mut boot, &core, second, 1, (20, 200), now);

    let bytes = handshake(1, 500, 0, 2);
    let message = NativeMessage::parse(&bytes, 1500).unwrap();
    let send_a = |address, wire: &[u8]| {
        assert_eq!(address, a.address);
        let mut decoded = [0; 1500];
        let result = client(0, 0).decode(wire, &mut decoded).unwrap();
        assert_eq!(&decoded[..result.length], bytes);
        Ok(wire.len())
    };
    let token = boot
        .forward_server_initiation(&core, &message, &mut [0; 1500], now, send_a)
        .unwrap();
    let later = now + Duration::from_secs(14);
    let repeated = boot
        .forward_server_initiation(&core, &message, &mut [0; 1500], later, send_a)
        .unwrap();
    assert!(repeated == token);

    let other = handshake(1, 500, 0, 3);
    let message = NativeMessage::parse(&other, 1500).unwrap();
    assert!(
        boot.forward_server_initiation(&core, &message, &mut [0; 1500], later, |_, _| {
            panic!("pending native index reused for another peer")
        })
        .is_err()
    );
    let deadline = now + Duration::from_secs(15);
    let fresh = boot
        .forward_server_initiation(
            &core,
            &message,
            &mut [0; 1500],
            deadline,
            |address, wire| {
                assert_eq!(address, b.address);
                Ok(wire.len())
            },
        )
        .unwrap();
    assert!(fresh != token);
    exchange(&boot, &core, a, (10, 100), deadline);
    exchange(&boot, &core, b, (20, 200), deadline);
}

#[test]
fn server_initiation_rejects_unknown_ambiguous_and_occupied_routes() {
    let now = Instant::now();
    let core = core();
    let mut boot = Bootstrap::with_server_initiation_leases(&core).unwrap();
    let a = source(0);
    let first = open(&mut boot, &core, a, 10, now);
    reply(&mut boot, &core, first, 0, (10, 100), now);
    for (index, peer) in [(500, 9), (501, 3), (100, 2)] {
        let bytes = handshake(1, index, 0, peer);
        let message = NativeMessage::parse(&bytes, 1500).unwrap();
        assert!(
            boot.forward_server_initiation(&core, &message, &mut [0; 1500], now, |_, _| {
                panic!("unknown peer or busy native index")
            })
            .is_err()
        );
    }

    let moved = Candidate {
        address: "127.0.0.1:3030".parse().unwrap(),
        ..a
    };
    let later = now + Duration::from_secs(16);
    let fresh = open(&mut boot, &core, moved, 11, later);
    reply(&mut boot, &core, fresh, 0, (11, 101), later);
    let bytes = handshake(1, 500, 0, 2);
    let message = NativeMessage::parse(&bytes, 1500).unwrap();
    assert!(
        boot.forward_server_initiation(&core, &message, &mut [0; 1500], later, |_, _| {
            panic!("ambiguous live source")
        })
        .is_err()
    );
    let deadline = now + Duration::from_secs(180);
    boot.forward_server_initiation(
        &core,
        &message,
        &mut [0; 1500],
        deadline,
        |address, wire| {
            assert_eq!(address, moved.address);
            Ok(wire.len())
        },
    )
    .unwrap();
}

#[test]
fn failed_server_initiation_send_never_reserves_native_index() {
    let now = Instant::now();
    let core = core();
    let mut boot = Bootstrap::with_server_initiation_leases(&core).unwrap();
    let first = open(&mut boot, &core, source(0), 10, now);
    reply(&mut boot, &core, first, 0, (10, 100), now);
    let second = open(&mut boot, &core, source(1), 20, now);
    reply(&mut boot, &core, second, 1, (20, 200), now);
    let bytes = handshake(1, 500, 0, 2);
    let message = NativeMessage::parse(&bytes, 1500).unwrap();
    assert!(
        boot.forward_server_initiation(&core, &message, &mut [0; 1500], now, |_, wire| {
            Ok(wire.len() - 1)
        })
        .is_err()
    );
    let bytes = handshake(1, 500, 0, 3);
    let message = NativeMessage::parse(&bytes, 1500).unwrap();
    boot.forward_server_initiation(&core, &message, &mut [0; 1500], now, |address, wire| {
        assert_eq!(address, source(1).address);
        Ok(wire.len())
    })
    .unwrap();
}

#[test]
fn server_response_publishes_only_after_full_send_and_never_promotes() {
    let now = Instant::now();
    let core = core();
    let mut boot = Bootstrap::with_server_initiation_leases(&core).unwrap();
    let a = source(0);
    let b = source(1);
    let first = open(&mut boot, &core, a, 10, now);
    reply(&mut boot, &core, first, 0, (10, 100), now);
    let second = open(&mut boot, &core, b, 20, now);
    reply(&mut boot, &core, second, 1, (20, 200), now);
    let bytes = handshake(1, 500, 0, 2);
    let message = NativeMessage::parse(&bytes, 1500).unwrap();
    boot.forward_server_initiation(&core, &message, &mut [0; 1500], now, |_, wire| {
        Ok(wire.len())
    })
    .unwrap();
    let response = handshake(2, 11, 500, 1);
    let wire = encode(&client(0, 0), &response);
    assert!(
        boot.forward_server_response(&core, a, &wire, &mut [0; 1500], now, |bytes| {
            Ok(bytes.len() - 1)
        })
        .is_err()
    );
    let data = data(11, 1);
    let native = NativeMessage::parse(&data, 1500).unwrap();
    assert!(
        boot.forward_static_native(&core, &native, &mut [0; 1500], now, |_, _| {
            panic!("short response published a lease")
        })
        .is_err()
    );
    let hint = boot
        .forward_server_response(&core, a, &wire, &mut [0; 1500], now, |bytes| {
            assert_eq!(bytes, response);
            Ok(bytes.len())
        })
        .unwrap();
    assert_eq!((hint.client_index, hint.server_index), (11, 500));
    assert!(
        boot.forward_server_response(&core, a, &wire, &mut [0; 1500], now, |_| {
            panic!("response reused consumed pending record")
        })
        .is_err()
    );
    exchange(&boot, &core, a, (10, 100), now);
    exchange(&boot, &core, a, (11, 500), now);
    exchange(&boot, &core, b, (20, 200), now);
    assert!(core.sessions.lookup(11, now).is_none());
}

#[test]
fn server_response_rejects_wrong_source_indices_and_expired_pending() {
    let now = Instant::now();
    let core = core();
    let mut boot = Bootstrap::with_server_initiation_leases(&core).unwrap();
    let a = source(0);
    let b = source(1);
    let first = open(&mut boot, &core, a, 10, now);
    reply(&mut boot, &core, first, 0, (10, 100), now);
    let second = open(&mut boot, &core, b, 20, now);
    reply(&mut boot, &core, second, 1, (20, 200), now);
    let bytes = handshake(1, 500, 0, 2);
    let message = NativeMessage::parse(&bytes, 1500).unwrap();
    boot.forward_server_initiation(&core, &message, &mut [0; 1500], now, |_, wire| {
        Ok(wire.len())
    })
    .unwrap();
    let moved = Candidate {
        address: "127.0.0.1:3030".parse().unwrap(),
        ..a
    };
    for (source, sender, receiver) in [
        (moved, 11, 500),
        (b, 11, 500),
        (a, 20, 500),
        (a, 11, 501),
    ] {
        let wire = encode(
            &client(source.profile, source.profile),
            &handshake(2, sender, receiver, 1),
        );
        assert!(
            boot.forward_server_response(&core, source, &wire, &mut [0; 1500], now, |_| {
                panic!("conflicting response reached native")
            })
            .is_err()
        );
    }
    let wire = encode(&client(0, 0), &handshake(2, 11, 500, 1));
    let deadline = now + Duration::from_secs(15);
    assert!(
        boot.forward_server_response(&core, a, &wire, &mut [0; 1500], deadline, |_| {
            panic!("expired response reached native")
        })
        .is_err()
    );
    exchange(&boot, &core, a, (10, 100), deadline);
    exchange(&boot, &core, b, (20, 200), deadline);
}
