use std::cell::Cell;
use std::time::{Duration, Instant};

use super::super::ResolvedHandoff;
use super::super::driver::{ControlPolicy, Turn};
use super::super::ports::PortPolicy;
use super::lab::{Lab, empty, endpoint, packet, read};
use super::{Activity, Candidates, Decision, ReplaceError, RouteChoice, SocketAddr, StopReason};
use crate::config::endpoint::RemoteEndpoint;
use crate::runtime::fixed::RemoteEpoch;
use crate::transport::Endpoint;

struct Policy {
    route: RouteChoice,
    selections: Cell<u32>,
    expected_receiver: Cell<u32>,
    old_reply: Cell<bool>,
    allow: Cell<bool>,
}

impl Policy {
    fn new(lab: &Lab) -> Self {
        Self {
            route: lab.choice(),
            selections: Cell::new(0),
            expected_receiver: Cell::new(0),
            old_reply: Cell::new(false),
            allow: Cell::new(false),
        }
    }
}

impl ControlPolicy for Policy {
    fn choose_dns(&self, _: Candidates) -> Option<RouteChoice> {
        None
    }

    fn approve_dns(&self, _: SocketAddr, _: &[u8]) -> bool {
        panic!("profile trial must not use unchanged-codec approval")
    }

    fn approve_profile(&self, stage: u8, peer: SocketAddr, native: &[u8]) -> bool {
        assert_eq!(stage, 1);
        self.allow.get()
            && Some(peer) == self.route.alternate.map(|endpoint| endpoint.peer)
            && native == packet(3, self.expected_receiver.get(), 64)
    }

    fn activity(&self, _: Instant, current: &RemoteEpoch) -> Option<(RemoteEpoch, Activity)> {
        Some((
            current.clone(),
            Activity {
                initiation: !self.old_reply.get(),
                remote_replied: self.old_reply.get(),
                ..Activity::default()
            },
        ))
    }

    fn choose_recovery(&self, _: Decision) -> Option<Endpoint> {
        panic!("combined trial requires resolution")
    }

    fn choose_resolved_handoff(
        &self,
        decision: Decision,
        answer: Candidates,
    ) -> Option<ResolvedHandoff> {
        assert_eq!(decision, Decision::SwitchProfile(1));
        assert_eq!(answer.v4, Some(self.route.preferred.peer));
        assert_eq!(
            answer.v6,
            self.route.alternate.map(|endpoint| endpoint.peer)
        );
        assert!(!answer.current_present);
        self.selections.set(self.selections.get() + 1);
        Some(ResolvedHandoff::Verified(self.route))
    }
}

fn draws() -> Option<[u64; 2]> {
    // The ordered set lists the old port first. Redraw it exactly once.
    Some([0, 1])
}

fn no_direct(_: Decision, _: SocketAddr, _: u16) -> Option<Endpoint> {
    panic!("no direct downgrade")
}

fn remote(lab: &Lab) -> RemoteEndpoint {
    RemoteEndpoint::parse(&format!(
        "change.example:{},{}",
        lab.old.local_addr().unwrap().port(),
        lab.v4.local_addr().unwrap().port()
    ))
    .unwrap()
}

fn arm(lab: &mut Lab, turn: &mut Turn, policy: &impl ControlPolicy, now: Instant) {
    let limit = Instant::now() + Duration::from_secs(3);
    while lab.usage() != 3 {
        turn.step(&mut lab.service, now, policy).unwrap();
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
    assert_eq!(lab.service.adapter().active_profile(), Some(0));
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, lab.back)
    );
}

fn send_initiation(
    lab: &mut Lab,
    turn: &mut Turn,
    policy: &impl ControlPolicy,
    now: Instant,
    id: u32,
) -> SocketAddr {
    lab.client.send_to(&packet(1, id, 148), lab.front).unwrap();
    turn.step(&mut lab.service, now, policy).unwrap();
    let (active, source) = read(&lab.old);
    assert_eq!(source, lab.back);
    assert_eq!(active[..4], 101_u32.to_le_bytes());
    let (preferred, _) = read(&lab.v4);
    assert_eq!(preferred[..4], 201_u32.to_le_bytes());
    assert_eq!(preferred[4..8], id.to_le_bytes());
    empty(&lab.v6);
    turn.step(&mut lab.service, now + Duration::from_millis(250), policy)
        .unwrap();
    let (alternate, source) = read(&lab.v6);
    assert_eq!(alternate, preferred);
    assert_eq!(lab.usage(), 3);
    source
}

fn old_data(lab: &mut Lab, turn: &mut Turn, policy: &impl ControlPolicy, now: Instant) {
    let native = packet(4, 17, 48);
    lab.client.send_to(&native, lab.front).unwrap();
    turn.step(&mut lab.service, now, policy).unwrap();
    assert_eq!(read(&lab.old), (packet(104, 17, 48), lab.back));
    empty(&lab.v4);
    empty(&lab.v6);
}

