use std::io::ErrorKind;
use std::time::{Duration, Instant};

use super::fixtures::{TTL, client, core, data, encode, handshake};
use super::{admit, establish, route};
use crate::runtime::server::ClientApproval;
use crate::runtime::server_queue::{Destination, PayloadQueue};
use crate::session::delivery::Target;
use crate::transport::{Limits, Receive, Transmit};

fn queue() -> PayloadQueue {
    PayloadQueue::new(Limits {
        slots: 2,
        max_payload: 1500,
        max_age: Duration::from_secs(1),
    })
    .unwrap()
}

#[test]
fn queued_output_cannot_follow_a_moved_peer_or_cross_into_another_session() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let b = route(1, 1, "127.0.0.1:101");
    let first = admit(&mut server, 10, a, now);
    let second = admit(&mut server, 20, b, now);
    establish(&mut server, first, 0, 10, 100, now);
    establish(&mut server, second, 1, 20, 200, now);
    let mut queue = queue();
    let mut expected = Vec::new();
    for (ticket, receiver) in [(first, 10), (second, 20)] {
        let mut output = [0; 1500];
        let native = data(receiver, 1);
        let plan = server
            .prepare_delivery(&native, Target::Session(ticket), &mut output, 1500, now)
            .unwrap();
        expected.push(server.resolve_delivery(&plan, now).unwrap().1.to_vec());
        assert_eq!(
            queue.enqueue_delivery(&server, &plan, now),
            Receive::Queued(48)
        );
    }
    assert_eq!(queue.pending(), (2, 96));
    assert_eq!(
        queue.transmit(&server, now, |destination, wire| {
            assert!(destination == Destination::Client(a));
            assert_eq!(wire, expected[0]);
            Err(ErrorKind::WouldBlock.into())
        }),
        Transmit::Deferred(ErrorKind::WouldBlock)
    );

    let moved = route(0, 0, "[::1]:303");
    let wire = encode(&client(0, 0), &data(100, 2));
    let binding = server.capture_ingress(first, now).unwrap();
    let mut output = [0; 1500];
    let plan = server
        .receive(moved, &wire, &mut output, now, |_, _| {
            Some(ClientApproval::Transport(binding))
        })
        .unwrap();
    assert!(server.resolve_ingress(&plan, now) == Some(moved));
    assert_eq!(
        queue.transmit(&server, now, |_, _| panic!("stale delivery")),
        Transmit::Failed(ErrorKind::PermissionDenied)
    );
    assert_eq!(queue.pending(), (1, 48));
    assert_eq!(
        queue.transmit(&server, now, |destination, wire| {
            assert!(destination == Destination::Client(b));
            assert_eq!(wire, expected[1]);
            Ok(wire.len())
        }),
        Transmit::Sent(48)
    );
    assert_eq!(queue.pending(), (0, 0));
}

#[test]
fn ingress_retry_preserves_bytes_and_checks_original_deadline() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let ticket = admit(&mut server, 10, a, now);
    establish(&mut server, ticket, 0, 10, 100, now);
    let binding = server.capture_ingress(ticket, now).unwrap();
    let native = data(100, 1);
    let wire = encode(&client(0, 0), &native);
    let mut output = [0; 1500];
    let plan = server
        .receive(a, &wire, &mut output, now, |_, _| {
            Some(ClientApproval::Transport(binding))
        })
        .unwrap();
    let mut queue = queue();
    let later = now + Duration::from_millis(750);
    assert_eq!(
        queue.enqueue_ingress(&server, &plan, later),
        Receive::Queued(48)
    );
    assert_eq!(
        queue.transmit(&server, later, |destination, bytes| {
            assert!(destination == Destination::Native(a));
            assert_eq!(bytes, native.as_slice());
            Err(ErrorKind::Interrupted.into())
        }),
        Transmit::Deferred(ErrorKind::Interrupted)
    );
    assert_eq!(
        queue.transmit(&server, now + Duration::from_secs(1), |_, _| {
            panic!("queue lifetime starts at admission, not delayed enqueue")
        }),
        Transmit::Expired(48)
    );
    assert_eq!(queue.pending(), (0, 0));
    assert_eq!(
        queue.enqueue_ingress(&server, &plan, now + TTL),
        Receive::Failed(ErrorKind::PermissionDenied)
    );
}

#[test]
fn handshake_plans_and_foreign_table_tokens_are_never_queued() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let mut queue = queue();
    let native = handshake(1, 10, 0, 1);
    let wire = encode(&client(0, 0), &native);
    let mut output = [0; 1500];
    let plan = server
        .receive(a, &wire, &mut output, now, |_, _| {
            Some(ClientApproval::Initiation)
        })
        .unwrap();
    assert_eq!(
        queue.enqueue_ingress(&server, &plan, now),
        Receive::Failed(ErrorKind::InvalidInput)
    );
    let ticket = plan.ticket();
    let native = handshake(2, 100, 10, 2);
    let prepared = server
        .prepare_delivery(&native, Target::Session(ticket), &mut output, 1500, now)
        .unwrap();
    assert_eq!(
        queue.enqueue_delivery(&server, &prepared, now),
        Receive::Failed(ErrorKind::InvalidInput)
    );
    let native = data(10, 1);
    let prepared = server
        .prepare_delivery(&native, Target::Session(ticket), &mut output, 1500, now)
        .unwrap();
    let mut restarted = core();
    let replacement = admit(&mut restarted, 10, a, now);
    establish(&mut restarted, replacement, 0, 10, 100, now);
    assert_eq!(
        queue.enqueue_delivery(&restarted, &prepared, now),
        Receive::Failed(ErrorKind::PermissionDenied)
    );
    assert_eq!(
        queue.enqueue_delivery(&server, &prepared, now),
        Receive::Queued(48)
    );
    assert_eq!(
        queue.transmit(&restarted, now, |_, _| panic!("foreign table")),
        Transmit::Failed(ErrorKind::PermissionDenied)
    );
    assert_eq!(queue.pending(), (0, 0));
}
