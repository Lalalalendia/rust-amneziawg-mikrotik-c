use std::collections::BTreeMap;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::profile_set::{ProfileAdmission, ProfileSet};
use awg_proxy_rust::config::validation::JunkBudget;
use awg_proxy_rust::crypto::hash::{blake2s128_mac, blake2s256_parts};
use awg_proxy_rust::protocol::wire::FrameError;
use awg_proxy_rust::runtime::fixed::{
    Discarded, FixedAdapter, FixedPair, ReplaceError, StartError,
};
use awg_proxy_rust::runtime::lifecycle::{State, StopReason};
use awg_proxy_rust::transport::{Endpoint, Limits, Receive, Transmit};
use base64::{Engine as _, engine::general_purpose::STANDARD};

fn peer() -> (UdpSocket, Endpoint) {
    let bind = "127.0.0.1:0".parse().unwrap();
    let socket = UdpSocket::bind(bind).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let peer = socket.local_addr().unwrap();
    (socket, Endpoint { bind, peer })
}

#[path = "fixed_adapter/driver.rs"]
mod driver;
#[path = "fixed_adapter/family.rs"]
mod family;
#[path = "fixed_adapter/profiles.rs"]
mod profile_handoff;

fn settings(junk: u8) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    for (name, value) in [
        ("SERVER_PUB", STANDARD.encode([17; 32])),
        ("CLIENT_PUB", STANDARD.encode([34; 32])),
        ("HEADER_PROTECTION_KEY", "33".repeat(32)),
        ("RANDOM_TRAILERS", "1".into()),
        ("JC", junk.to_string()),
        ("JMIN", "1".into()),
        ("JMAX", "8".into()),
    ] {
        values.insert(format!("AWG_{name}"), value);
    }
    for i in 1..=4 {
        values.insert(format!("AWG_S{i}"), "16".into());
        values.insert(format!("AWG_H{i}"), format!("{i}00-{i}31"));
    }
    values
}

fn profiles(values: &BTreeMap<String, String>, mode: Mode) -> ProfileSet<'_> {
    ProfileSet::parse(
        &ConfigInput::new(values),
        mode,
        ProfileAdmission {
            junk: JunkBudget {
                max_packets: 2,
                max_datagram_bytes: 16,
                max_total_bytes: 256,
            },
            peer_file: None,
        },
    )
    .unwrap()
}

fn pair(listener: Endpoint, remote: Endpoint) -> FixedPair {
    FixedPair {
        listener,
        remote,
        limits: Limits {
            slots: 2,
            max_payload: 1500,
            max_age: Duration::from_secs(1),
        },
        udp_window: 500,
    }
}

fn open(
    listener: Endpoint,
    remote: Endpoint,
    mode: Mode,
    junk: u8,
) -> Result<FixedAdapter, StartError> {
    FixedAdapter::bind(
        pair(listener, remote),
        &profiles(&settings(junk), mode),
        mode,
    )
}

fn send(adapter: &mut FixedAdapter, outbound: bool) {
    let start = Instant::now();
    loop {
        let poll = adapter.step().unwrap();
        assert_eq!(poll.outbound_rejection, None);
        assert_eq!(poll.inbound_rejection, None);
        let result = if outbound {
            poll.io.outbound
        } else {
            poll.io.inbound
        };
        match result.transmit {
            Transmit::Sent(_) => return,
            Transmit::Idle | Transmit::Deferred(_) => {
                assert!(start.elapsed() < Duration::from_secs(2))
            }
            other => panic!("unexpected send status {other:?}"),
        }
        std::thread::yield_now();
    }
}

fn read(peer: &UdpSocket, expected: SocketAddr) -> Vec<u8> {
    let mut data = [0; 1600];
    let (n, from) = peer.recv_from(&mut data).unwrap();
    assert_eq!(from, expected);
    data[..n].to_vec()
}

fn packet(kind: u32, n: usize, key_byte: u8) -> Vec<u8> {
    let mut native = vec![0x5a; n];
    native[..4].copy_from_slice(&kind.to_le_bytes());
    if kind <= 2 {
        let offset = n - 32;
        let key = blake2s256_parts(&[b"mac1----", &[key_byte; 32]]);
        let tag = blake2s128_mac(&key, &native[..offset]);
        native[offset..offset + 16].copy_from_slice(&tag);
    }
    native
}

