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
    let mut values = settings(0);
    values.insert("AWG_LISTEN".into(), ":51820".into());
    values.insert(
        "AWG_REMOTE".into(),
        format!("localhost:{}", primary.peer.port()),
    );
    values.insert("AWG_HE_DELAY".into(), delay.to_string());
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
    FamilyDial::bind(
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
