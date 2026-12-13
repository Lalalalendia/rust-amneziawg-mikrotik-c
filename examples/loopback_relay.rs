//! Offline loopback control: the same UDP bridge without a wire codec.
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use awg_proxy_rust::transport::{Endpoint, Limits, UdpBridge};

fn local(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

fn main() {
    let ports: Vec<u16> = std::env::args()
        .skip(1)
        .take(4)
        .map(|value| value.parse().unwrap())
        .collect();
    assert!(ports.len() == 3 && !ports.contains(&0));
    let mut bridge = UdpBridge::bind(
        Endpoint {
            bind: local(ports[0]),
            peer: local(ports[1]),
        },
        Endpoint {
            bind: local(0),
            peer: local(ports[2]),
        },
        Limits {
            slots: 8,
            max_payload: 1500,
            max_age: Duration::from_secs(1),
        },
    )
    .unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        let _ = bridge.step();
    }
}
