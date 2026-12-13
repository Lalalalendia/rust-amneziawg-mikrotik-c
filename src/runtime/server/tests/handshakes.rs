use std::time::{Duration, Instant};

use super::fixtures::{client, core, data, encode, handshake};
use super::{ClientApproval, ServerCore, ServerError, admit, establish, route};
use crate::session::delivery::Target;
use crate::session::{PendingToken, Route, SessionError};

fn arm(core: &mut ServerCore, source: Route, sender: u32, now: Instant) -> PendingToken {
    let native = handshake(1, sender, 0, source.peer + 2);
    let mut output = [0; 1500];
    let prepared = core
        .prepare_delivery(
            &native,
            Target::Initiate(source.peer),
            &mut output,
            1500,
            now,
        )
        .unwrap();
    assert!(core.resolve_delivery(&prepared, now).unwrap().0 == source);
    let token = core.confirm_initiation_sent(&prepared, now).unwrap();
    assert!(core.capture_pending(source.peer, sender, now) == Some(token));
    token
}

fn cookie(receiver: u32) -> [u8; 64] {
    let mut native = [0x5a; 64];
    native[..4].copy_from_slice(&3_u32.to_le_bytes());
    native[4..8].copy_from_slice(&receiver.to_le_bytes());
    native
}

#[test]
fn response_consumes_pending_and_establishes_new_reverse_binding() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let b = route(1, 1, "[::1]:202");
    let first = admit(&mut server, 10, a, now);
    let other = admit(&mut server, 20, b, now);
    establish(&mut server, first, 0, 10, 100, now);
    establish(&mut server, other, 1, 20, 200, now);

    let native = handshake(1, 500, 0, 2);
    let mut wire = [0; 1500];
    let prepared = server
        .prepare_delivery(&native, Target::Initiate(0), &mut wire, 1500, now)
        .unwrap();
    assert!(server.capture_pending(0, 500, now).is_none());
    let token = server.confirm_initiation_sent(&prepared, now).unwrap();
    let response = handshake(2, 11, 500, 1);
    let incoming = encode(&client(0, 0), &response);
    let mut output = [0; 1500];
    let admitted = server
        .receive(a, &incoming, &mut output, now, |_, _| {
            Some(ClientApproval::Handshake(token))
        })
        .unwrap();
    assert_eq!(admitted.native(), response.as_slice());
    assert!(server.resolve_ingress(&admitted, now) == Some(a));
    let ticket = admitted.ticket();
    assert!(server.capture_pending(0, 500, now).is_none());
    let binding = server.capture_ingress(ticket, now).unwrap();
    assert!(server.capture_ingress(first, now).is_some());
    assert!(server.capture_ingress(other, now).is_some());
    assert!(server.resolve_delivery(&prepared, now).is_none());

    let data = data(500, 1);
    let incoming = encode(&client(0, 0), &data);
    let admitted = server
        .receive(a, &incoming, &mut output, now, |_, _| {
            Some(ClientApproval::Transport(binding))
        })
        .unwrap();
    assert_eq!(admitted.native(), data.as_slice());
    assert!(server.resolve_ingress(&admitted, now) == Some(a));
    let incoming = encode(&client(0, 0), &response);
    assert_eq!(
        server
            .receive(a, &incoming, &mut output, now, |_, _| {
                Some(ClientApproval::Handshake(token))
            })
            .err(),
        Some(ServerError::Session(SessionError::Stale))
    );
}

