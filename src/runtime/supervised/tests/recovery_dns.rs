use std::cell::Cell;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::lab::{Lab, endpoint, packet, read};
use super::{Activity, Decision, Status, Update};
use crate::dns::{Candidates, LookupError, Resolver};
use crate::runtime::supervised::Supervised;
use crate::transport::Endpoint;

fn sample() -> Activity {
    Activity {
        initiation: true,
        ..Activity::default()
    }
}

fn tick(
    service: &mut Supervised,
    now: Instant,
    choose: impl FnOnce(Decision, Candidates) -> Option<Endpoint>,
) -> Status {
    let (status, poll) = service.step_with_resolved_recovery(
        now,
        choose,
        |_| panic!("unexpected periodic DNS selection"),
        |_, _| false,
        |_, _, _| false,
    );
    assert!(poll.is_some());
    status
}

fn start(lab: &mut Lab, now: Instant) -> Update {
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    let peer = lab.old.local_addr().unwrap();
    lab.service
        .observe_resolving(&epoch, now, sample(), |decision, actual| {
            assert_eq!(decision, Decision::Reconnect);
            assert_eq!(actual, peer);
            Some(peer.port())
        })
        .unwrap()
}

fn finish(
    lab: &mut Lab,
    now: Instant,
    mut choose: impl FnMut(Decision, Candidates) -> Option<Endpoint>,
) -> Status {
    let limit = Instant::now() + Duration::from_secs(3);
    loop {
        let status = tick(&mut lab.service, now, &mut choose);
        if status != Status::RecoveryResolving {
            return status;
        }
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
}

#[test]
fn shared_lookup_rotates_records_and_replaces_only_an_authorized_answer() {
    let mut lab = Lab::new();
    let old = lab.old.local_addr().unwrap();
    let next = endpoint(&lab.v4);
    let v6 = lab.v6.local_addr().unwrap();
    let worker = Resolver::with_lookup(move |query| query.select([old, next.peer, v6])).unwrap();
    lab.service
        .refresh
        .as_mut()
        .unwrap()
        .use_test_resolver(worker);
    let now = lab.now + Duration::from_secs(5);
    assert_eq!(start(&mut lab, now), Update::Resolving(Decision::Reconnect));
    assert_eq!(lab.usage(), 2);
    assert!(matches!(
        finish(&mut lab, now, |decision, candidates| {
            assert_eq!(decision, Decision::Reconnect);
            assert_eq!(candidates.v4, Some(next.peer));
            assert_eq!(candidates.v6, Some(v6));
            Some(next)
        }),
        Status::RecoveryReplaced(_)
    ));
    let (front, back) = lab.service.adapter().addresses().unwrap();
    assert_eq!(front, lab.front);
    assert_ne!(back, lab.back);
    lab.client.send_to(&packet(4, 21, 48), front).unwrap();
    tick(&mut lab.service, now, |_, _| {
        panic!("lookup already complete")
    });
    assert_eq!(read(&lab.v4), (packet(104, 21, 48), back));
    assert_eq!(lab.usage(), 2);
}

#[test]
fn pending_lookup_keeps_forwarding_and_reply_cancels_late_answer() {
    let mut lab = Lab::new();
    let (release, gate) = mpsc::sync_channel(1);
    let next = lab.v4.local_addr().unwrap();
    let worker = Resolver::with_lookup(move |query| {
        gate.recv_timeout(Duration::from_secs(3))
            .map_err(|_| LookupError::System)?;
        query.select([next])
    })
    .unwrap();
    lab.service
        .refresh
        .as_mut()
        .unwrap()
        .use_test_resolver(worker);
    let now = lab.now + Duration::from_secs(5);
    let original = lab.service.adapter().addresses().unwrap();
    assert_eq!(start(&mut lab, now), Update::Resolving(Decision::Reconnect));
    lab.client.send_to(&packet(4, 21, 48), lab.front).unwrap();
    assert_eq!(
        tick(&mut lab.service, now, |_, _| panic!("blocked lookup")),
        Status::RecoveryResolving
    );
    assert_eq!(read(&lab.old), (packet(104, 21, 48), lab.back));
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    assert_eq!(
        lab.service
            .observe_resolving(
                &epoch,
                now + Duration::from_secs(5),
                Activity {
                    remote_replied: true,
                    ..Activity::default()
                },
                |_, _| panic!("reply cancels lookup"),
            )
            .unwrap(),
        Update::Hold
    );
    release.send(()).unwrap();
    tick(&mut lab.service, now + Duration::from_secs(5), |_, _| {
        panic!("cancelled answer")
    });
    assert_eq!(lab.service.adapter().addresses().unwrap(), original);
    assert_eq!(lab.usage(), 2);
}

#[test]
fn unconfigured_port_and_unlisted_peer_fail_closed() {
    let mut lab = Lab::new();
    let next = endpoint(&lab.v4);
    let worker = Resolver::with_lookup(move |query| query.select([next.peer])).unwrap();
    lab.service
        .refresh
        .as_mut()
        .unwrap()
        .use_test_resolver(worker);
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    let now = lab.now + Duration::from_secs(5);
    assert_eq!(
        lab.service
            .observe_resolving(&epoch, now, sample(), |_, _| Some(0))
            .unwrap(),
        Update::LookupFailed(LookupError::InvalidEndpoint)
    );
    let now = now + Duration::from_secs(5);
    assert_eq!(start(&mut lab, now), Update::Resolving(Decision::Reconnect));
    let declined = Cell::new(false);
    let unlisted = endpoint(&lab.old);
    assert_eq!(
        finish(&mut lab, now, |_, _| {
            declined.set(true);
            Some(unlisted)
        }),
        Status::RecoveryDeclined
    );
    assert!(declined.get());
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, lab.back)
    );
    assert_eq!(lab.usage(), 2);
}
