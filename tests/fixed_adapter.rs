use std::collections::BTreeMap;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::profile_set::{ProfileAdmission, ProfileSet};
use awg_proxy_rust::config::validation::JunkBudget;
use awg_proxy_rust::crypto::hash::{blake2s128_mac, blake2s256_parts};
use awg_proxy_rust::protocol::wire::FrameError;
use awg_proxy_rust::runtime::fixed::{FixedAdapter, FixedPair, StartError};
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

fn open(
    listener: Endpoint,
    remote: Endpoint,
    mode: Mode,
    junk: u8,
) -> Result<FixedAdapter, StartError> {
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
    let profiles = ProfileSet::parse(
        &ConfigInput::new(&values),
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
    .unwrap();
    FixedAdapter::bind(
        FixedPair {
            listener,
            remote,
            limits: Limits {
                slots: 2,
                max_payload: 1500,
                max_age: Duration::from_secs(1),
            },
            udp_window: 500,
        },
        &profiles,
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
