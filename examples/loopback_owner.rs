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

#[cfg(target_os = "linux")]
fn wait_readable(fds: [std::os::fd::BorrowedFd<'_>; 2]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    use std::os::fd::AsRawFd;

    let mut entries = fds.map(|fd| libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    });
    // SAFETY: two initialized pollfd entries remain writable for the call;
    // both borrowed descriptors stay alive, and the wait is bounded to 10 ms.
    let result = unsafe { libc::poll(entries.as_mut_ptr(), 2, 10) };
    if result < 0 {
        let error = Error::last_os_error();
        if error.kind() != ErrorKind::Interrupted {
            return Err(error);
        }
    }
    if entries
        .iter()
        .any(|entry| entry.revents & libc::POLLNVAL != 0)
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn drive_wait(adapter: &mut FixedAdapter, start: Instant) {
    use awg_proxy_rust::transport::{Receive, Transmit};

    while start.elapsed() < Duration::from_secs(20) {
        let progress = adapter.step().unwrap().io;
        if [progress.outbound, progress.inbound].iter().all(|side| {
            side.pending == 0 && side.receive == Receive::Idle && side.transmit == Transmit::Idle
        }) {
            wait_readable(adapter.readiness_fds().unwrap()).unwrap();
        }
    }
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
    #[cfg(target_os = "linux")]
    if std::env::var_os("AWG_TEST_WAIT").is_some() {
        drive_wait(&mut adapter, start);
        adapter.stop(StopReason::Deadline).unwrap();
        return;
    }
    while start.elapsed() < Duration::from_secs(20) {
        let _ = adapter.step();
    }
    adapter.stop(StopReason::Deadline).unwrap();
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::os::fd::AsFd;

    #[test]
    fn readiness_wait_does_not_consume_a_datagram() {
        let receiver = UdpSocket::bind(local(0)).unwrap();
        let other = UdpSocket::bind(local(0)).unwrap();
        receiver.set_nonblocking(true).unwrap();
        other
            .send_to(b"probe", receiver.local_addr().unwrap())
            .unwrap();
        wait_readable([receiver.as_fd(), other.as_fd()]).unwrap();
        let mut bytes = [0; 5];
        assert_eq!(receiver.recv(&mut bytes).unwrap(), 5);
        assert_eq!(&bytes, b"probe");
    }
}
