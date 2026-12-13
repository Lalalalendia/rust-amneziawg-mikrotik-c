use std::cell::Cell;
use std::time::{Duration, Instant};

use super::super::driver::{ControlPolicy, Turn, run_supervised};
use super::super::{Activity, Candidates, Decision, RemoteEpoch, RouteChoice, SocketAddr};
use super::lab::{Lab, endpoint, packet, read};
use super::{Status, StopReason};
use crate::runtime::fixed::driver::stop_channel;
use crate::transport::Endpoint;

struct Policy {
    sample: Option<(RemoteEpoch, Activity)>,
    recovery: Option<Endpoint>,
    requests: Cell<u32>,
}

impl ControlPolicy for Policy {
    fn choose_dns(&self, _: Candidates) -> Option<RouteChoice> {
        None
    }

    fn approve_dns(&self, _: SocketAddr, _: &[u8]) -> bool {
        false
    }

    fn activity(&self, _: Instant, _: &RemoteEpoch) -> Option<(RemoteEpoch, Activity)> {
        self.requests.set(self.requests.get() + 1);
        self.sample.clone()
    }

    fn choose_recovery(&self, _: Decision) -> Option<Endpoint> {
        self.recovery
    }
}

fn initiation(epoch: RemoteEpoch) -> (RemoteEpoch, Activity) {
    (
        epoch,
        Activity {
            initiation: true,
            ..Activity::default()
        },
    )
}

#[test]
fn missing_samples_are_not_fabricated_or_replayed() {
    let mut lab = Lab::new();
    let policy = Policy {
        sample: None,
        recovery: Some(endpoint(&lab.v4)),
        requests: Cell::new(0),
    };
    let mut turn = Turn::new(&lab.service);
    let now = lab.now + Duration::from_secs(5);
    for _ in 0..10 {
        turn.step(&mut lab.service, now, &policy).unwrap();
    }
    assert_eq!(policy.requests.get(), 1);
    assert_eq!(turn.counts().missing_observations, 1);
    assert_eq!(turn.counts().recovery_handoffs, 0);
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, lab.back)
    );
}

#[test]
fn successful_recovery_rejects_old_epoch_samples() {
    let mut lab = Lab::new();
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    let policy = Policy {
        sample: Some(initiation(epoch)),
        recovery: Some(endpoint(&lab.v4)),
        requests: Cell::new(0),
    };
    let mut turn = Turn::new(&lab.service);
    let now = lab.now + Duration::from_secs(5);
    turn.step(&mut lab.service, now, &policy).unwrap();
    let (front, back) = lab.service.adapter().addresses().unwrap();
    assert_eq!(front, lab.front);
    assert_ne!(back, lab.back);
    turn.step(&mut lab.service, now + Duration::from_secs(5), &policy)
        .unwrap();
    assert_eq!(turn.counts().recovery_handoffs, 1);
    assert_eq!(turn.counts().stale_observations, 1);
    assert_eq!(lab.service.adapter().addresses().unwrap(), (front, back));
    lab.client.send_to(&packet(4, 21, 48), front).unwrap();
    turn.step(&mut lab.service, now + Duration::from_secs(5), &policy)
        .unwrap();
    assert_eq!(read(&lab.v4), (packet(104, 21, 48), back));
}

#[test]
fn failed_bind_keeps_old_route_and_retries_only_on_later_sample() {
    let mut lab = Lab::new();
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    let mut next = endpoint(&lab.v4);
    next.bind = next.peer;
    let mut policy = Policy {
        sample: Some(initiation(epoch)),
        recovery: Some(next),
        requests: Cell::new(0),
    };
    let mut turn = Turn::new(&lab.service);
    let now = lab.now + Duration::from_secs(5);
    for _ in 0..3 {
        turn.step(&mut lab.service, now, &policy).unwrap();
    }
    assert_eq!(turn.counts().failed_handoffs, 1);
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, lab.back)
    );
    policy.recovery = Some(endpoint(&lab.v4));
    turn.step(&mut lab.service, now + Duration::from_secs(5), &policy)
        .unwrap();
    assert_eq!(turn.counts().recovery_handoffs, 1);
    assert_eq!(lab.usage(), 2);
}

#[test]
fn stop_of_continuous_driver_retires_pending_dns_probe() {
    let mut lab = Lab::new();
    assert_eq!(lab.arm(lab.choice()), Status::Probing);
    assert_eq!(lab.usage(), 3);
    let policy = Policy {
        sample: None,
        recovery: None,
        requests: Cell::new(0),
    };
    let (handle, signal) = stop_channel();
    assert!(handle.request());
    let report = run_supervised(lab.service, Instant::now(), signal, &policy).unwrap();
    assert_eq!(report.run.reason, StopReason::Requested);
    assert_eq!(report.run.counts.polls, 0);
    assert_eq!(report.run.peak_sockets, 3);
    assert_eq!(report.run.remaining_sockets, 0);
    assert_eq!(policy.requests.get(), 0);
    let _front = std::net::UdpSocket::bind(lab.front).unwrap();
    let _back = std::net::UdpSocket::bind(lab.back).unwrap();
}
