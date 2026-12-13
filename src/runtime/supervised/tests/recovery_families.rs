use std::net::UdpSocket;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::super::ResolvedHandoff;
use super::lab::{Lab, empty, endpoint, packet, read};
use super::{
    Activity, Candidates, Decision, ReplaceError, RouteChoice, SocketAddr, Status, Update,
};
use crate::dns::{LookupError, Resolver};
use crate::runtime::lifecycle::StopReason;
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

fn family(lab: &Lab, v4: bool) -> &UdpSocket {
    if v4 { &lab.v4 } else { &lab.v6 }
}

fn ordered_choice(lab: &Lab, v4_first: bool) -> RouteChoice {
    RouteChoice {
        preferred: endpoint(family(lab, v4_first)),
        alternate: Some(endpoint(family(lab, !v4_first))),
    }
}

fn old_packet(lab: &mut Lab, now: Instant, id: u32) {
    let native = packet(4, id, 48);
    lab.client.send_to(&native, lab.front).unwrap();
    tick(lab, now);
    assert_eq!(read(&lab.old), (packet(104, id, 48), lab.back));
    empty(&lab.v4);
    empty(&lab.v6);
}

fn failed_trial(lab: &mut Lab, now: Instant, id: u32) {
    let v4_first = id % 2 == 0;
    let choice = ordered_choice(lab, v4_first);
    assert_eq!(start(lab, now, choice), Status::RecoveryProbing);
    assert_eq!(lab.usage(), 3);
    old_packet(lab, now, id);

    lab.client.send_to(&packet(1, id, 148), lab.front).unwrap();
    assert_eq!(tick(lab, now), Status::RecoveryProbing);
    let (wire, _) = read(&lab.old);
    assert_eq!(read(family(lab, v4_first)).0, wire);
    let alternate_at = now + Duration::from_millis(250);
    assert_eq!(tick(lab, alternate_at), Status::RecoveryProbing);
    let (copy, spare) = read(family(lab, !v4_first));
    assert_eq!(copy, wire);

    if id % 4 == 0 {
        family(lab, !v4_first)
            .send_to(&packet(103, id + 1, 64), spare)
            .unwrap();
        assert_eq!(
            step(
                &mut lab.service,
                alternate_at + Duration::from_millis(1),
                |_, _| None,
                |_, _| panic!("uncorrelated reply")
            ),
            Status::RecoveryProbing
        );
    } else if id % 4 == 1 {
        family(lab, !v4_first)
            .send_to(&packet(103, id, 64), spare)
            .unwrap();
        assert_eq!(
            tick(lab, alternate_at + Duration::from_millis(1)),
            Status::RecoveryProbing
        );
    }

    let expiry = now + Duration::from_secs(15);
    assert_eq!(tick(lab, expiry), Status::RecoveryExpired);
    assert_eq!(lab.usage(), 2);
    assert_eq!(
        lab.service.adapter().addresses().unwrap(),
        (lab.front, lab.back)
    );
    empty(&lab.client);
    old_packet(lab, expiry, id);
}

