//! Test process for the paired driver. Fixed IPv4 localhost addresses only.
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::profile_set::{ProfileAdmission, ProfileSet};
use awg_proxy_rust::config::validation::JunkBudget;
use awg_proxy_rust::runtime::fixed::{FixedAdapter, FixedPair};
use awg_proxy_rust::runtime::lifecycle::StopReason;
use awg_proxy_rust::transport::{Endpoint, Limits};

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
    let values: BTreeMap<_, _> = std::env::vars()
        .filter(|(key, _)| key.starts_with("AWG_"))
        .collect();
    let input = ConfigInput::new(&values);
    let admitted = ProfileSet::parse(
        &input,
        Mode::Normal,
        ProfileAdmission {
            junk: JunkBudget {
                max_packets: 0,
                max_datagram_bytes: 0,
                max_total_bytes: 0,
            },
            peer_file: None,
        },
    )
    .unwrap();
    let pair = FixedPair {
        listener: Endpoint {
            bind: local(ports[0]),
            peer: local(ports[1]),
        },
        remote: Endpoint {
            bind: local(0),
            peer: local(ports[2]),
        },
        limits: Limits {
            slots: 8,
            max_payload: 1500,
            max_age: Duration::from_secs(1),
        },
        udp_window: 1500,
    };
    let mut adapter = FixedAdapter::bind(pair, &admitted, Mode::Normal).unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        let _ = adapter.step();
    }
    adapter.stop(StopReason::Deadline).unwrap();
}
