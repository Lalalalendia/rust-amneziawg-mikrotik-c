#[path = "session_routing/ingress.rs"]
mod ingress;

use awg_proxy_rust::protocol::native::NativeMessage;
use awg_proxy_rust::session::delivery::Target;
use awg_proxy_rust::session::{Route, SessionError, Sessions};
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(60);

fn route(peer: u8, address: &str) -> Route {
    Route {
        peer,
        profile: 0,
        address: address.parse().unwrap(),
    }
}

#[test]
fn four_probes_wrap_without_stealing_a_live_binding() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "192.0.2.1:101");
    let b = route(2, "[2001:db8::1]:101");
    let mut tickets = Vec::new();
    for i in 0..4 {
        tickets.push(table.admit(4095 + i * 4096, a, now).unwrap());
    }
    assert_eq!(
        table.admit(4095 + 4 * 4096, b, now).err(),
        Some(SessionError::Capacity)
    );
    assert_eq!(
        table.admit(4095, b, now).err(),
        Some(SessionError::Ownership)
    );
    for ticket in &tickets {
        assert!(table.resolve(*ticket, now) == Some(a));
    }
    let replacement = table.admit(4095, b, now + TTL).unwrap();
    assert!(table.resolve(replacement, now + TTL) == Some(b));
    for ticket in &tickets {
        assert!(table.resolve(*ticket, now + TTL).is_none());
    }
    assert_eq!(table.expire(now + TTL), 3);
    assert_eq!(table.expire(now + TTL), 0);
}

#[test]
fn a_hole_before_a_live_collision_does_not_duplicate_the_index() {
    let now = Instant::now();
    let later = now + Duration::from_secs(1);
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "192.0.2.1:101");
    let b = route(2, "192.0.2.1:102");
    table.admit(0, a, now).unwrap();
    let old = table.admit(4096, b, later).unwrap();
    table.bind_server(old, 92, later).unwrap();
    let current = table.admit(4096, b, now + TTL).unwrap();
    assert!(table.resolve(old, now + TTL).is_none());
    assert!(table.lookup(4096, now + TTL) == Some(current));
    assert!(!table.observe(2, 92, b.address, 0, now + TTL).unwrap());
    assert_eq!(table.expire(later + TTL), 1);
}

#[test]
fn peer_move_drops_stale_rekeys_and_preserves_a_colocated_peer() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(5, "192.0.2.1:111");
    let b = Route { peer: 6, ..a };
    let moved = route(5, "[2001:db8::1]:555");
    let first = table.admit(50, a, now).unwrap();
    let second = table.admit(51, a, now).unwrap();
    let other = table.admit(60, b, now).unwrap();
    table.bind_server(first, 100, now).unwrap();
    table.bind_server(second, 101, now).unwrap();
    assert!(table.by_peer(5, now) == Some(second));
    assert_eq!(
        table.observe(5, 100, moved.address, 3, now),
        Err(SessionError::Stale)
    );
    assert_eq!(
        table.observe(6, 101, moved.address, 3, now),
        Err(SessionError::Ownership)
    );
    assert!(table.observe(5, 101, moved.address, 3, now).unwrap());
    assert!(table.resolve(first, now).is_none());
    assert!(table.resolve(second, now).is_none());
    assert!(table.resolve(other, now) == Some(b));
    let ticket = table.lookup(51, now).unwrap();
    assert!(table.resolve(ticket, now) == Some(moved));
    assert_eq!(
        table.observe(5, 100, a.address, 9, now),
        Err(SessionError::Stale)
    );
    assert_eq!(
        table.observe(5, 101, a.address, 3, now),
        Err(SessionError::Counter)
    );
    assert_eq!(
        table.observe(5, 101, a.address, 4 + (1 << 24) + 1, now),
        Err(SessionError::Counter)
    );
    assert!(table.resolve(ticket, now) == Some(moved));
}

