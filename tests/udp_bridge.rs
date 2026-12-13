use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use awg_proxy_rust::transport::{Endpoint, Limits, Receive, Transmit, UdpBridge};

const V4: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const V6: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);
const LIMITS: Limits = Limits {
    slots: 4,
    max_payload: 1200,
    max_age: Duration::from_secs(2),
};

fn peer(ip: IpAddr) -> (UdpSocket, Endpoint) {
    let bind = SocketAddr::new(ip, 0);
    let socket = UdpSocket::bind(bind).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let peer = socket.local_addr().unwrap();
    (socket, Endpoint { bind, peer })
}

fn receive(socket: &UdpSocket, from: SocketAddr, expected: &[u8]) {
    let mut packet = [0; 1500];
    let (size, origin) = socket.recv_from(&mut packet).unwrap();
    assert_eq!(origin, from);
    assert_eq!(&packet[..size], expected);
}

fn exchange(left: IpAddr, right: IpAddr) {
    let (client, local) = peer(left);
    let (server, remote) = peer(right);
    let mut bridge = UdpBridge::bind(local, remote, LIMITS).unwrap();
    let (a, b) = bridge.addresses().unwrap();
    let idle = bridge.step();
    assert_eq!(idle.inbound.receive, Receive::Idle);
    assert_eq!(idle.outbound.transmit, Transmit::Idle);

    let (stranger, _) = peer(left);
    stranger.send_to(b"unexpected", a).unwrap();
    for size in [0, 1, 1199, 1200] {
        let data = vec![33; size];
        client.send_to(&data, a).unwrap();
        server.send_to(b"reply", b).unwrap();
        let start = Instant::now();
        let mut sent = [false; 2];
        while sent != [true; 2] {
            assert!(start.elapsed() < Duration::from_secs(2));
            let step = bridge.step();
            for (i, progress, len) in [(0, step.outbound, size), (1, step.inbound, 5)] {
                match progress.transmit {
                    Transmit::Idle | Transmit::Deferred(_) => {}
                    Transmit::Sent(n) => {
                        assert!(!sent[i]);
                        assert_eq!(n, len);
                        sent[i] = true;
                    }
                    other => panic!("unexpected send status {other:?}"),
                }
            }
            std::thread::yield_now();
        }
        receive(&client, a, b"reply");
        receive(&server, b, &data);
    }
    drop(bridge);
    let _local = UdpSocket::bind(a).unwrap();
    let _remote = UdpSocket::bind(b).unwrap();
}

#[test]
fn bidirectional_ipv4_ipv6_and_mixed_family_without_rebinding() {
    for pair in [(V4, V4), (V6, V6), (V4, V6), (V6, V4)] {
        exchange(pair.0, pair.1);
    }
}

#[test]
fn oversized_input_is_never_delivered_as_a_valid_prefix() {
    let (client, local) = peer(V4);
    let (server, remote) = peer(V4);
    let mut bridge = UdpBridge::bind(local, remote, LIMITS).unwrap();
    let (a, b) = bridge.addresses().unwrap();
    for n in [1201, 32768] {
        client.send_to(&vec![42; n], a).unwrap();
        let start = Instant::now();
        loop {
            let progress = bridge.step().outbound;
            assert_eq!(progress.transmit, Transmit::Idle);
            if matches!(progress.receive, Receive::Oversized | Receive::Failed(_)) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(2));
        }
    }
    client.send_to(b"ok", a).unwrap();
    let start = Instant::now();
    while bridge.step().outbound.transmit != Transmit::Sent(2) {
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    receive(&server, b, b"ok");
}

#[test]
fn rejects_unbounded_limits_before_io_and_invalid_peer_addresses() {
    let (_client, local) = peer(V4);
    let (_server, remote) = peer(V4);
    for limits in [
        Limits { slots: 0, ..LIMITS },
        Limits {
            slots: usize::MAX,
            ..LIMITS
        },
        Limits {
            max_payload: usize::MAX,
            ..LIMITS
        },
        Limits {
            max_payload: 0,
            ..LIMITS
        },
        Limits {
            slots: 4096,
            max_payload: 65507,
            ..LIMITS
        },
        Limits {
            max_age: Duration::ZERO,
            ..LIMITS
        },
    ] {
        let error = UdpBridge::bind(local, remote, limits).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
    for peer in [
        "0.0.0.0:1234",
        "127.0.0.1:0",
        "224.0.0.1:1234",
        "[::1]:1234",
    ] {
        let invalid = Endpoint {
            peer: peer.parse().unwrap(),
            ..remote
        };
        let error = UdpBridge::bind(local, invalid, LIMITS).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
}

#[test]
fn partial_bind_failure_releases_the_first_port() {
    let (_client, mut local) = peer(V4);
    let (_server, mut remote) = peer(V4);
    let free = UdpSocket::bind(local.bind).unwrap();
    local.bind = free.local_addr().unwrap();
    remote.bind = remote.peer;
    drop(free);
    let err = UdpBridge::bind(local, remote, LIMITS).err().unwrap();
    assert_eq!(err.kind(), ErrorKind::AddrInUse);
    let _available = UdpSocket::bind(local.bind).unwrap();
}