#[test]
fn normal_and_reverse_restore_all_four_classes_across_real_sockets() {
    let (client, a) = peer();
    let (left, b) = peer();
    let (right, c) = peer();
    let (server, d) = peer();
    let mut normal = open(a, b, Mode::Normal, 0).unwrap();
    let mut reverse = open(c, d, Mode::Reverse, 0).unwrap();
    let (n1, n2) = normal.addresses().unwrap();
    let (r1, r2) = reverse.addresses().unwrap();
    for (kind, length) in [(1, 148), (2, 92), (3, 64), (4, 32), (4, 1484)] {
        let request = packet(kind, length, 17);
        client.send_to(&request, n1).unwrap();
        send(&mut normal, true);
        let wire = read(&left, n2);
        assert!(wire.len() >= length + 16);
        right.send_to(&wire, r1).unwrap();
        send(&mut reverse, true);
        assert_eq!(read(&server, r2), request);
        let reply = packet(kind, length, 34);
        server.send_to(&reply, r2).unwrap();
        send(&mut reverse, false);
        let wire = read(&right, r1);
        assert!(wire.len() >= length + 16);
        left.send_to(&wire, n2).unwrap();
        send(&mut normal, false);
        assert_eq!(read(&client, n1), reply);
    }
}

#[test]
fn malformed_frames_cannot_escape_and_stop_releases_sockets_once() {
    let (client, a) = peer();
    let (server, b) = peer();
    let mut owner = open(a, b, Mode::Normal, 0).unwrap();
    let (front, back) = owner.addresses().unwrap();
    assert_eq!(owner.sockets().usage().current(), 2);
    for size in [3, 1501, 8000] {
        client.send_to(&vec![0; size], front).unwrap();
        let start = Instant::now();
        loop {
            let item = owner.step().unwrap();
            assert_eq!(item.io.outbound.transmit, Transmit::Idle);
            if item.io.outbound.receive != Receive::Idle {
                if size == 3 {
                    assert_eq!(item.outbound_rejection, Some(FrameError::InvalidNative));
                } else {
                    assert_eq!(item.io.outbound.receive, Receive::Oversized);
                }
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(2));
        }
    }
    server.set_nonblocking(true).unwrap();
    assert_eq!(
        server.recv(&mut [0; 16]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    owner.stop(StopReason::Deadline).unwrap();
    owner.stop(StopReason::Requested).unwrap();
    assert_eq!(
        owner.sockets().state(),
        State::Stopped(StopReason::Deadline)
    );
    assert_eq!(owner.sockets().usage().current(), 0);
    assert_eq!(owner.sockets().usage().peak(), 2);
    assert!(owner.step().is_none());
    assert!(owner.addresses().is_err());
    let _front = UdpSocket::bind(front).unwrap();
    let _back = UdpSocket::bind(back).unwrap();
}

#[test]
fn unsupported_behaviors_are_rejected_before_forwarding() {
    let (_client, a) = peer();
    let (_server, b) = peer();
    for (mode, junk) in [(Mode::Server, 0), (Mode::Normal, 1), (Mode::Reverse, 1)] {
        assert_eq!(
            open(a, b, mode, junk).err(),
            Some(StartError::UnsupportedProfile)
        );
    }
}

#[test]
fn remote_change_preserves_listener_and_rejects_delayed_control_events() {
    let (client, local) = peer();
    let (old, first) = peer();
    let (new, second) = peer();
    let mut owner = open(local, first, Mode::Normal, 0).unwrap();
    let (front, back) = owner.addresses().unwrap();
    let current = owner.remote_epoch().unwrap();
    let invalid = Endpoint {
        bind: second.peer,
        ..second
    };
    assert_eq!(
        owner.replace_remote(&current, invalid),
        Err(ReplaceError::Transport(std::io::ErrorKind::AddrInUse))
    );
    assert_eq!(owner.addresses().unwrap(), (front, back));
    assert_eq!(owner.sockets().usage().current(), 2);
    let native = packet(4, 96, 17);
    client.send_to(&native, front).unwrap();
    send(&mut owner, true);
    let old_wire = read(&old, back);
    old.send_to(&old_wire, back).unwrap();
    assert_eq!(
        owner.replace_remote(&current, second),
        Ok(Discarded {
            outbound: 0,
            inbound: 0
        })
    );
    let (same, fresh) = owner.addresses().unwrap();
    assert_eq!(same, front);
    assert_ne!(fresh, back);
    assert_eq!(owner.sockets().usage().current(), 2);
    assert_eq!(owner.sockets().usage().peak(), 3);
    assert_eq!(
        owner.replace_remote(&current, first),
        Err(ReplaceError::Stale)
    );
    old.send_to(&old_wire, fresh).unwrap();
    let native = packet(4, 112, 17);
    client.send_to(&native, front).unwrap();
    send(&mut owner, true);
    let wire = read(&new, fresh);
    assert_eq!(wire.len(), native.len() + 16);
    new.send_to(&wire, fresh).unwrap();
    send(&mut owner, false);
    assert_eq!(read(&client, front), native);
    client.set_nonblocking(true).unwrap();
    assert_eq!(
        client.recv(&mut [0; 256]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let next = owner.remote_epoch().unwrap();
    owner.stop(StopReason::Requested).unwrap();
    assert!(owner.remote_epoch().is_none());
    assert_eq!(
        owner.replace_remote(&next, first),
        Err(ReplaceError::Stopped)
    );
    assert_eq!(owner.sockets().usage().current(), 0);
    let mut restarted = open(local, first, Mode::Normal, 0).unwrap();
    assert_eq!(
        restarted.replace_remote(&next, second),
        Err(ReplaceError::Stale)
    );
}

#[test]
fn watchdog_retry_reaches_another_configured_port_without_changing_listener() {
    use awg_proxy_rust::config::endpoint::RemoteEndpoint;
    use awg_proxy_rust::dns::{Query, Resolver, Rotation};
    use awg_proxy_rust::failover::pick_port;
    use awg_proxy_rust::failover::watchdog::{Activity, Decision, Watchdog};

    let (client, local) = peer();
    let (first, original) = peer();
    let (second, next) = peer();
    let remote = RemoteEndpoint::parse(&format!(
        "127.0.0.1:{},{}",
        original.peer.port(),
        next.peer.port()
    ))
    .unwrap();
    let mut resolver = Resolver::new().unwrap();
    let mut owner = open(local, original, Mode::Normal, 0).unwrap();
    let mut watch = Watchdog::new(Mode::Normal, 1, 60, 20, true).unwrap();
    let (front, mut back) = owner.addresses().unwrap();
    let mut active = original.peer;
    for round in 0..32 {
        let epoch = owner.remote_epoch().unwrap();
        let init = packet(1, 148, 17);
        client.send_to(&init, front).unwrap();
        send(&mut owner, true);
        let expected = if round % 2 == 0 { &first } else { &second };
        assert!(read(expected, back).len() >= 164);
        assert_eq!(
            watch.tick(Activity {
                initiation: true,
                ..Activity::default()
            }),
            Decision::Hold
        );
        assert_eq!(watch.tick(Activity::default()), Decision::Hold);
        assert!(matches!(
            watch.tick(Activity::default()),
            Decision::RetryPort { .. }
        ));
        let port = pick_port(&remote.ports, active.port(), || 1 - round % 2).unwrap();
        let query = Query::new(&remote, port, Some(active.ip()), Rotation::Keep).unwrap();
        active = resolver
            .resolve(query, Duration::from_secs(1))
            .unwrap()
            .v4
            .unwrap();
        owner
            .replace_remote(
                &epoch,
                Endpoint {
                    bind: original.bind,
                    peer: active,
                },
            )
            .unwrap();
        let (unchanged, updated) = owner.addresses().unwrap();
        assert_eq!(unchanged, front);
        assert_ne!(back, updated);
        back = updated;
        assert_eq!(owner.sockets().usage().current(), 2);
    }
    assert_eq!(owner.sockets().usage().peak(), 3);
    owner.stop(StopReason::Deadline).unwrap();
    assert_eq!(owner.sockets().usage().current(), 0);
}

mod supervised {
    use super::{Mode, ReplaceError, StopReason, open, packet, peer, read};
    use awg_proxy_rust::failover::watchdog::{Activity, Decision};
    use awg_proxy_rust::runtime::fixed::Discarded;
    use awg_proxy_rust::runtime::supervised::{Supervised, Update};
    use awg_proxy_rust::transport::{Endpoint, Transmit};
    use std::io::ErrorKind;
    use std::time::{Duration, Instant};

    const INIT: Activity = Activity {
        initiation: true,
        client_sent: true,
        remote_replied: false,
    };

    fn unused(_: Decision) -> Option<Endpoint> {
        panic!("no candidate selection expected")
    }

    #[test]
    fn one_sample_per_interval_and_one_change_per_generation() {
        let (client, local) = peer();
        let (_old, first) = peer();
        let (new, second) = peer();
        let owner = open(local, first, Mode::Normal, 0).unwrap();
        let epoch = owner.remote_epoch().unwrap();
        let (listener, _) = owner.addresses().unwrap();
        let start = Instant::now();
        let at = |sec| start + Duration::from_secs(sec);
        let mut service = Supervised::new(owner, 60, true, start).unwrap();
        for (sec, update) in [
            (0, Update::Early),
            (5, Update::Hold),
            (4, Update::Early),
            (10, Update::Hold),
        ] {
            assert_eq!(service.observe(&epoch, at(sec), INIT, unused), Ok(update));
        }
        let retry = Decision::RetryPort {
            reset_family: false,
        };
        assert_eq!(
            service.observe(&epoch, at(15), INIT, |_| None),
            Ok(Update::AwaitingCandidate(retry))
        );
        assert_eq!(
            service.observe(&epoch, at(19), INIT, unused),
            Ok(Update::Early)
        );
        assert_eq!(
            service.observe(&epoch, at(20), INIT, |d| {
                assert_eq!(d, retry);
                Some(second)
            }),
            Ok(Update::Replaced(
                retry,
                Discarded {
                    outbound: 0,
                    inbound: 0
                }
            ))
        );
        assert_eq!(
            service.observe(&epoch, at(25), INIT, unused),
            Err(ReplaceError::Stale)
        );
        let current = service.adapter().remote_epoch().unwrap();
        assert_eq!(
            service.observe(&current, at(25), INIT, unused),
            Ok(Update::Hold)
        );
        let (front, back) = service.adapter().addresses().unwrap();
        assert_eq!(front, listener);
        client.send_to(&packet(4, 64, 17), front).unwrap();
        let limit = Instant::now() + Duration::from_secs(2);
        while !matches!(
            service.step().unwrap().io.outbound.transmit,
            Transmit::Sent(_)
        ) {
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
        assert_eq!(read(&new, back).len(), 80);
        service.stop(StopReason::Requested).unwrap();
        assert_eq!(
            service.observe(&current, at(30), INIT, unused),
            Err(ReplaceError::Stopped)
        );
        assert!(service.step().is_none());
        assert_eq!(service.adapter().sockets().usage().current(), 0);
    }

    #[test]
    fn reply_after_bind_failure_cancels_retry_and_a_later_attempt_can_succeed() {
        let (_client, local) = peer();
        let (_old, first) = peer();
        let (_new, second) = peer();
        let owner = open(local, first, Mode::Reverse, 0).unwrap();
        let before = owner.addresses().unwrap();
        let epoch = owner.remote_epoch().unwrap();
        let start = Instant::now();
        let at = |sec| start + Duration::from_secs(sec);
        let mut service = Supervised::new(owner, 5, false, start).unwrap();
        let busy = Endpoint {
            bind: second.peer,
            ..second
        };
        assert_eq!(
            service.observe(&epoch, at(5), INIT, |_| Some(busy)),
            Err(ReplaceError::Transport(ErrorKind::AddrInUse))
        );
        assert_eq!(service.adapter().addresses().unwrap(), before);
        let reply = Activity {
            remote_replied: true,
            ..Activity::default()
        };
        assert_eq!(
            service.observe(&epoch, at(10), reply, unused),
            Ok(Update::Hold)
        );
        assert_eq!(
            service.observe(&epoch, at(500), Activity::default(), unused),
            Ok(Update::Hold)
        );
        assert_eq!(
            service.observe(&epoch, at(505), INIT, |_| Some(busy)),
            Err(ReplaceError::Transport(ErrorKind::AddrInUse))
        );
        assert!(matches!(
            service.observe(&epoch, at(510), Activity::default(), |_| Some(second)),
            Ok(Update::Replaced(Decision::Reconnect, _))
        ));
        assert_eq!(service.adapter().sockets().usage().current(), 2);
    }

    #[test]
    fn stopped_owner_cannot_be_restarted_with_a_fresh_watchdog() {
        let (_client, local) = peer();
        let (_old, first) = peer();
        let mut owner = open(local, first, Mode::Normal, 0).unwrap();
        owner.stop(StopReason::Requested).unwrap();
        assert!(Supervised::new(owner, 60, true, Instant::now()).is_none());
    }
}

mod refresh {
    use super::{Mode, StopReason, open, packet, peer, read};
    use awg_proxy_rust::config::general::GeneralConfig;
    use awg_proxy_rust::config::input::ConfigInput;
    use awg_proxy_rust::dns::{Candidates, LookupError};
    use awg_proxy_rust::failover::watchdog::{Activity, Decision};
    use awg_proxy_rust::runtime::fixed::ReplaceError;
    use awg_proxy_rust::runtime::refresh::RefreshStatus as Status;
    use awg_proxy_rust::runtime::supervised::{Supervised, Update};
    use awg_proxy_rust::transport::{Endpoint, Transmit};
    use std::collections::BTreeMap;
    use std::net::{SocketAddr, UdpSocket};
    use std::time::{Duration, Instant};

    const TIMEOUT: Duration = Duration::from_secs(3);

    fn config(host: &str, port: u16, seconds: i32) -> GeneralConfig {
        let values = BTreeMap::from([
            ("AWG_LISTEN".into(), ":51820".into()),
            ("AWG_REMOTE".into(), format!("{host}:{port}")),
            ("AWG_DNS_REFRESH".into(), seconds.to_string()),
        ]);
        GeneralConfig::parse(&ConfigInput::new(&values)).unwrap()
    }

    fn previous(new: Endpoint) -> (UdpSocket, Endpoint) {
        let address = SocketAddr::from(([127, 0, 0, 2], new.peer.port()));
        let socket = UdpSocket::bind(address).unwrap();
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        (
            socket,
            Endpoint {
                peer: address,
                ..new
            },
        )
    }

    fn finish(
        service: &mut Supervised,
        now: Instant,
        mut choose: impl FnMut(Candidates) -> Option<Endpoint>,
    ) -> Status {
        let limit = Instant::now() + TIMEOUT;
        loop {
            let (status, poll) = service.step_with_dns(now, &mut choose);
            assert!(poll.is_some());
            if status != Status::Resolving {
                return status;
            }
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
    }

    fn unexpected(_: Candidates) -> Option<Endpoint> {
        panic!("no handoff expected")
    }

    #[test]
    fn two_absences_move_live_traffic_and_leave_the_listener_intact() {
        let (client, local) = peer();
        let (new, approved) = peer();
        let (old, first) = previous(approved);
        let adapter = open(local, first, Mode::Normal, 0).unwrap();
        let (front, back) = adapter.addresses().unwrap();
        let epoch = adapter.remote_epoch().unwrap();
        let start = Instant::now();
        let at = |sec| start + Duration::from_secs(sec);
        let mut service = Supervised::new(adapter, 60, false, start).unwrap();
        let host = config("localhost", approved.peer.port(), 12);
        assert!(service.enable_dns(&host, TIMEOUT, start).unwrap());
        assert_eq!(
            service.enable_dns(&host, TIMEOUT, start),
            Err(LookupError::Busy)
        );
        assert_eq!(service.step_with_dns(at(9), unexpected).0, Status::Idle);
        let native = packet(4, 64, 17);
        client.send_to(&native, front).unwrap();
        let (status, poll) = service.step_with_dns(at(10), unexpected);
        assert_eq!(status, Status::Resolving);
        assert_eq!(poll.unwrap().io.outbound.transmit, Transmit::Sent(80));
        assert_eq!(read(&old, back).len(), 80);
        assert_eq!(
            finish(&mut service, at(10), unexpected),
            Status::FirstAbsence
        );
        assert_eq!(service.adapter().addresses().unwrap(), (front, back));
        let changed = finish(&mut service, at(20), |c| {
            assert_eq!(c.v4, Some(approved.peer));
            Some(approved)
        });
        assert!(matches!(changed, Status::Replaced(_)));
        let (same, fresh) = service.adapter().addresses().unwrap();
        assert_eq!(same, front);
        assert_ne!(back, fresh);
        assert_eq!(
            service.observe(&epoch, at(25), Activity::default(), |_| None),
            Err(ReplaceError::Stale)
        );
        client.send_to(&native, front).unwrap();
        let (_, poll) = service.step_with_dns(at(25), unexpected);
        assert_eq!(poll.unwrap().io.outbound.transmit, Transmit::Sent(80));
        let wire = read(&new, fresh);
        new.send_to(&wire, fresh).unwrap();
        let (_, poll) = service.step_with_dns(at(25), unexpected);
        assert_eq!(poll.unwrap().io.inbound.transmit, Transmit::Sent(64));
        assert_eq!(read(&client, same), native);
        assert_eq!(finish(&mut service, at(30), unexpected), Status::Current);
        assert_eq!(service.adapter().sockets().usage().current(), 2);
    }

    #[test]
    fn late_answer_and_failed_or_unauthorized_changes_cannot_steal_a_route() {
        let (_client, local) = peer();
        let (_new, approved) = peer();
        let (_old, first) = previous(approved);
        let adapter = open(local, first, Mode::Normal, 0).unwrap();
        let before = adapter.addresses().unwrap();
        let start = Instant::now();
        let at = |sec| start + Duration::from_secs(sec);
        let mut service = Supervised::new(adapter, 60, false, start).unwrap();
        let host = config("localhost", approved.peer.port(), 1);
        service.enable_dns(&host, TIMEOUT, start).unwrap();
        assert_eq!(
            finish(&mut service, at(5), unexpected),
            Status::FirstAbsence
        );
        assert_eq!(
            service.step_with_dns(at(10), unexpected).0,
            Status::Resolving
        );
        assert_eq!(
            service.step_with_dns(at(13), unexpected).0,
            Status::LookupFailed(LookupError::Deadline)
        );
        let mut seconds = 15;
        let limit = Instant::now() + TIMEOUT;
        loop {
            match finish(&mut service, at(seconds), |_| Some(first)) {
                Status::LookupFailed(LookupError::Busy) => {
                    assert!(Instant::now() < limit);
                    seconds += 5;
                    std::thread::yield_now();
                }
                Status::Declined => break,
                other => panic!("expected rejection, received {other:?}"),
            }
        }
        assert_eq!(
            finish(&mut service, at(seconds + 5), unexpected),
            Status::FirstAbsence
        );
        let occupied = Endpoint {
            bind: approved.peer,
            ..approved
        };
        assert_eq!(
            finish(&mut service, at(seconds + 10), |_| Some(occupied)),
            Status::HandoffFailed(ReplaceError::Transport(std::io::ErrorKind::AddrInUse))
        );
        assert_eq!(service.adapter().addresses().unwrap(), before);
        assert_eq!(service.adapter().sockets().usage().current(), 2);
    }

    #[test]
    fn reconnect_takes_priority_over_inflight_dns_and_stop_cancels_both() {
        let (_client, local) = peer();
        let (_new, approved) = peer();
        let (_old, first) = previous(approved);
        let adapter = open(local, first, Mode::Normal, 0).unwrap();
        let epoch = adapter.remote_epoch().unwrap();
        let start = Instant::now();
        let at = |sec| start + Duration::from_secs(sec);
        let mut service = Supervised::new(adapter, 5, false, start).unwrap();
        let mut cfg = config("localhost", approved.peer.port(), 0);
        assert!(!service.enable_dns(&cfg, TIMEOUT, start).unwrap());
        let literal = config("127.0.0.1", approved.peer.port(), 5);
        assert!(!service.enable_dns(&literal, TIMEOUT, start).unwrap());
        cfg.dns_refresh_seconds = 5;
        cfg.dns_server = Some("127.0.0.1".parse().unwrap());
        assert_eq!(
            service.enable_dns(&cfg, TIMEOUT, start),
            Err(LookupError::InvalidEndpoint)
        );
        cfg.dns_server = None;
        assert_eq!(
            service.enable_dns(&cfg, Duration::ZERO, start),
            Err(LookupError::Deadline)
        );
        assert!(service.enable_dns(&cfg, TIMEOUT, start).unwrap());
        assert_eq!(
            service.step_with_dns(at(5), unexpected).0,
            Status::Resolving
        );
        let init = Activity {
            initiation: true,
            ..Activity::default()
        };
        assert_eq!(
            service.observe(&epoch, at(5), init, |_| None),
            Ok(Update::AwaitingCandidate(Decision::Reconnect))
        );
        assert_eq!(service.step_with_dns(at(10), unexpected).0, Status::Idle);
        assert!(matches!(
            service.observe(&epoch, at(10), init, |_| Some(approved)),
            Ok(Update::Replaced(Decision::Reconnect, _))
        ));
        assert_eq!(service.step_with_dns(at(10), unexpected).0, Status::Idle);
        service.stop(StopReason::Deadline).unwrap();
        let (status, io) = service.step_with_dns(at(60), unexpected);
        assert_eq!(status, Status::Disabled);
        assert!(io.is_none());
        assert_eq!(service.adapter().sockets().usage().current(), 0);
    }
}