#[test]
fn sixty_four_failed_trials_preserve_epoch_then_recover_and_release_sockets() {
    let mut lab = Lab::new();
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    let mut now = lab.now + Duration::from_secs(5);
    for id in 1..=64 {
        failed_trial(&mut lab, now, id);
        assert_eq!(lab.service.adapter().check_remote(&epoch), Ok(()));
        now += Duration::from_secs(20);
    }

    let choice = ordered_choice(&lab, false);
    assert_eq!(start(&mut lab, now, choice), Status::RecoveryProbing);
    lab.client.send_to(&packet(1, 65, 148), lab.front).unwrap();
    assert_eq!(tick(&mut lab, now), Status::RecoveryProbing);
    let (wire, _) = read(&lab.old);
    let (copy, winner) = read(&lab.v6);
    assert_eq!(copy, wire);
    lab.v6.send_to(&packet(103, 65, 64), winner).unwrap();
    let approved = endpoint(&lab.v6).peer;
    assert!(matches!(
        step(
            &mut lab.service,
            now,
            |_, _| None,
            |peer, data| { peer == approved && data == packet(3, 65, 64) }
        ),
        Status::RecoveryReplaced(_)
    ));
    assert_eq!(read(&lab.client), (packet(3, 65, 64), lab.front));
    assert_eq!(lab.usage(), 2);
    assert_eq!(
        lab.service.adapter().check_remote(&epoch),
        Err(ReplaceError::Stale)
    );
    for id in 66..=97 {
        let native = packet(4, id, 48);
        lab.client.send_to(&native, lab.front).unwrap();
        tick(&mut lab, now);
        let wire = packet(104, id, 48);
        assert_eq!(read(&lab.v6), (wire.clone(), winner));
        lab.v6.send_to(&wire, winner).unwrap();
        tick(&mut lab, now);
        assert_eq!(read(&lab.client), (native, lab.front));
    }
    empty(&lab.old);
    lab.service.stop(StopReason::Requested).unwrap();
    assert_eq!(lab.usage(), 0);
    assert_eq!(lab.service.adapter().sockets().usage().peak(), 3);
    let _front = UdpSocket::bind(lab.front).unwrap();
    let _winner = UdpSocket::bind(winner).unwrap();
}

#[test]
fn watchdog_preempts_periodic_probe_and_stop_retires_pair_during_lookup() {
    let mut lab = Lab::new();
    let choice = lab.choice();
    assert_eq!(lab.arm(choice), Status::Probing);
    lab.initiate(101);
    let (_, spare) = read(&lab.v4);
    assert_eq!(lab.usage(), 3);

    let (release, gate) = mpsc::sync_channel(1);
    let (completed, done) = mpsc::sync_channel(1);
    let peer = endpoint(&lab.v6).peer;
    let worker = Resolver::with_lookup(move |query| {
        gate.recv_timeout(Duration::from_secs(3))
            .map_err(|_| LookupError::System)?;
        let result = query.select([peer]);
        let _ = completed.try_send(());
        result
    })
    .unwrap();
    lab.service
        .refresh
        .as_mut()
        .unwrap()
        .use_test_resolver(worker);

    let now = lab.now;
    let epoch = lab.service.adapter().remote_epoch().unwrap();
    assert_eq!(
        lab.service
            .observe_resolving(
                &epoch,
                now,
                Activity {
                    initiation: true,
                    ..Activity::default()
                },
                |_, current| Some(current.port()),
            )
            .unwrap(),
        Update::Resolving(Decision::Reconnect)
    );
    assert_eq!(lab.usage(), 2);
    let _retired = UdpSocket::bind(spare).unwrap();
    old_packet(&mut lab, now, 102);
    assert_eq!(tick(&mut lab, now), Status::RecoveryResolving);
    lab.service.stop(StopReason::Requested).unwrap();
    assert_eq!(lab.usage(), 0);
    let _front = UdpSocket::bind(lab.front).unwrap();
    let _back = UdpSocket::bind(lab.back).unwrap();

    release.send(()).unwrap();
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    let (status, poll) = lab.service.step_with_resolved_handoff(
        now,
        |_, _| panic!("stopped lookup must not publish"),
        |_| None,
        |_, _| false,
        |_, _, _| false,
    );
    assert_eq!(status, Status::Disabled);
    assert!(poll.is_none());
}

#[test]
fn prior_service_epoch_cannot_trigger_recovery_after_restart() {
    let mut old = Lab::new();
    let epoch = old.service.adapter().remote_epoch().unwrap();
    old.service.stop(StopReason::Requested).unwrap();
    assert_eq!(old.usage(), 0);

    let mut new = Lab::new();
    let now = new.now + Duration::from_secs(5);
    assert_eq!(
        new.service.observe_resolving(
            &epoch,
            now,
            Activity {
                initiation: true,
                ..Activity::default()
            },
            |_, _| panic!("previous service epoch"),
        ),
        Err(ReplaceError::Stale)
    );
    assert_eq!(new.usage(), 2);
    new.service.stop(StopReason::Requested).unwrap();
    assert_eq!(new.usage(), 0);
}
