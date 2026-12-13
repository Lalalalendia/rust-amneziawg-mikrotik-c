use std::io::ErrorKind;
use std::net::{Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use awg_proxy_rust::config::general::{GeneralConfig, Mode};
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::dns::Candidates;
use awg_proxy_rust::protocol::wire::WireProfile;
use awg_proxy_rust::runtime::fixed::StartError;
use awg_proxy_rust::runtime::fixed::family::{DialStatus as Status, FamilyDial};
use awg_proxy_rust::runtime::lifecycle::StopReason;
use awg_proxy_rust::transport::Endpoint;

use super::{packet, pair, peer, profiles, read, send, settings};

fn endpoints() -> (UdpSocket, Endpoint, UdpSocket, Endpoint) {
    for _ in 0..16 {
        let (v4, first) = peer();
        let other = SocketAddr::from((Ipv6Addr::LOCALHOST, first.peer.port()));
        match UdpSocket::bind(other) {
            Ok(v6) => {
                v6.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                return (
                    v4,
                    first,
                    v6,
                    Endpoint {
                        bind: SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
                        peer: other,
                    },
                );
            }
            Err(error) if error.kind() == ErrorKind::AddrInUse => continue,
            Err(error) => panic!("IPv6 loopback is required: {error}"),
        }
    }
    panic!("cannot reserve a common port");
}

fn dial(
    local: Endpoint,
    primary: Endpoint,
    alternate: Endpoint,
    delay: i32,
    now: Instant,
) -> Result<FamilyDial, StartError> {
    configured(local, primary, alternate, delay, now, None)
}

fn configured(
    local: Endpoint,
    primary: Endpoint,
    alternate: Endpoint,
    delay: i32,
    now: Instant,
    recovery: Option<(i32, bool)>,
) -> Result<FamilyDial, StartError> {
    let mut values = settings(0);
    values.insert("AWG_LISTEN".into(), ":51820".into());
    values.insert(
        "AWG_REMOTE".into(),
        format!("localhost:{}", primary.peer.port()),
    );
    values.insert("AWG_HE_DELAY".into(), delay.to_string());
    let bind = if let Some((timeout, multi)) = recovery {
        values.insert("AWG_TIMEOUT".into(), timeout.to_string());
        if multi {
            let other = if primary.peer.port() == 1 { 2 } else { 1 };
            values.insert(
                "AWG_REMOTE".into(),
                format!("localhost:{},{}", primary.peer.port(), other),
            );
        }
        FamilyDial::bind_recovering
    } else {
        FamilyDial::bind
    };
    let config = GeneralConfig::parse(&ConfigInput::new(&values)).unwrap();
    let (a, b) = if primary.peer.is_ipv4() {
        (primary, alternate)
    } else {
        (alternate, primary)
    };
    let records = Candidates {
        v4: Some(a.peer),
        v6: Some(b.peer),
        current_present: false,
    };
    bind(
        pair(local, primary),
        &profiles(&values, Mode::Normal),
        &config,
        records,
        alternate,
        now,
    )
}

fn response(native: &[u8]) -> Vec<u8> {
    let values = settings(0);
    let codec = WireProfile::new(&profiles(&values, Mode::Reverse), Mode::Reverse, 0).unwrap();
    let mut bytes = vec![0; 1500];
    let frame = codec.encode(native, &mut bytes, 500).unwrap();
    bytes.truncate(frame.length);
    bytes
}

fn unexpected(_: SocketAddr, _: &[u8]) -> bool {
    panic!("unrelated datagram reached the approval policy")
}

fn empty(socket: &UdpSocket) {
    socket.set_nonblocking(true).unwrap();
    assert_eq!(
        socket.recv(&mut [0; 1]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    socket.set_nonblocking(false).unwrap();
}

fn receive(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut bytes = vec![0; 1501];
    let (n, from) = socket.recv_from(&mut bytes).unwrap();
    bytes.truncate(n);
    (bytes, from)
}

#[test]
fn silent_v4_delayed_v6_keeps_the_winning_socket_and_reply() {
    let (client, local) = peer();
    let (v4, a, v6, b) = endpoints();
    let start = Instant::now();
    let mut trial = dial(local, a, b, 250, start).unwrap();
    let (listener, first) = trial.addresses().unwrap();
    assert_eq!(trial.poll(start, unexpected).unwrap(), Status::Waiting);
    client.send_to(&packet(1, 148, 17), listener).unwrap();
    assert_eq!(trial.poll(start, unexpected).unwrap(), Status::Waiting);
    let frame = read(&v4, first);
    let before = start + Duration::from_millis(249);
    assert_eq!(trial.poll(before, unexpected).unwrap(), Status::Waiting);
    empty(&v6);
    let now = start + Duration::from_millis(250);
    assert_eq!(trial.poll(now, unexpected).unwrap(), Status::Waiting);
    let (copy, second) = receive(&v6);
    assert_eq!(copy, frame);
    let reply = packet(2, 92, 34);
    v6.send_to(&response(&reply), second).unwrap();
    assert_eq!(
        trial
            .poll(now, |from, data| from == b.peer && data == reply)
            .unwrap(),
        Status::Alternate
    );
    assert_eq!(trial.poll(now, unexpected).unwrap(), Status::Alternate);
    let mut adapter = trial.into_adapter().unwrap();
    assert_eq!(adapter.addresses().unwrap(), (listener, second));
    assert_eq!(adapter.sockets().usage().current(), 2);
    send(&mut adapter, false);
    assert_eq!(read(&client, listener), reply);
    client.send_to(&packet(4, 32, 17), listener).unwrap();
    send(&mut adapter, true);
    assert!(!read(&v6, second).is_empty());
    empty(&v4);
    adapter.stop(StopReason::Requested).unwrap();
    assert_eq!(adapter.sockets().usage().current(), 0);
}

#[test]
fn v6_can_win_before_any_copy_and_the_callback_can_decline() {
    let (client, local) = peer();
    let (v4, a, v6, b) = endpoints();
    let now = Instant::now();
    let mut trial = dial(local, b, a, 300, now).unwrap();
    let (listener, first) = trial.addresses().unwrap();
    client.send_to(&packet(1, 148, 17), listener).unwrap();
    assert_eq!(trial.poll(now, unexpected).unwrap(), Status::Waiting);
    read(&v6, first);
    let mut wrong = packet(2, 92, 34);
    wrong[8] ^= 1;
    let reply = packet(2, 92, 34);
    for bytes in [
        vec![0; 1501],
        vec![1; 7],
        response(&wrong),
        response(&packet(4, 32, 34)),
    ] {
        v6.send_to(&bytes, first).unwrap();
        assert_eq!(trial.poll(now, unexpected).unwrap(), Status::Waiting);
    }
    v6.send_to(&response(&reply), first).unwrap();
    assert_eq!(trial.poll(now, |_, _| false).unwrap(), Status::Waiting);
    assert_eq!(trial.poll(now, unexpected).unwrap(), Status::Waiting);
    v6.send_to(&response(&reply), first).unwrap();
    assert_eq!(
        trial
            .poll(now, |addr, bytes| addr == b.peer && bytes == reply)
            .unwrap(),
        Status::Primary
    );
    let mut adapter = trial.into_adapter().unwrap();
    assert_eq!(adapter.addresses().unwrap(), (listener, first));
    send(&mut adapter, false);
    assert_eq!(read(&client, listener), reply);
    empty(&v4);
}

#[test]
fn zero_delay_has_a_retry_floor_and_silence_never_selects_a_winner() {
    let (client, local) = peer();
    let (v4, a, v6, b) = endpoints();
    let now = Instant::now();
    let mut trial = dial(local, b, a, 0, now).unwrap();
    let (listener, first) = trial.addresses().unwrap();
    client.send_to(&packet(1, 148, 17), listener).unwrap();
    trial.poll(now, unexpected).unwrap();
    let original = read(&v6, first);
    let (wire, second) = receive(&v4);
    assert_eq!(wire, original);
    for millis in [0, 1, 200, 99, 249] {
        let at = now + Duration::from_millis(millis);
        assert_eq!(trial.poll(at, unexpected).unwrap(), Status::Waiting);
    }
    empty(&v4);
    for millis in [250, 14999] {
        let at = now + Duration::from_millis(millis);
        assert_eq!(trial.poll(at, unexpected).unwrap(), Status::Waiting);
        assert_eq!(read(&v4, second), original);
        empty(&v4);
    }
    v4.send_to(&response(&packet(2, 92, 34)), second).unwrap();
    let end = now + Duration::from_secs(15);
    assert_eq!(trial.poll(end, unexpected).unwrap(), Status::TimedOut);
    empty(&v4);
    let adapter = trial.into_adapter().unwrap();
    assert_eq!(adapter.addresses().unwrap(), (listener, first));
    assert_eq!(adapter.sockets().usage().current(), 2);
}

#[test]
fn other_traffic_is_never_copied_and_survives_startup() {
    let (client, local) = peer();
    let (v4, a, v6, b) = endpoints();
    let now = Instant::now();
    let mut trial = dial(local, a, b, 0, now).unwrap();
    let (listener, first) = trial.addresses().unwrap();
    client.send_to(&packet(4, 32, 17), listener).unwrap();
    assert_eq!(trial.poll(now, unexpected).unwrap(), Status::OtherTraffic);
    let mut adapter = trial.into_adapter().unwrap();
    send(&mut adapter, true);
    assert!(!read(&v4, first).is_empty());
    empty(&v6);
}

#[test]
fn no_startup_packet_cancel_and_busy_alt_leave_two_reservations() {
    let (_client, local) = peer();
    let (_v4, a, _v6, b) = endpoints();
    let now = Instant::now();
    let mut idle = dial(local, a, b, 20, now).unwrap();
    assert_eq!(
        idle.poll(now + Duration::from_secs(15), unexpected)
            .unwrap(),
        Status::TimedOut
    );
    let cancel = dial(local, a, b, 20, now).unwrap();
    let mut busy = dial(local, a, Endpoint { bind: b.peer, ..b }, 20, now).unwrap();
    assert_eq!(
        busy.poll(now, unexpected).unwrap(),
        Status::Unavailable(ErrorKind::AddrInUse)
    );
    for trial in [idle, cancel, busy] {
        let addresses = trial.addresses().unwrap();
        let adapter = trial.into_adapter().unwrap();
        assert_eq!(adapter.addresses().unwrap(), addresses);
        assert_eq!(adapter.sockets().usage().current(), 2);
    }
    let (_, mut wrong) = peer();
    wrong.peer.set_port(b.peer.port());
    assert!(matches!(
        dial(local, a, wrong, 20, now),
        Err(StartError::Transport(ErrorKind::InvalidInput))
    ));
}

#[test]
fn unavailable_preferred_bind_can_use_the_other_family_without_claiming_a_reply() {
    let (client, local) = peer();
    let (v4, a, _v6, b) = endpoints();
    let now = Instant::now();
    let mut trial = dial(local, Endpoint { bind: b.peer, ..b }, a, 300, now).unwrap();
    assert_eq!(
        trial.poll(now, unexpected).unwrap(),
        Status::PrimaryUnavailable(ErrorKind::AddrInUse)
    );
    let mut adapter = trial.into_adapter().unwrap();
    let (listener, selected) = adapter.addresses().unwrap();
    assert!(selected.is_ipv4());
    client.send_to(&packet(1, 148, 17), listener).unwrap();
    send(&mut adapter, true);
    assert!(!read(&v4, selected).is_empty());
    assert_eq!(adapter.sockets().usage().current(), 2);
}

#[test]
fn v4_cookie_can_win_after_a_lost_copy_but_a_tie_prefers_the_first_socket() {
    let (client, local) = peer();
    let (v4, a, v6, b) = endpoints();
    let now = Instant::now();
    for tie in [false, true] {
        let mut trial = dial(local, b, a, 0, now).unwrap();
        let (listener, first) = trial.addresses().unwrap();
        client.send_to(&packet(1, 148, 17), listener).unwrap();
        trial.poll(now, unexpected).unwrap();
        let original = read(&v6, first);
        let (copy, second) = receive(&v4);
        assert_eq!(copy, original);
        let retry = now + Duration::from_secs(1);
        trial.poll(retry, unexpected).unwrap();
        assert_eq!(read(&v4, second), original);
        let cookie = packet(3, 64, 34);
        let reply = response(&cookie);
        v4.send_to(&reply, second).unwrap();
        if tie {
            v6.send_to(&reply, first).unwrap();
        }
        let status = trial.poll(retry, |_, data| data == cookie).unwrap();
        assert_eq!(
            status,
            if tie {
                Status::Primary
            } else {
                Status::Alternate
            }
        );
        let mut adapter = trial.into_adapter().unwrap();
        assert_eq!(
            adapter.addresses().unwrap().1,
            if tie { first } else { second }
        );
        send(&mut adapter, false);
        assert_eq!(read(&client, listener), cookie);
    }
}

#[test]
fn late_reply_at_eighteen_seconds_preserves_primary_traffic_then_moves_all_forty_packets() {
    let (client, local) = peer();
    let (v4, a, v6, b) = endpoints();
    let start = Instant::now();
    let mut trial = configured(local, a, b, 200, start, Some((60, false))).unwrap();
    let (listener, primary) = trial.addresses().unwrap();
    client.send_to(&packet(1, 148, 17), listener).unwrap();
    trial.poll(start, unexpected).unwrap();
    let original = read(&v4, primary);
    let at = |ms| start + Duration::from_millis(ms);
    trial.poll(at(200), unexpected).unwrap();
    let (copy, alternate) = receive(&v6);
    assert_eq!(copy, original);
    trial.poll(at(14999), unexpected).unwrap();
    assert_eq!(read(&v6, alternate), original);
    let data = packet(4, 200, 17);
    for millis in [15000, 15199, 15398] {
        client.send_to(&data, listener).unwrap();
        assert_eq!(trial.poll(at(millis), unexpected).unwrap(), Status::Waiting);
        assert_eq!(read(&v4, primary).len(), 216);
        empty(&v6);
    }
    trial.poll(at(15399), unexpected).unwrap();
    assert_eq!(read(&v6, alternate), original);
    trial.poll(at(18000), unexpected).unwrap();
    assert_eq!(read(&v6, alternate), original);
    empty(&v6);
    let reply = packet(2, 92, 34);
    v6.send_to(&response(&reply), alternate).unwrap();
    assert_eq!(
        trial
            .poll(at(18001), |addr, bytes| addr == b.peer && bytes == reply)
            .unwrap(),
        Status::Alternate
    );
    let mut adapter = trial.into_adapter().unwrap();
    send(&mut adapter, false);
    assert_eq!(read(&client, listener), reply);
    for _ in 0..40 {
        client.send_to(&data, listener).unwrap();
        send(&mut adapter, true);
        assert_eq!(read(&v6, alternate).len(), 216);
    }
    empty(&v4);
    assert_eq!(adapter.sockets().usage().current(), 2);
}

#[test]
fn latest_initiation_replaces_the_copy_and_invalidates_the_old_response() {
    let (client, local) = peer();
    let (v4, a, v6, b) = endpoints();
    let start = Instant::now();
    let mut trial = configured(local, a, b, 100, start, Some((60, false))).unwrap();
    let (listener, primary) = trial.addresses().unwrap();
    let mut init = packet(1, 148, 17);
    let at = |ms| start + Duration::from_millis(ms);
    client.send_to(&init, listener).unwrap();
    trial.poll(start, unexpected).unwrap();
    let old = read(&v4, primary);
    trial.poll(at(100), unexpected).unwrap();
    let (copy, alternate) = receive(&v6);
    assert_eq!(copy, old);
    init[4] ^= 1;
    client.send_to(&init, listener).unwrap();
    trial.poll(at(15000), unexpected).unwrap();
    let new_frame = read(&v4, primary);
    assert_ne!(new_frame, old);
    client.send_to(&[1, 2], listener).unwrap();
    trial.poll(at(15099), unexpected).unwrap();
    empty(&v4);
    empty(&v6);
    trial.poll(at(15100), unexpected).unwrap();
    assert_eq!(read(&v6, alternate), new_frame);
    let mut cookie = packet(3, 64, 34);
    v6.send_to(&response(&cookie), alternate).unwrap();
    assert_eq!(trial.poll(at(15101), unexpected).unwrap(), Status::Waiting);
    cookie[4] ^= 1;
    v6.send_to(&response(&cookie), alternate).unwrap();
    assert_eq!(
        trial.poll(at(15102), |_, bytes| bytes == cookie).unwrap(),
        Status::Alternate
    );
    let mut adapter = trial.into_adapter().unwrap();
    send(&mut adapter, false);
    assert_eq!(read(&client, listener), cookie);
}

#[test]
fn idle_recovery_port_retry_and_watchdog_each_bound_the_comparison() {
    let (client, local) = peer();
    let (v4, a, v6, b) = endpoints();
    let start = Instant::now();
    for (timeout, multi, active, seconds) in [
        (0, false, true, 180),
        (-1, false, true, 180),
        (60, false, false, 15),
        (60, true, true, 15),
        (1, false, true, 5),
        (29, false, true, 25),
    ] {
        let mut trial = configured(local, a, b, 0, start, Some((timeout, multi))).unwrap();
        let (listener, primary) = trial.addresses().unwrap();
        if active {
            client.send_to(&packet(1, 148, 17), listener).unwrap();
            trial.poll(start, unexpected).unwrap();
            let original = read(&v4, primary);
            assert_eq!(receive(&v6).0, original);
        }
        let end = start + Duration::from_secs(seconds);
        assert_eq!(
            trial
                .poll(end - Duration::from_millis(1), unexpected)
                .unwrap(),
            Status::Waiting
        );
        if active {
            receive(&v6);
        }
        assert_eq!(trial.poll(end, unexpected).unwrap(), Status::TimedOut);
        empty(&v6);
        let adapter = trial.into_adapter().unwrap();
        assert_eq!(adapter.addresses().unwrap(), (listener, primary));
        assert_eq!(adapter.sockets().usage().current(), 2);
    }
}

#[test]
fn long_silence_caps_retry_spacing_at_five_seconds_without_catch_up() {
    let (client, local) = peer();
    let (v4, a, v6, b) = endpoints();
    let start = Instant::now();
    let mut trial = configured(local, a, b, 0, start, Some((180, false))).unwrap();
    let (listener, primary) = trial.addresses().unwrap();
    client.send_to(&packet(1, 148, 17), listener).unwrap();
    trial.poll(start, unexpected).unwrap();
    let original = read(&v4, primary);
    let (_, alternate) = receive(&v6);
    for millis in [75000, 80000, 150000] {
        let now = start + Duration::from_millis(millis);
        trial.poll(now, unexpected).unwrap();
        assert_eq!(read(&v6, alternate), original);
        empty(&v6);
        trial
            .poll(now + Duration::from_millis(4999), unexpected)
            .unwrap();
        empty(&v6);
    }
    let cookie = packet(3, 64, 34);
    v4.send_to(&response(&cookie), primary).unwrap();
    let verdict = trial
        .poll(start + Duration::from_secs(155), |_, bytes| bytes == cookie)
        .unwrap();
    assert_eq!(verdict, Status::Primary);
    empty(&v6);
    let mut adapter = trial.into_adapter().unwrap();
    send(&mut adapter, false);
    assert_eq!(read(&client, listener), cookie);
}