#[test]
fn reverse_collision_and_index_reuse_never_redirect_the_old_ticket() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:1");
    let b = route(2, "127.0.0.1:2");
    let old = table.admit(10, a, now).unwrap();
    let new = table.admit(20, b, now).unwrap();
    table.bind_server(old, 123, now).unwrap();
    assert_eq!(
        table.bind_server(new, 4219, now),
        Err(SessionError::Capacity)
    );
    assert_eq!(
        table.observe(2, 4219, b.address, 1, now),
        Err(SessionError::Stale)
    );
    table.bind_server(old, 124, now).unwrap();
    table.bind_server(new, 4219, now).unwrap();
    assert_eq!(
        table.observe(1, 123, a.address, 1, now),
        Err(SessionError::Stale)
    );
    assert!(!table.observe(2, 4219, b.address, u64::MAX, now).unwrap());
    assert_eq!(
        table.observe(2, 4219, a.address, 0, now),
        Err(SessionError::Counter)
    );
    assert_eq!(table.expire(now + TTL), 2);
    assert_eq!(
        table.observe(2, 4219, b.address, 1, now + TTL),
        Err(SessionError::Stale)
    );
}

#[test]
fn a_ticket_does_not_cross_tables_and_expiry_is_checked_without_sweeping() {
    let now = Instant::now();
    let mut first = Sessions::new(TTL).unwrap();
    let mut second = Sessions::new(TTL).unwrap();
    let a = route(1, "192.0.2.1:123");
    let b = route(2, "192.0.2.2:234");
    let ticket = first.admit(1, a, now).unwrap();
    second.admit(1, b, now).unwrap();
    assert!(second.resolve(ticket, now).is_none());
    assert_eq!(second.bind_server(ticket, 5, now), Err(SessionError::Stale));
    assert!(first.resolve(ticket, now + TTL).is_none());
    assert!(first.lookup(1, now + TTL).is_none());
    assert!(first.by_peer(1, now + TTL).is_none());
    assert!(Sessions::new(Duration::ZERO).is_err());
    assert_eq!(
        second.admit(3, Route { profile: 4, ..a }, now).err(),
        Some(SessionError::Invalid)
    );
}

fn native(kind: u32, sender: u32, receiver: u32) -> Vec<u8> {
    let length = match kind {
        1 => 148,
        2 => 92,
        3 => 64,
        4 => 32,
        _ => panic!("test message type"),
    };
    let mut bytes = vec![0; length];
    bytes[..4].copy_from_slice(&kind.to_le_bytes());
    if kind <= 2 {
        bytes[4..8].copy_from_slice(&sender.to_le_bytes());
        if kind == 2 {
            bytes[8..12].copy_from_slice(&receiver.to_le_bytes());
        }
    } else {
        bytes[4..8].copy_from_slice(&receiver.to_le_bytes());
    }
    bytes
}

fn message(bytes: &[u8]) -> NativeMessage<'_> {
    NativeMessage::parse(bytes, 1500).unwrap()
}

#[test]
fn approved_delivery_uses_exact_ticket_and_response_binding() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:101");
    let b = Route { peer: 2, ..a };
    let first = table.admit(10, a, now).unwrap();
    let second = table.admit(20, b, now).unwrap();
    let response = native(2, 100, 10);
    let data = native(4, 0, 10);
    let cookie = native(3, 0, 10);
    assert_eq!(
        table
            .plan_approved_delivery(message(&response), Target::Session(second), now)
            .err(),
        Some(SessionError::Ownership)
    );
    assert_eq!(
        table
            .plan_approved_delivery(message(&data), Target::Session(first), now)
            .err(),
        Some(SessionError::Stale)
    );
    let early = table
        .plan_approved_delivery(message(&cookie), Target::Session(first), now)
        .unwrap();
    assert!(table.resolve_delivery(&early, now) == Some(a));

    let planned = table
        .plan_approved_delivery(message(&response), Target::Session(first), now)
        .unwrap();
    assert_eq!(planned.native(), response.as_slice());
    assert!(table.resolve_delivery(&planned, now) == Some(a));
    assert!(table.resolve_delivery(&early, now).is_none());
    let payload = table
        .plan_approved_delivery(message(&data), Target::Session(first), now)
        .unwrap();
    assert!(table.resolve_delivery(&payload, now) == Some(a));
    assert_eq!(
        table.observe(2, 100, b.address, 1, now),
        Err(SessionError::Ownership)
    );
}

