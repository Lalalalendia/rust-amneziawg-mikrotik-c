use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD};

use super::super::Supervised;
use crate::config::general::{GeneralConfig, Mode};
use crate::config::input::ConfigInput;
use crate::config::profile_set::{ProfileAdmission, ProfileSet};
use crate::config::validation::JunkBudget;
use crate::dns::Resolver;
use crate::runtime::fixed::{FixedAdapter, FixedPair};
use crate::transport::{Endpoint, Limits};

const TIMEOUT: Duration = Duration::from_secs(3);

fn sockets() -> (UdpSocket, UdpSocket, UdpSocket) {
    for _ in 0..16 {
        let v4 = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = v4.local_addr().unwrap().port();
        let old = UdpSocket::bind(SocketAddr::from(([127, 0, 0, 2], port)));
        let v6 = UdpSocket::bind((Ipv6Addr::LOCALHOST, port));
        match (old, v6) {
            (Ok(old), Ok(v6)) => return (old, v4, v6),
            (Err(err), _) | (_, Err(err)) if err.kind() == ErrorKind::AddrInUse => continue,
            _ => panic!("IPv4 and IPv6 loopback required"),
        }
    }
    panic!("cannot reserve a common port");
}

pub(super) fn endpoint(socket: &UdpSocket) -> Endpoint {
    let peer = socket.local_addr().unwrap();
    Endpoint {
        bind: SocketAddr::new(peer.ip(), 0),
        peer,
    }
}

fn adapter(
    local: Endpoint,
    remote: Endpoint,
    fallback_port: Option<u16>,
) -> (FixedAdapter, GeneralConfig) {
    let mut values = BTreeMap::from([
        ("AWG_LISTEN".into(), ":51820".into()),
        (
            "AWG_REMOTE".into(),
            format!("change.example:{}", remote.peer.port()),
        ),
        ("AWG_DNS_REFRESH".into(), "5".into()),
        ("AWG_SERVER_PUB".into(), STANDARD.encode([1; 32])),
        ("AWG_CLIENT_PUB".into(), STANDARD.encode([2; 32])),
        ("AWG_JC".into(), "0".into()),
        ("AWG_JMIN".into(), "0".into()),
        ("AWG_JMAX".into(), "0".into()),
        ("AWG_S1".into(), "16".into()),
        ("AWG_S2".into(), "16".into()),
    ]);
    for i in 1..=4 {
        values.insert(format!("AWG_H{i}"), (100 + i).to_string());
    }
    if let Some(port) = fallback_port {
        values.insert(
            "AWG_REMOTE".into(),
            format!("change.example:{},{}", remote.peer.port(), port),
        );
        values.insert("AWG_RANDOM_TRAILERS".into(), "0".into());
        for i in 1..=4 {
            values.insert(format!("AWG_S{i}"), "0".into());
            values.insert(format!("AWG_FB_H{i}"), (200 + i).to_string());
            values.insert(format!("AWG_FB_S{i}"), "0".into());
        }
    }
    let input = ConfigInput::new(&values);
    let config = GeneralConfig::parse(&input).unwrap();
    let admission = ProfileAdmission {
        junk: JunkBudget {
            max_packets: 0,
            max_datagram_bytes: 0,
            max_total_bytes: 0,
        },
        peer_file: None,
    };
    let profiles = ProfileSet::parse(&input, Mode::Normal, admission).unwrap();
    let pair = FixedPair {
        listener: local,
        remote,
        limits: Limits {
            slots: 2,
            max_age: TIMEOUT,
            max_payload: 1500,
        },
        udp_window: 500,
    };
    let owner = if fallback_port.is_some() {
        FixedAdapter::bind_fallback(pair, &profiles).unwrap()
    } else {
        FixedAdapter::bind(pair, &profiles, Mode::Normal).unwrap()
    };
    (owner, config)
}

pub(super) struct Lab {
    pub service: Supervised,
    pub client: UdpSocket,
    pub old: UdpSocket,
    pub v4: UdpSocket,
    pub v6: UdpSocket,
    pub front: SocketAddr,
    pub back: SocketAddr,
    pub now: Instant,
}

impl Lab {
    pub fn new() -> Self {
        let (old, v4, v6) = sockets();
        Self::build(old, v4, v6, None)
    }

    /// Keep a distinct original port while both alternatives share the
    /// configured backup port. Holding the reserved socket prevents reuse.
    pub(super) fn with_fallback() -> Self {
        let (reserved, v4, v6) = sockets();
        let old = UdpSocket::bind("127.0.0.2:0").unwrap();
        let backup_port = v4.local_addr().unwrap().port();
        assert_ne!(old.local_addr().unwrap().port(), backup_port);
        drop(reserved);
        Self::build(old, v4, v6, Some(backup_port))
    }

    fn build(
        old: UdpSocket,
        v4: UdpSocket,
        v6: UdpSocket,
        fallback_port: Option<u16>,
    ) -> Self {
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        for socket in [&client, &old, &v4, &v6] {
            socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        }
        let (owner, config) = adapter(endpoint(&client), endpoint(&old), fallback_port);
        let (front, back) = owner.addresses().unwrap();
        let now = Instant::now();
        let mut service = if fallback_port.is_some() {
            Supervised::new_verified_fallback(owner, 60, 5, true, now).unwrap()
        } else {
            Supervised::new(owner, 5, false, now).unwrap()
        };
        assert!(service.enable_dns(&config, TIMEOUT, now).unwrap());
        let addresses = [endpoint(&v4).peer, endpoint(&v6).peer];
        let worker = Resolver::with_lookup(move |query| query.select(addresses)).unwrap();
        service.refresh.as_mut().unwrap().use_test_resolver(worker);
        Self {
            service,
            client,
            old,
            v4,
            v6,
            front,
            back,
            now,
        }
    }

    pub fn usage(&self) -> u64 {
        let usage = self.service.adapter().sockets().usage();
        assert!(usage.peak() <= 3);
        usage.current()
    }
}

pub(super) fn read(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut data = [0; 1501];
    let (n, from) = socket.recv_from(&mut data).unwrap();
    (data[..n].to_vec(), from)
}

pub(super) fn empty(socket: &UdpSocket) {
    socket.set_nonblocking(true).unwrap();
    assert_eq!(
        socket.recv(&mut [0; 1]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    socket.set_nonblocking(false).unwrap();
}

pub(super) fn packet(word: u32, id: u32, n: usize) -> Vec<u8> {
    let mut bytes = vec![0; n];
    bytes[..4].copy_from_slice(&word.to_le_bytes());
    bytes[4..8].copy_from_slice(&id.to_le_bytes());
    bytes
}
