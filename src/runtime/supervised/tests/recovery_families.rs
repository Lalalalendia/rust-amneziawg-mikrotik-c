use std::time::{Duration, Instant};

use super::super::ResolvedHandoff;
use super::lab::{Lab, empty, endpoint, packet, read};
use super::{
    Activity, Candidates, Decision, ReplaceError, RouteChoice, SocketAddr, Status, Update,
};
use crate::runtime::supervised::Supervised;

fn step(
    service: &mut Supervised,
    now: Instant,
    choose: impl FnOnce(Decision, Candidates) -> Option<ResolvedHandoff>,
    approve: impl FnMut(SocketAddr, &[u8]) -> bool,
) -> Status {
    let (status, poll) = service.step_with_resolved_handoff(
        now,
        choose,
        |_| panic!("unexpected periodic lookup"),
        approve,
        |_, _, _| panic!("unchanged codec"),
    );
    assert!(poll.is_some());
    status
}

fn start(lab: &mut Lab, now: Instant, choice: RouteChoice) -> Status {
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    let port = lab.old.local_addr().unwrap().port();
    assert_eq!(
        lab.service
            .observe_resolving(
                &epoch,
                now,
                Activity {
                    initiation: true,
                    ..Activity::default()
                },
                |_, _| Some(port),
            )
            .unwrap(),
        Update::Resolving(Decision::Reconnect)
    );
    let limit = Instant::now() + Duration::from_secs(3);
    loop {
        let status = step(
            &mut lab.service,
            now,
            |decision, _| {
                assert_eq!(decision, Decision::Reconnect);
                Some(ResolvedHandoff::Verified(choice))
            },
            |_, _| false,
        );
        if status != Status::RecoveryResolving {
            return status;
        }
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
}

fn tick(lab: &mut Lab, now: Instant) -> Status {
    step(
        &mut lab.service,
        now,
        |_, _| panic!("no new lookup"),
        |_, _| false,
    )
}

#[test]
fn silent_preferred_family_yields_to_authorized_alternate_before_publication() {
    let mut lab = Lab::new();
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    let choice = lab.choice();
    let now = lab.now + Duration::from_secs(5);
    assert_eq!(start(&mut lab, now, choice), Status::RecoveryProbing);
    assert_eq!(lab.usage(), 3);
    lab.client.send_to(&packet(4, 17, 48), lab.front).unwrap();
    assert_eq!(tick(&mut lab, now), Status::RecoveryProbing);
    assert_eq!(read(&lab.old), (packet(104, 17, 48), lab.back));
    empty(&lab.v4);
    empty(&lab.v6);

    lab.client.send_to(&packet(1, 47, 148), lab.front).unwrap();
    assert_eq!(tick(&mut lab, now), Status::RecoveryProbing);
    let (wire, _) = read(&lab.old);
    assert_eq!(read(&lab.v4).0, wire);
    let later = now + Duration::from_millis(250);
    assert_eq!(tick(&mut lab, later), Status::RecoveryProbing);
    let (copy, spare) = read(&lab.v6);
    assert_eq!(copy, wire);
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, lab.back)
    );

    let cookie = packet(103, 47, 64);
    lab.v6.send_to(&cookie, spare).unwrap();
    let approved = endpoint(&lab.v6).peer;
    assert!(matches!(
        step(
            &mut lab.service,
            later,
            |_, _| None,
            |peer, data| { peer == approved && data == packet(3, 47, 64) }
        ),
        Status::RecoveryReplaced(_)
    ));
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, spare)
    );
    assert_eq!(read(&lab.client), (packet(3, 47, 64), lab.front));
    assert_eq!(lab.usage(), 2);
    assert_eq!(
        lab.service
            .observe(&epoch, later, Activity::default(), |_| None),
        Err(ReplaceError::Stale)
    );
}

#[test]
fn both_silent_candidates_expire_without_replacing_active_pair() {
    let mut lab = Lab::new();
    let now = lab.now + Duration::from_secs(5);
    let choice = lab.choice();
    assert_eq!(start(&mut lab, now, choice), Status::RecoveryProbing);
    lab.client.send_to(&packet(1, 9, 148), lab.front).unwrap();
    tick(&mut lab, now);
    read(&lab.old);
    read(&lab.v4);
    tick(&mut lab, now + Duration::from_millis(250));
    read(&lab.v6);
    assert_eq!(
        tick(&mut lab, now + Duration::from_secs(15)),
        Status::RecoveryExpired
    );
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, lab.back)
    );
    assert_eq!(lab.usage(), 2);
    lab.client.send_to(&packet(4, 23, 48), lab.front).unwrap();
    tick(&mut lab, now + Duration::from_secs(15));
    assert_eq!(read(&lab.old), (packet(104, 23, 48), lab.back));
}

#[test]
fn unlisted_alternate_is_rejected_before_spare_acquisition() {
    let mut lab = Lab::new();
    let mut choice = lab.choice();
    choice.alternate = Some(endpoint(&lab.old));
    let now = lab.now + Duration::from_secs(5);
    assert_eq!(start(&mut lab, now, choice), Status::RecoveryDeclined);
    assert_eq!(lab.service.adapter().sockets().usage().peak(), 2);
}

#[test]
fn trusted_old_reply_cancels_the_verified_route_trial() {
    let mut lab = Lab::new();
    let choice = lab.choice();
    let now = lab.now + Duration::from_secs(5);
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    assert_eq!(start(&mut lab, now, choice), Status::RecoveryProbing);
    assert_eq!(
        lab.service
            .observe_resolving(
                &epoch,
                now + Duration::from_secs(5),
                Activity {
                    remote_replied: true,
                    ..Activity::default()
                },
                |_, _| panic!("reply cancels trial"),
            )
            .unwrap(),
        Update::Hold
    );
    assert_eq!(lab.usage(), 2);
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, lab.back)
    );
}
