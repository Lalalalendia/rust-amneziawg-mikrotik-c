use std::time::{Duration, Instant};

use awg_proxy_rust::session::ingress::Target;
use awg_proxy_rust::session::{Route, SessionError, Sessions, Ticket};

use super::{TTL, message, native, route};

fn transport(receiver: u32, counter: u64) -> Vec<u8> {
    let mut bytes = native(4, 0, receiver);
    bytes[8..16].copy_from_slice(&counter.to_le_bytes());
    bytes
}

fn established(table: &mut Sessions, route: Route, now: Instant) -> Ticket {
    let ticket = table.admit(10, route, now).unwrap();
    table.bind_server(ticket, 100, now).unwrap();
    ticket
}

#[test]
fn initiation_selects_approved_peer_and_profile_without_inheriting_live_binding() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = Route {
        profile: 2,
        ..route(1, "127.0.0.1:101")
    };
    let init = native(1, 10, 0);
    let planned = table
        .plan_approved_ingress(message(&init), Target::Initiation(a), now)
        .unwrap();
    let ticket = planned.ticket();
    assert_eq!(planned.native(), init.as_slice());
    assert!(table.resolve_ingress(&planned, now) == Some(a));
    assert!(table.capture_ingress(ticket, now).is_none());
    table.bind_server(ticket, 100, now).unwrap();
    assert!(table.resolve_ingress(&planned, now).is_none());
    assert_eq!(
        table
            .plan_approved_ingress(message(&init), Target::Initiation(a), now)
            .err(),
        Some(SessionError::Stale)
    );
    let zero = native(1, 0, 0);
    assert_eq!(
        table
            .plan_approved_ingress(message(&zero), Target::Initiation(a), now)
            .err(),
        Some(SessionError::Invalid)
    );
    let response = native(2, 20, 100);
    assert_eq!(
        table
            .plan_approved_ingress(message(&response), Target::Initiation(a), now)
            .err(),
        Some(SessionError::Invalid)
    );
    assert!(table.resolve(ticket, now) == Some(a));
}

#[test]
fn same_route_reordering_does_not_refresh_expiry_or_change_high_water() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:101");
    let ticket = established(&mut table, a, now);
    let binding = table.capture_ingress(ticket, now).unwrap();
    let target = Target::Transport { binding, source: a };
    let first = transport(100, 8);
    let planned = table
        .plan_approved_ingress(message(&first), target, now)
        .unwrap();
    assert!(table.resolve_ingress(&planned, now) == Some(a));

    let later = now + Duration::from_secs(30);
    let late = transport(100, 7);
    let reordered = table
        .plan_approved_ingress(message(&late), target, later)
        .unwrap();
    assert!(table.resolve_ingress(&reordered, later) == Some(a));
    let leap = transport(100, u64::MAX);
    assert!(
        table
            .plan_approved_ingress(message(&leap), target, later)
            .is_ok()
    );
    assert!(table.resolve_ingress(&reordered, now + TTL).is_none());
    assert!(table.capture_ingress(ticket, now + TTL).is_none());
    assert_eq!(table.expire(now + TTL), 1);
}