#[test]
fn cookie_does_not_consume_or_extend_pending_and_expiry_rejects_late_reply() {
    let now = Instant::now();
    let mut server = core();
    let source = route(1, 1, "[::1]:202");
    admit(&mut server, 20, source, now);
    let token = arm(&mut server, source, 500, now);
    let native = handshake(1, 500, 0, 3);
    let mut wire = [0; 1500];
    let prepared = server
        .prepare_delivery(&native, Target::Initiate(1), &mut wire, 1500, now)
        .unwrap();
    let later = now + Duration::from_secs(10);
    assert!(server.confirm_initiation_sent(&prepared, later).unwrap() == token);
    let bytes = cookie(500);
    let incoming = encode(&client(1, 1), &bytes);
    let mut output = [0; 1500];
    let cookie_plan = server
        .receive(source, &incoming, &mut output, later, |_, _| {
            Some(ClientApproval::Handshake(token))
        })
        .unwrap();
    assert!(server.resolve_ingress(&cookie_plan, later) == Some(source));
    assert!(server.capture_pending(1, 500, later) == Some(token));
    let expired = now + Duration::from_secs(15);
    assert!(server.resolve_ingress(&cookie_plan, expired).is_none());
    assert!(server.capture_pending(1, 500, expired).is_none());
    let response = encode(&client(1, 1), &handshake(2, 21, 500, 1));
    assert_eq!(
        server
            .receive(source, &response, &mut output, expired, |_, _| {
                Some(ClientApproval::Handshake(token))
            })
            .err(),
        Some(ServerError::Session(SessionError::Stale))
    );
    assert_eq!(server.expire(expired), 0);
}

#[test]
fn wrong_peer_profile_receiver_and_existing_indices_preserve_pending() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let b = Route { peer: 1, ..a };
    admit(&mut server, 10, a, now);
    let other = admit(&mut server, 20, b, now);
    establish(&mut server, other, 1, 20, 200, now);
    let token = arm(&mut server, a, 500, now);
    let mut output = [0; 1500];
    for wrong in [
        b,
        Route { profile: 1, ..a },
        Route {
            address: "[::1]:101".parse().unwrap(),
            ..a
        },
    ] {
        let wire = encode(
            &client(wrong.peer, wrong.profile),
            &handshake(2, 11, 500, 1),
        );
        assert_eq!(
            server
                .receive(wrong, &wire, &mut output, now, |_, _| {
                    Some(ClientApproval::Handshake(token))
                })
                .err(),
            Some(ServerError::Session(SessionError::Ownership))
        );
    }
    for (sender, receiver) in [(11, 501), (20, 500)] {
        let wire = encode(&client(0, 0), &handshake(2, sender, receiver, 1));
        assert_eq!(
            server
                .receive(a, &wire, &mut output, now, |_, _| {
                    Some(ClientApproval::Handshake(token))
                })
                .err(),
            Some(ServerError::Session(SessionError::Ownership))
        );
    }
    assert!(server.capture_pending(0, 500, now) == Some(token));
    assert!(server.capture_ingress(other, now).is_some());

    let native = handshake(1, 500, 0, 3);
    let mut wire = [0; 1500];
    let prepared = server
        .prepare_delivery(&native, Target::Initiate(1), &mut wire, 1500, now)
        .unwrap();
    assert_eq!(
        server.confirm_initiation_sent(&prepared, now).err(),
        Some(ServerError::Session(SessionError::Capacity))
    );
    assert!(server.capture_pending(1, 500, now).is_none());
}

#[test]
fn superseded_and_restarted_pending_tokens_never_reacquire_a_route() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    admit(&mut server, 10, a, now);
    let old = arm(&mut server, a, 500, now);
    let middle = arm(&mut server, a, 501, now);
    let new = arm(&mut server, a, 500, now);
    assert!(old != new);
    assert!(middle != new);
    let wire = encode(&client(0, 0), &handshake(2, 11, 500, 1));
    let mut output = [0; 1500];
    assert_eq!(
        server
            .receive(a, &wire, &mut output, now, |_, _| {
                Some(ClientApproval::Handshake(old))
            })
            .err(),
        Some(ServerError::Session(SessionError::Stale))
    );
    let mut restarted = core();
    admit(&mut restarted, 10, a, now);
    arm(&mut restarted, a, 500, now);
    assert_eq!(
        restarted
            .receive(a, &wire, &mut output, now, |_, _| {
                Some(ClientApproval::Handshake(new))
            })
            .err(),
        Some(ServerError::Session(SessionError::Stale))
    );
    admit(&mut server, 12, a, now + Duration::from_secs(1));
    assert!(
        server
            .capture_pending(0, 500, now + Duration::from_secs(1))
            .is_none()
    );
}