#[test]
fn combined_port_dns_and_profile_failure_then_verified_success() {
    let mut lab = Lab::with_fallback();
    let config = remote(&lab);
    let base = Policy::new(&lab);
    let policy = PortPolicy::new(&config, &base, no_direct, draws)
        .unwrap()
        .with_dns_recovery()
        .unwrap();
    assert!(policy.multiple_ports());
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    let mut turn = Turn::new(&lab.service);
    let now = lab.now + Duration::from_secs(5);

    arm(&mut lab, &mut turn, &policy, now);
    old_data(&mut lab, &mut turn, &policy, now);
    send_initiation(&mut lab, &mut turn, &policy, now, 41);
    let expiry = now + Duration::from_secs(15);
    turn.step(&mut lab.service, expiry, &policy).unwrap();
    assert_eq!(turn.counts().failed_handoffs, 1);
    assert_eq!(turn.counts().recovery_handoffs, 0);
    assert_eq!(lab.usage(), 2);
    assert_eq!(lab.service.adapter().check_remote(&epoch), Ok(()));
    assert_eq!(lab.service.adapter().active_profile(), Some(0));
    old_data(&mut lab, &mut turn, &policy, expiry);

    let retry = expiry + Duration::from_secs(5);
    arm(&mut lab, &mut turn, &policy, retry);
    base.expected_receiver.set(42);
    base.allow.set(true);
    let spare = send_initiation(&mut lab, &mut turn, &policy, retry, 42);
    let response_at = retry + Duration::from_millis(251);
    lab.v6.send_to(&packet(103, 42, 64), spare).unwrap();
    turn.step(&mut lab.service, response_at, &policy).unwrap();
    assert_eq!(lab.service.adapter().active_profile(), Some(0));
    assert_eq!(lab.usage(), 3);
    empty(&lab.client);
    lab.v6.send_to(&packet(203, 42, 64), spare).unwrap();
    turn.step(&mut lab.service, response_at, &policy).unwrap();
    assert_eq!(read(&lab.client), (packet(3, 42, 64), lab.front));
    assert_eq!(base.selections.get(), 2);
    assert_eq!(turn.counts().recovery_handoffs, 1);
    assert_eq!(turn.counts().recovery_lookup_failures, 0);
    assert_eq!(lab.service.adapter().active_profile(), Some(1));
    assert_eq!(
        lab.service.adapter().remote_peer(),
        Some(endpoint(&lab.v6).peer)
    );
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, spare)
    );
    assert_eq!(
        lab.service.adapter().check_remote(&epoch),
        Err(ReplaceError::Stale)
    );
    for id in 43..=58 {
        let native = packet(4, id, 48);
        lab.client.send_to(&native, lab.front).unwrap();
        turn.step(&mut lab.service, response_at, &policy).unwrap();
        let wire = packet(204, id, 48);
        assert_eq!(read(&lab.v6), (wire.clone(), spare));
        lab.v6.send_to(&wire, spare).unwrap();
        turn.step(&mut lab.service, response_at, &policy).unwrap();
        assert_eq!(read(&lab.client), (native, lab.front));
    }
    empty(&lab.old);
    empty(&lab.v4);
    assert_eq!(lab.usage(), 2);
    lab.service.stop(StopReason::Requested).unwrap();
    assert_eq!(lab.usage(), 0);
    assert_eq!(lab.service.adapter().sockets().usage().peak(), 3);
}

#[test]
fn due_old_route_observation_wins_over_queued_candidate_profile_reply() {
    let mut lab = Lab::with_fallback();
    let config = remote(&lab);
    let base = Policy::new(&lab);
    let policy = PortPolicy::new(&config, &base, no_direct, draws)
        .unwrap()
        .with_dns_recovery()
        .unwrap();
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    let mut turn = Turn::new(&lab.service);
    let now = lab.now + Duration::from_secs(5);
    arm(&mut lab, &mut turn, &policy, now);
    base.expected_receiver.set(51);
    base.allow.set(true);
    let spare = send_initiation(&mut lab, &mut turn, &policy, now, 51);
    lab.v6.send_to(&packet(203, 51, 64), spare).unwrap();
    base.old_reply.set(true);
    let due = now + Duration::from_secs(5);
    turn.step(&mut lab.service, due, &policy).unwrap();
    assert_eq!(lab.service.adapter().check_remote(&epoch), Ok(()));
    assert_eq!(lab.service.adapter().active_profile(), Some(0));
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, lab.back)
    );
    assert_eq!(turn.counts().recovery_handoffs, 0);
    assert_eq!(lab.usage(), 2);
    empty(&lab.client);
    old_data(&mut lab, &mut turn, &policy, due);
    lab.service.stop(StopReason::Requested).unwrap();
    assert_eq!(lab.usage(), 0);
}