#[test]
fn approved_move_retires_old_peer_generation_but_not_colocated_peer() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:101");
    let b = Route { peer: 2, ..a };
    let old = established(&mut table, a, now);
    let latest = table.admit(11, a, now).unwrap();
    table.bind_server(latest, 101, now).unwrap();
    let other = table.admit(20, b, now).unwrap();
    table.bind_server(other, 200, now).unwrap();
    let previous = table.capture_ingress(old, now).unwrap();
    let binding = table.capture_ingress(latest, now).unwrap();
    let moved = Route {
        address: "[::1]:202".parse().unwrap(),
        ..a
    };
    let target = Target::Transport {
        binding,
        source: moved,
    };
    let data = transport(101, 9);
    let initial = table
        .plan_approved_ingress(
            message(&data),
            Target::Transport { binding, source: a },
            now,
        )
        .unwrap();
    let stale = transport(100, 10);
    assert_eq!(
        table
            .plan_approved_ingress(
                message(&stale),
                Target::Transport {
                    binding: previous,
                    source: moved,
                },
                now,
            )
            .err(),
        Some(SessionError::Stale)
    );
    assert_eq!(
        table
            .plan_approved_ingress(message(&data), target, now)
            .err(),
        Some(SessionError::Counter)
    );
    let fresh = transport(101, 10);
    let plan = table
        .plan_approved_ingress(message(&fresh), target, now)
        .unwrap();
    assert!(table.resolve_ingress(&initial, now).is_none());
    assert!(table.resolve_ingress(&plan, now) == Some(moved));
    assert!(table.resolve(other, now) == Some(b));
    assert!(table.capture_ingress(old, now).is_none());
    assert!(table.capture_ingress(latest, now).is_none());
    assert!(table.capture_ingress(plan.ticket(), now).is_some());
}

#[test]
fn invalid_receiver_peer_and_profile_do_not_change_route() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:101");
    let ticket = established(&mut table, a, now);
    let binding = table.capture_ingress(ticket, now).unwrap();
    let data = transport(100, 1);
    let wrong = transport(101, 1);
    for source in [Route { peer: 2, ..a }, Route { profile: 1, ..a }] {
        assert_eq!(
            table
                .plan_approved_ingress(
                    message(&data),
                    Target::Transport { binding, source },
                    now,
                )
                .err(),
            Some(SessionError::Ownership)
        );
    }
    assert_eq!(
        table
            .plan_approved_ingress(
                message(&wrong),
                Target::Transport { binding, source: a },
                now,
            )
            .err(),
        Some(SessionError::Ownership)
    );
    assert!(table.resolve(ticket, now) == Some(a));
    let plan = table
        .plan_approved_ingress(
            message(&data),
            Target::Transport { binding, source: a },
            now,
        )
        .unwrap();
    assert!(table.resolve_ingress(&plan, now) == Some(a));
}

#[test]
fn ingress_token_does_not_survive_reverse_binding_aba_or_restart() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let mut other = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:101");
    let ticket = established(&mut table, a, now);
    established(&mut other, a, now);
    let binding = table.capture_ingress(ticket, now).unwrap();
    let data = transport(100, 1);
    let target = Target::Transport { binding, source: a };
    let plan = table
        .plan_approved_ingress(message(&data), target, now)
        .unwrap();
    assert!(other.resolve_ingress(&plan, now).is_none());
    assert_eq!(
        other
            .plan_approved_ingress(message(&data), target, now)
            .err(),
        Some(SessionError::Stale)
    );
    table.bind_server(ticket, 101, now).unwrap();
    table.bind_server(ticket, 100, now).unwrap();
    assert!(table.resolve_ingress(&plan, now).is_none());
    assert_eq!(
        table
            .plan_approved_ingress(message(&data), target, now)
            .err(),
        Some(SessionError::Stale)
    );
    assert!(table.capture_ingress(ticket, now).is_some());
}

#[test]
fn expired_or_replaced_initiation_never_acquires_a_new_ticket_at_send_time() {
    let now = Instant::now();
    let mut table = Sessions::new(TTL).unwrap();
    let a = route(1, "127.0.0.1:101");
    let b = route(2, "127.0.0.1:202");
    let init = native(1, 10, 0);
    let plan = table
        .plan_approved_ingress(message(&init), Target::Initiation(a), now)
        .unwrap();
    let later = now + TTL;
    let replacement = table
        .plan_approved_ingress(message(&init), Target::Initiation(b), later)
        .unwrap();
    assert!(table.resolve_ingress(&plan, later).is_none());
    assert!(table.resolve_ingress(&replacement, later) == Some(b));
    assert!(table.resolve_ingress(&replacement, now).is_none());
}
