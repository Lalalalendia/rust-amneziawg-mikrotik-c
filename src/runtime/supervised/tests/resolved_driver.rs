use std::cell::Cell;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::super::driver::{ControlPolicy, Turn};
use super::super::ports::PortPolicy;
use super::super::{Activity, Candidates, Decision, RemoteEpoch, RouteChoice, SocketAddr};
use super::lab::{Lab, endpoint, packet, read};
use crate::config::endpoint::RemoteEndpoint;
use crate::dns::{LookupError, Resolver};
use crate::transport::Endpoint;

#[derive(Default)]
struct Policy {
    reply: Cell<bool>,
    selections: Cell<u32>,
}

impl ControlPolicy for Policy {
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
                initiation: !self.reply.get(),
                remote_replied: self.reply.get(),
                ..Activity::default()
            },
        ))
    }

    fn choose_recovery(&self, _: Decision) -> Option<Endpoint> {
        panic!("direct recovery not permitted")
    }

    fn choose_resolved_recovery(&self, decision: Decision, answer: Candidates) -> Option<Endpoint> {
        assert_eq!(decision, Decision::Reconnect);
        self.selections.set(self.selections.get() + 1);
        let peer = answer.v4?;
        Some(Endpoint {
            bind: SocketAddr::new(peer.ip(), 0),
            peer,
        })
    }
}

fn no_draw() -> Option<[u64; 2]> {
    panic!("single configured port requires no entropy")
}

fn no_direct(_: Decision, _: SocketAddr, _: u16) -> Option<Endpoint> {
    panic!("direct authorizer must not run")
}

fn remote(lab: &Lab) -> RemoteEndpoint {
    RemoteEndpoint::parse(&format!(
        "change.example:{}",
        lab.old.local_addr().unwrap().port()
    ))
    .unwrap()
}

#[test]
fn continuous_turn_resolves_and_hands_off_without_direct_selector() {
    let mut lab = Lab::new();
    let config = remote(&lab);
    let base = Policy::default();
    let policy = PortPolicy::new(&config, &base, no_direct, no_draw)
        .unwrap()
        .with_dns_recovery()
        .unwrap();
    let mut turn = Turn::new(&lab.service);
    let now = lab.now + Duration::from_secs(5);
    let limit = Instant::now() + Duration::from_secs(3);
    while turn.counts().recovery_handoffs == 0 {
        turn.step(&mut lab.service, now, &policy).unwrap();
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
    assert_eq!(base.selections.get(), 1);
    assert_eq!(turn.counts().recovery_handoffs, 1);
    assert_eq!(turn.counts().recovery_lookup_failures, 0);
    let (front, back) = lab.service.adapter().addresses().unwrap();
    assert_eq!(front, lab.front);
    assert_ne!(back, lab.back);
    lab.client.send_to(&packet(4, 21, 48), front).unwrap();
    turn.step(&mut lab.service, now, &policy).unwrap();
    assert_eq!(read(&lab.v4), (packet(104, 21, 48), back));
    assert_eq!(lab.usage(), 2);
}

#[test]
fn old_route_reply_cancels_pending_lookup_in_continuous_turn() {
    let mut lab = Lab::new();
    let next = endpoint(&lab.v4);
    let (release, gate) = mpsc::sync_channel(1);
    let worker = Resolver::with_lookup(move |query| {
        gate.recv_timeout(Duration::from_secs(3))
            .map_err(|_| LookupError::System)?;
        query.select([next.peer])
    })
    .unwrap();
    lab.service
        .refresh
        .as_mut()
        .unwrap()
        .use_test_resolver(worker);
    let config = remote(&lab);
    let base = Policy::default();
    let policy = PortPolicy::new(&config, &base, no_direct, no_draw)
        .unwrap()
        .with_dns_recovery()
        .unwrap();
    let original = lab.service.adapter().addresses().unwrap();
    let mut turn = Turn::new(&lab.service);
    let now = lab.now + Duration::from_secs(5);
    turn.step(&mut lab.service, now, &policy).unwrap();
    lab.client
        .send_to(&packet(4, 21, 48), lab.front)
        .unwrap();
    turn.step(&mut lab.service, now, &policy).unwrap();
    assert_eq!(read(&lab.old), (packet(104, 21, 48), lab.back));

    base.reply.set(true);
    release.send(()).unwrap();
    let later = now + Duration::from_secs(5);
    for _ in 0..10 {
        turn.step(&mut lab.service, later, &policy).unwrap();
    }
    assert_eq!(base.selections.get(), 0);
    assert_eq!(turn.counts().recovery_handoffs, 0);
    assert_eq!(lab.service.adapter().addresses().unwrap(), original);
    assert_eq!(lab.usage(), 2);
}

#[test]
fn failed_lookup_is_counted_once_and_never_uses_direct_fallback() {
    let mut lab = Lab::new();
    let worker = Resolver::with_lookup(|_| Err(LookupError::System)).unwrap();
    lab.service
        .refresh
        .as_mut()
        .unwrap()
        .use_test_resolver(worker);
    let config = remote(&lab);
    let base = Policy::default();
    let policy = PortPolicy::new(&config, &base, no_direct, no_draw)
        .unwrap()
        .with_dns_recovery()
        .unwrap();
    let original = lab.service.adapter().addresses().unwrap();
    let mut turn = Turn::new(&lab.service);
    let now = lab.now + Duration::from_secs(5);
    let limit = Instant::now() + Duration::from_secs(3);
    while turn.counts().recovery_lookup_failures == 0 {
        turn.step(&mut lab.service, now, &policy).unwrap();
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
    for _ in 0..10 {
        turn.step(&mut lab.service, now, &policy).unwrap();
    }
    assert_eq!(turn.counts().recovery_lookup_failures, 1);
    assert_eq!(turn.counts().recovery_handoffs, 0);
    assert_eq!(base.selections.get(), 0);
    assert_eq!(lab.service.adapter().addresses().unwrap(), original);
    assert_eq!(lab.usage(), 2);
}

#[test]
fn literal_host_cannot_enable_resolver_mode() {
    let config = RemoteEndpoint::parse("127.0.0.1:8000").unwrap();
    let base = Policy::default();
    assert!(
        PortPolicy::new(&config, &base, no_direct, no_draw)
            .unwrap()
            .with_dns_recovery()
            .is_none()
    );
}
