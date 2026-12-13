mod combined_recovery;
mod driver;
mod lab;
mod ports;
mod recovery_dns;
mod recovery_families;
mod resolved_driver;

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::{
    Activity, Candidates, Decision, RefreshStatus as Status, ReplaceError, RouteChoice, StopReason,
    Update,
};
use lab::{Lab, empty, endpoint, packet, read};

fn no_choice(_: Candidates) -> Option<RouteChoice> {
    panic!("unexpected DNS change")
}

fn reject(_: SocketAddr, _: &[u8]) -> bool {
    panic!("unrelated reply reached the approval policy")
}

impl Lab {
    fn choice(&self) -> RouteChoice {
        RouteChoice {
            preferred: endpoint(&self.v4),
            alternate: Some(endpoint(&self.v6)),
        }
    }

    fn lookup(&mut self, mut choose: impl FnMut(Candidates) -> Option<RouteChoice>) -> Status {
        self.now += Duration::from_secs(5);
        let limit = Instant::now() + Duration::from_secs(3);
        loop {
            let (status, poll) = self
                .service
                .step_with_verified_dns(self.now, &mut choose, reject);
            assert!(poll.is_some());
            if status != Status::Resolving {
                return status;
            }
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
    }

    fn arm(&mut self, choice: RouteChoice) -> Status {
        assert_eq!(self.lookup(no_choice), Status::FirstAbsence);
        assert_eq!(self.usage(), 2);
        self.lookup(|_| Some(choice))
    }

    fn tick(&mut self, millis: u64) -> Status {
        self.now += Duration::from_millis(millis);
        let (status, poll) = self
            .service
            .step_with_verified_dns(self.now, no_choice, reject);
        assert!(poll.is_some());
        status
    }

    fn initiate(&mut self, sender: u32) -> Vec<u8> {
        self.client
            .send_to(&packet(1, sender, 148), self.front)
            .unwrap();
        assert_eq!(self.tick(0), Status::Probing);
        let (wire, from) = read(&self.old);
        assert_eq!(from, self.back);
        wire
    }

    fn old_round_trip(&mut self, expected: Status) {
        let native = packet(4, 23, 48);
        self.client.send_to(&native, self.front).unwrap();
        assert_eq!(self.tick(0), expected);
        let (wire, source) = read(&self.old);
        assert_eq!(source, self.back);
        self.old.send_to(&wire, source).unwrap();
        assert_eq!(self.tick(0), expected);
        assert_eq!(read(&self.client), (native, self.front));
    }
}

#[test]
fn dual_refresh_keeps_the_old_route_until_v6_replies_and_preserves_its_socket() {
    let mut l = Lab::new();
    let epoch = l.service.adapter().remote_epoch().unwrap();
    assert_eq!(l.arm(l.choice()), Status::Probing);
    assert_eq!(l.usage(), 3);
    l.old_round_trip(Status::Probing);
    empty(&l.v4);
    empty(&l.v6);
    let sent = l.initiate(47);
    let (wire, first) = read(&l.v4);
    assert_eq!(wire, sent);
    assert_eq!(l.tick(249), Status::Probing);
    empty(&l.v6);
    assert_eq!(l.tick(1), Status::Probing);
    let (copy, second) = read(&l.v6);
    assert_eq!(wire, copy);
    let cookie = packet(103, 47, 64);
    l.v4.send_to(&cookie, first).unwrap();
    l.old.send_to(&cookie, l.back).unwrap();
    assert_eq!(l.tick(1), Status::Probing);
    assert_eq!(read(&l.client), (packet(3, 47, 64), l.front));
    assert_eq!(l.service.adapter().addresses().unwrap(), (l.front, l.back));
    l.v6.send_to(&cookie, second).unwrap();
    let (status, poll) = l
        .service
        .step_with_verified_dns(l.now, no_choice, |addr, data| {
            addr == endpoint(&l.v6).peer && data == packet(3, 47, 64)
        });
    assert!(matches!(status, Status::Replaced(_)));
    assert!(poll.is_some());
    assert_eq!(l.service.adapter().addresses().unwrap(), (l.front, second));
    assert_eq!(l.usage(), 2);
    assert_eq!(read(&l.client), (packet(3, 47, 64), l.front));
    assert_eq!(
        l.service
            .observe(&epoch, l.now, Activity::default(), |_| None),
        Err(ReplaceError::Stale)
    );
    for n in 0..40 {
        l.client.send_to(&packet(4, n, 48), l.front).unwrap();
        assert_eq!(l.tick(0), Status::Idle);
        assert_eq!(read(&l.v6), (packet(104, n, 48), second));
    }
    empty(&l.old);
    assert_eq!(l.lookup(no_choice), Status::Current);
}

#[test]
fn stale_and_policy_rejected_replies_cannot_cut_over() {
    let mut l = Lab::new();
    assert_eq!(l.arm(l.choice()), Status::Probing);
    l.initiate(1);
    let (_, source) = read(&l.v4);
    l.initiate(2);
    read(&l.v4);
    l.v4.send_to(&packet(103, 1, 64), source).unwrap();
    assert_eq!(l.tick(1), Status::Probing);
    l.v4.send_to(&packet(103, 2, 64), source).unwrap();
    assert_eq!(
        l.service
            .step_with_verified_dns(l.now, no_choice, |_, _| false)
            .0,
        Status::Probing
    );
    empty(&l.client);
    l.v4.send_to(&packet(103, 2, 64), source).unwrap();
    l.now += Duration::from_millis(249);
    let status = l
        .service
        .step_with_verified_dns(l.now, no_choice, |_, bytes| bytes == packet(3, 2, 64))
        .0;
    assert!(matches!(status, Status::Replaced(_)));
    assert_eq!(l.service.adapter().addresses().unwrap(), (l.front, source));
    assert_eq!(read(&l.client), (packet(3, 2, 64), l.front));
    empty(&l.v6);
}

#[test]
fn expiry_is_strict_and_a_fresh_pair_of_dns_misses_is_required() {
    let mut l = Lab::new();
    assert_eq!(l.arm(l.choice()), Status::Probing);
    l.initiate(7);
    read(&l.v4);
    assert_eq!(l.tick(250), Status::Probing);
    let (_, second) = read(&l.v6);
    l.v6.send_to(&packet(103, 7, 64), second).unwrap();
    assert_eq!(l.tick(4750), Status::ProbeExpired);
    assert_eq!(l.usage(), 2);
    empty(&l.client);
    assert_eq!(l.arm(l.choice()), Status::Probing);
    l.old_round_trip(Status::Probing);
    assert_eq!(l.tick(5000), Status::ProbeExpired);
    assert_eq!(l.service.adapter().addresses().unwrap(), (l.front, l.back));
    assert_eq!(l.usage(), 2);
}

#[test]
fn reject_substitutions_before_binding_and_roll_back_both_bind_failures() {
    let mut l = Lab::new();
    let mut choice = l.choice();
    choice.alternate = Some(endpoint(&l.old));
    assert_eq!(l.arm(choice), Status::Declined);
    choice = l.choice();
    choice.preferred.peer.set_port(0);
    assert_eq!(l.arm(choice), Status::Declined);
    choice = l.choice();
    choice.preferred.bind = choice.preferred.peer;
    let mut b = choice.alternate.unwrap();
    b.bind = b.peer;
    choice.alternate = Some(b);
    let busy = Status::HandoffFailed(ReplaceError::Transport(ErrorKind::AddrInUse));
    assert_eq!(l.arm(choice), busy);
    assert_eq!(l.usage(), 2);
    choice.preferred = endpoint(&l.v4);
    assert_eq!(l.arm(choice), Status::Probing);
    l.initiate(17);
    read(&l.v4);
    assert_eq!(l.tick(250), busy);
    assert_eq!(l.usage(), 2);
    l.old_round_trip(Status::Idle);
}

#[test]
fn watchdog_stop_and_plain_poll_retire_the_spare_before_other_work() {
    let mut l = Lab::new();
    let epoch = l.service.adapter().remote_epoch().unwrap();
    assert_eq!(l.arm(l.choice()), Status::Probing);
    l.service.step().unwrap();
    assert_eq!(l.usage(), 2);
    assert_eq!(l.arm(l.choice()), Status::Probing);
    let sample = Activity {
        initiation: true,
        ..Activity::default()
    };
    assert_eq!(
        l.service.observe(&epoch, l.now, sample, |_| None),
        Ok(Update::AwaitingCandidate(Decision::Reconnect))
    );
    assert_eq!(l.usage(), 2);
    assert_eq!(l.tick(5000), Status::Idle);
    let replied = Activity {
        remote_replied: true,
        ..Activity::default()
    };
    assert_eq!(
        l.service.observe(&epoch, l.now, replied, |_| None),
        Ok(Update::Hold)
    );
    assert_eq!(l.arm(l.choice()), Status::Probing);
    l.service.stop(StopReason::Requested).unwrap();
    assert_eq!(l.usage(), 0);
    let (status, poll) = l.service.step_with_verified_dns(l.now, no_choice, reject);
    assert_eq!(status, Status::Disabled);
    assert!(poll.is_none());
}

#[test]
fn unavailable_preferred_bind_falls_back_to_the_listed_family_only() {
    let mut l = Lab::new();
    let mut choice = l.choice();
    choice.preferred.bind = choice.preferred.peer;
    assert_eq!(l.arm(choice), Status::Probing);
    let wire = l.initiate(32);
    let (copy, source) = read(&l.v6);
    assert_eq!(copy, wire);
    empty(&l.v4);
    l.v6.send_to(&packet(103, 32, 64), source).unwrap();
    let status = l
        .service
        .step_with_verified_dns(l.now, no_choice, |addr, native| {
            addr == endpoint(&l.v6).peer && native == packet(3, 32, 64)
        })
        .0;
    assert!(matches!(status, Status::Replaced(_)));
    assert_eq!(l.usage(), 2);
    assert_eq!(read(&l.client), (packet(3, 32, 64), l.front));
}

#[test]
fn zero_successful_sends_never_authorize_an_unsolicited_reply() {
    let mut l = Lab::new();
    let mut choice = l.choice();
    choice.alternate = None;
    let placeholder = std::net::UdpSocket::bind("127.0.0.3:0").unwrap();
    choice.preferred.bind = placeholder.local_addr().unwrap();
    drop(placeholder);
    assert_eq!(l.arm(choice), Status::Probing);
    l.v4.send_to(&packet(103, 1, 64), choice.preferred.bind)
        .unwrap();
    l.v4.send_to(&packet(103, 1, 64), choice.preferred.bind)
        .unwrap();
    let wire = l.initiate(1);
    empty(&l.v4);
    assert_eq!(l.tick(1), Status::Probing);
    empty(&l.v4);
    assert_eq!(l.tick(1), Status::Probing);
    assert_eq!(read(&l.v4).0, wire);
    assert_eq!(l.tick(100), Status::Probing);
    assert_eq!(l.usage(), 3);
    empty(&l.client);
    assert_eq!(l.service.step_with_dns(l.now, |_| None).0, Status::Idle);
    assert_eq!(l.usage(), 2);
    l.old_round_trip(Status::Idle);
}