#[test]
fn approved_response_cannot_rebind_an_existing_or_conflicting_index() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:1");
    let b = route(2, "127.0.0.1:2");
    let first = table.admit(10, a, now).unwrap();
    let second = table.admit(20, b, now).unwrap();
    let original = native(2, 100, 10);
    let conflicting = native(2, 4196, 20);
    let rebind = native(2, 101, 10);
    let plan = table
        .plan_approved_delivery(message(&original), Target::Session(first), now)
        .unwrap();
    assert_eq!(
        table
            .plan_approved_delivery(message(&conflicting), Target::Session(second), now)
            .err(),
        Some(SessionError::Capacity)
    );
    assert_eq!(
        table
            .plan_approved_delivery(message(&rebind), Target::Session(first), now)
            .err(),
        Some(SessionError::Ownership)
    );
    assert!(table.resolve_delivery(&plan, now) == Some(a));
    assert!(!table.observe(1, 100, a.address, 0, now).unwrap());
    assert_eq!(
        table.observe(2, 4196, b.address, 0, now),
        Err(SessionError::Stale)
    );
}

#[test]
fn server_initiation_requires_explicit_peer_and_latest_live_binding() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:1");
    let b = route(2, "127.0.0.1:2");
    let first = table.admit(10, a, now).unwrap();
    table.admit(20, b, now).unwrap();
    let init = native(1, 100, 0);
    assert_eq!(
        table
            .plan_approved_delivery(message(&init), Target::Session(first), now)
            .err(),
        Some(SessionError::Invalid)
    );
    assert_eq!(
        table
            .plan_approved_delivery(message(&init), Target::Initiate(3), now)
            .err(),
        Some(SessionError::Stale)
    );
    let plan = table
        .plan_approved_delivery(message(&init), Target::Initiate(1), now)
        .unwrap();
    assert!(table.resolve_delivery(&plan, now) == Some(a));
    let later = now + Duration::from_secs(1);
    table.admit(11, a, later).unwrap();
    assert!(table.resolve_delivery(&plan, later).is_none());
    let other = table
        .plan_approved_delivery(message(&init), Target::Initiate(2), later)
        .unwrap();
    assert!(table.resolve_delivery(&other, later) == Some(b));
}

#[test]
fn approved_delivery_rechecks_epoch_binding_and_deadline() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let mut foreign = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:1");
    let moved = route(1, "[::1]:2");
    let old = table.admit(10, a, now).unwrap();
    foreign.admit(10, a, now).unwrap();
    let data = native(4, 0, 10);
    table.bind_server(old, 100, now).unwrap();
    let plan = table
        .plan_approved_delivery(message(&data), Target::Session(old), now)
        .unwrap();
    assert!(foreign.resolve_delivery(&plan, now).is_none());
    assert!(table.resolve_delivery(&plan, now + TTL).is_none());
    table.bind_server(old, 101, now).unwrap();
    assert!(table.resolve_delivery(&plan, now).is_none());
    table.bind_server(old, 100, now).unwrap();
    assert!(table.resolve_delivery(&plan, now).is_none());
    table.bind_server(old, 101, now).unwrap();
    let fresh = table
        .plan_approved_delivery(message(&data), Target::Session(old), now)
        .unwrap();
    assert!(table.observe(1, 101, moved.address, 1, now).unwrap());
    assert!(table.resolve_delivery(&fresh, now).is_none());
    let current = table.lookup(10, now).unwrap();
    let plan = table
        .plan_approved_delivery(message(&data), Target::Session(current), now)
        .unwrap();
    assert!(table.resolve_delivery(&plan, now) == Some(moved));
    table.admit(10, a, now + TTL).unwrap();
    assert!(table.resolve_delivery(&plan, now + TTL).is_none());
}
