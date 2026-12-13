use std::cell::Cell;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

use super::super::driver::{ControlPolicy, Turn};
use super::super::ports::PortPolicy;
use super::super::{Activity, Candidates, Decision, RemoteEpoch, RouteChoice, SocketAddr};
use super::lab::{Lab, packet, read};
use crate::config::endpoint::{PortRange, RemoteEndpoint};
use crate::transport::Endpoint;

struct Samples;

impl ControlPolicy for Samples {
    fn choose_dns(&self, _: Candidates) -> Option<RouteChoice> {
        None
    }

    fn approve_dns(&self, _: SocketAddr, _: &[u8]) -> bool {
        false
    }

    fn activity(&self, _: Instant, current: &RemoteEpoch) -> Option<(RemoteEpoch, Activity)> {
        Some((
            current.clone(),
            Activity {
                initiation: true,
                ..Activity::default()
            },
        ))
    }

    fn choose_recovery(&self, _: Decision) -> Option<Endpoint> {
        panic!("context-aware recovery must not use the legacy selector")
    }
}

fn first_then_second() -> Option<[u64; 2]> {
    Some([0, 1])
}

fn absent_entropy() -> Option<[u64; 2]> {
    None
}

fn authorized(_: Decision, current: SocketAddr, port: u16) -> Option<Endpoint> {
    Some(Endpoint {
        bind: SocketAddr::new(current.ip(), 0),
        peer: SocketAddr::new(current.ip(), port),
    })
}

#[test]
fn continuous_driver_uses_actual_peer_port_and_weighted_redraw() {
    let mut lab = Lab::new();
    let old = lab.old.local_addr().unwrap();
    let backup = UdpSocket::bind((old.ip(), 0)).unwrap();
    backup
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let next = backup.local_addr().unwrap();
    let remote =
        RemoteEndpoint::parse(&format!("{}:{},{}", old.ip(), old.port(), next.port())).unwrap();
    let seen = Cell::new(None);
    let policy = PortPolicy::new(
        &remote,
        &Samples,
        |decision, current, port| {
            seen.set(Some((decision, current, port)));
            authorized(decision, current, port)
        },
        first_then_second,
    )
    .unwrap();
    assert!(policy.multiple_ports());
    let mut turn = Turn::new(&lab.service);
    let now = lab.now + Duration::from_secs(5);
    turn.step(&mut lab.service, now, &policy).unwrap();
    assert_eq!(seen.get(), Some((Decision::Reconnect, old, next.port())));
    assert_eq!(turn.counts().recovery_handoffs, 1);
    let (front, back) = lab.service.adapter().addresses().unwrap();
    assert_eq!(front, lab.front);
    assert_ne!(back, lab.back);
    lab.client.send_to(&packet(4, 21, 48), front).unwrap();
    turn.step(&mut lab.service, now, &policy).unwrap();
    assert_eq!(read(&backup), (packet(104, 21, 48), back));
    assert_eq!(lab.usage(), 2);
}

#[test]
fn invalid_authorization_and_entropy_failure_decline_without_fallback() {
    let remote = RemoteEndpoint::parse("127.0.0.1:8000,8001").unwrap();
    let current = "127.0.0.1:8000".parse().unwrap();
    let wrong = PortPolicy::new(
        &remote,
        &Samples,
        |decision, current, _port| authorized(decision, current, 8002),
        first_then_second,
    )
    .unwrap();
    assert!(
        wrong
            .choose_recovery_from(Decision::Reconnect, current)
            .is_none()
    );
    let wrong_ip = PortPolicy::new(
        &remote,
        &Samples,
        |_, _, port| {
            Some(Endpoint {
                bind: "127.0.0.1:0".parse().unwrap(),
                peer: SocketAddr::from(([127, 0, 0, 2], port)),
            })
        },
        first_then_second,
    )
    .unwrap();
    assert!(
        wrong_ip
            .choose_recovery_from(Decision::Reconnect, current)
            .is_none()
    );
    let no_entropy = PortPolicy::new(
        &remote,
        &Samples,
        |_, _, _| panic!("no draw"),
        absent_entropy,
    )
    .unwrap();
    assert!(
        no_entropy
            .choose_recovery_from(Decision::Reconnect, current)
            .is_none()
    );
}

#[test]
fn family_reset_is_forwarded_and_single_port_needs_no_entropy() {
    let remote = RemoteEndpoint::parse("example.test:8000").unwrap();
    let current = "127.0.0.1:8000".parse().unwrap();
    let reset = Decision::RetryPort { reset_family: true };
    let policy = PortPolicy::new(
        &remote,
        &Samples,
        |decision, actual, port| {
            assert_eq!(decision, reset);
            assert_eq!(actual, current);
            Some(Endpoint {
                bind: "[::1]:0".parse().unwrap(),
                peer: SocketAddr::new("::1".parse().unwrap(), port),
            })
        },
        absent_entropy,
    )
    .unwrap();
    assert!(!policy.multiple_ports());
    let next = policy.choose_recovery_from(reset, current).unwrap();
    assert_eq!(next.peer, "[::1]:8000".parse().unwrap());
    assert!(
        policy
            .choose_recovery_from(Decision::Hold, current)
            .is_none()
    );
    assert!(
        policy
            .choose_recovery_from(Decision::Reconnect, "127.0.0.1:8001".parse().unwrap())
            .is_none()
    );
}

#[test]
fn malformed_portsets_are_rejected_before_use() {
    let mut remote = RemoteEndpoint::parse("127.0.0.1:8000").unwrap();
    for ranges in [
        vec![],
        vec![PortRange { low: 0, high: 1 }],
        vec![PortRange { low: 2, high: 1 }],
        vec![PortRange { low: 1, high: 1 }; 33],
    ] {
        remote.ports = ranges;
        assert!(PortPolicy::new(&remote, &Samples, authorized, absent_entropy).is_none());
    }
}
