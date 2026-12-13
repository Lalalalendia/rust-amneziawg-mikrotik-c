use super::{active_sample, chain, packet, pair, peer, profiles, read};
use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::failover::watchdog::{Activity, Decision};
use awg_proxy_rust::runtime::fixed::{FixedAdapter, ReplaceError};
use awg_proxy_rust::runtime::lifecycle::StopReason;
use awg_proxy_rust::runtime::refresh::RefreshStatus;
use awg_proxy_rust::runtime::supervised::{Supervised, Update};
use awg_proxy_rust::transport::Endpoint;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

fn open(local: Endpoint, remote: Endpoint, now: Instant) -> Supervised {
    let owner =
        FixedAdapter::bind_fallback(pair(local, remote), &profiles(&chain(2), Mode::Normal))
            .unwrap();
    Supervised::new_verified_fallback(owner, 60, 5, false, now).unwrap()
}

fn step(
    service: &mut Supervised,
    now: Instant,
    approve: impl FnMut(u8, SocketAddr, &[u8]) -> bool,
) -> RefreshStatus {
    let (status, poll) = service.step_with_verified_recovery(now, |_| None, |_, _| false, approve);
    assert!(poll.is_some());
    status
}

fn start_trial(service: &mut Supervised, now: Instant, stage: u8, endpoint: Endpoint) {
    let epoch = service.adapter().remote_epoch().unwrap();
    assert_eq!(
        service.observe(&epoch, now, active_sample(), |decision| {
            assert_eq!(decision, Decision::SwitchProfile(stage));
            Some(endpoint)
        }),
        Ok(Update::Probing(Decision::SwitchProfile(stage)))
    );
    assert_eq!(service.adapter().sockets().usage().current(), 3);
}

fn deny(_: u8, _: SocketAddr, _: &[u8]) -> bool {
    false
}

fn empty(socket: &UdpSocket) {
    socket.set_nonblocking(true).unwrap();
    assert_eq!(
        socket.recv(&mut [0; 1]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    socket.set_nonblocking(false).unwrap();
}

#[test]
fn candidate_codec_and_correlated_approval_precede_handoff() {
    let (client, local) = peer();
    let (old, first) = peer();
    let (backup, second) = peer();
    let start = Instant::now();
    let mut service = open(local, first, start);
    let epoch = service.adapter().remote_epoch().unwrap();
    let (front, back) = service.adapter().addresses().unwrap();
    let now = start + Duration::from_secs(5);
    start_trial(&mut service, now, 1, second);
    let data = packet(4, 96, 17);
    client.send_to(&data, front).unwrap();
    assert_eq!(step(&mut service, now, deny), RefreshStatus::ProfileProbing);
    let wire = read(&old, back);
    assert_eq!(wire[..4], 104_u32.to_le_bytes());
    empty(&backup);

    let init = packet(1, 148, 17);
    client.send_to(&init, front).unwrap();
    assert_eq!(step(&mut service, now, deny), RefreshStatus::ProfileProbing);
    assert_eq!(read(&old, back)[..4], 101_u32.to_le_bytes());
    let mut wire = [0; 1500];
    let (length, spare) = backup.recv_from(&mut wire).unwrap();
    assert_eq!(length, 148);
    assert_eq!(wire[..4], 201_u32.to_le_bytes());
    assert_eq!(service.adapter().active_profile(), Some(0));
    assert_eq!(service.adapter().addresses().unwrap(), (front, back));

    let cookie = packet(3, 64, 34);
    let mut candidate = cookie.clone();
    candidate[..4].copy_from_slice(&103_u32.to_le_bytes());
    backup.send_to(&candidate, spare).unwrap();
    assert_eq!(
        step(&mut service, now, |_, _, _| panic!("wrong codec")),
        RefreshStatus::ProfileProbing
    );
    candidate[..4].copy_from_slice(&203_u32.to_le_bytes());
    candidate[4] ^= 1;
    backup.send_to(&candidate, spare).unwrap();
    assert_eq!(
        step(&mut service, now, |_, _, _| panic!("wrong receiver")),
        RefreshStatus::ProfileProbing
    );
    candidate[4] ^= 1;
    backup.send_to(&candidate, spare).unwrap();
    assert_eq!(step(&mut service, now, deny), RefreshStatus::ProfileProbing);
    empty(&client);
    backup.send_to(&candidate, spare).unwrap();
    assert!(matches!(
        step(&mut service, now, |stage, addr, native| {
            stage == 1 && addr == second.peer && native == cookie
        }),
        RefreshStatus::ProfileReplaced(_)
    ));
    assert_eq!(service.adapter().active_profile(), Some(1));
    assert_eq!(service.adapter().addresses().unwrap(), (front, spare));
    assert_eq!(read(&client, front), cookie);
    assert_eq!(service.adapter().sockets().usage().current(), 2);
    assert_eq!(
        service.observe(&epoch, now, Activity::default(), |_| None),
        Err(ReplaceError::Stale)
    );
}

#[test]
fn expired_trial_preserves_active_route_and_advances_candidate_only() {
    let (client, local) = peer();
    let (old, first) = peer();
    let (_backup, second) = peer();
    let start = Instant::now();
    let mut service = open(local, first, start);
    let (front, back) = service.adapter().addresses().unwrap();
    let now = start + Duration::from_secs(5);
    start_trial(&mut service, now, 1, second);
    let expiry = now + Duration::from_secs(15);
    assert_eq!(
        step(&mut service, expiry, deny),
        RefreshStatus::ProfileExpired
    );
    assert_eq!(service.adapter().active_profile(), Some(0));
    assert_eq!(service.adapter().addresses().unwrap(), (front, back));
    assert_eq!(service.adapter().sockets().usage().current(), 2);
    client.send_to(&packet(4, 96, 17), front).unwrap();
    step(&mut service, expiry, deny);
    assert_eq!(read(&old, back)[..4], 104_u32.to_le_bytes());
    start_trial(&mut service, expiry + Duration::from_secs(5), 2, second);
    service.stop(StopReason::Requested).unwrap();
    assert_eq!(service.adapter().sockets().usage().current(), 0);
    assert_eq!(service.adapter().sockets().usage().peak(), 3);
}

#[test]
fn authorized_old_reply_cancels_trial_before_commit() {
    let (_client, local) = peer();
    let (_old, first) = peer();
    let (_backup, second) = peer();
    let start = Instant::now();
    let mut service = open(local, first, start);
    let epoch = service.adapter().remote_epoch().unwrap();
    let original = service.adapter().addresses().unwrap();
    let now = start + Duration::from_secs(5);
    start_trial(&mut service, now, 1, second);
    assert_eq!(
        service.observe(
            &epoch,
            now + Duration::from_secs(5),
            Activity {
                remote_replied: true,
                ..Activity::default()
            },
            |_| panic!("old route answered"),
        ),
        Ok(Update::Hold)
    );
    assert_eq!(service.adapter().active_profile(), Some(0));
    assert_eq!(service.adapter().addresses().unwrap(), original);
    assert_eq!(service.adapter().sockets().usage().current(), 2);
}
