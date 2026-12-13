//! Closed-loop, two-way measurements of the portable UDP bridge only.
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use awg_proxy_rust::transport::{Endpoint, Limits, Progress, Receive, Transmit, UdpBridge};

const ROUNDS: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(2);

struct Peer {
    socket: UdpSocket,
    address: SocketAddr,
}

impl Peer {
    fn new(ip: IpAddr) -> io::Result<(Self, Endpoint)> {
        let bind = SocketAddr::new(ip, 0);
        let socket = UdpSocket::bind(bind)?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        let peer = socket.local_addr()?;
        Ok((
            Self {
                socket,
                address: bind,
            },
            Endpoint { bind, peer },
        ))
    }

    fn send(&self, data: &[u8]) -> io::Result<()> {
        assert_eq!(self.socket.send_to(data, self.address)?, data.len());
        Ok(())
    }

    fn check(&self, expected: &[u8], scratch: &mut [u8]) -> io::Result<()> {
        let (size, from) = self.socket.recv_from(scratch)?;
        assert_eq!(from, self.address);
        assert_eq!(&scratch[..size], expected);
        Ok(())
    }
}

fn advance(done: &mut bool, progress: Progress, size: usize) {
    assert!(matches!(
        progress.receive,
        Receive::Idle | Receive::Queued(_)
    ));
    match progress.transmit {
        Transmit::Idle | Transmit::Deferred(_) => {}
        Transmit::Sent(n) => {
            assert!(!*done);
            assert_eq!(n, size);
            *done = true;
        }
        other => panic!("delivery failed: {other:?}"),
    }
}

fn run(ip: IpAddr, size: usize, sample: usize) -> io::Result<()> {
    let (mut client, left) = Peer::new(ip)?;
    let (mut server, right) = Peer::new(ip)?;
    let mut bridge = UdpBridge::bind(
        left,
        right,
        Limits {
            slots: 8,
            max_payload: 1400,
            max_age: TIMEOUT,
        },
    )?;
    (client.address, server.address) = bridge.addresses()?;
    let mut request = vec![0x11; size];
    let mut response = vec![0x22; size];
    let mut scratch = [0; 1401];
    let mut times = Vec::with_capacity(ROUNDS);
    let mut started = Instant::now();
    for index in 0..ROUNDS + 128 {
        if index == 128 {
            started = Instant::now();
        }
        let start = Instant::now();
        request[..8].copy_from_slice(&u64::try_from(index).unwrap().to_le_bytes());
        response[..8].copy_from_slice(&request[..8]);
        client.send(&request)?;
        server.send(&response)?;
        let (mut a, mut b) = (false, false);
        while !(a && b) {
            assert!(start.elapsed() < TIMEOUT);
            let result = bridge.step();
            advance(&mut a, result.outbound, size);
            advance(&mut b, result.inbound, size);
        }
        server.check(&request, &mut scratch)?;
        client.check(&response, &mut scratch)?;
        if index >= 128 {
            times.push(start.elapsed().as_nanos());
        }
    }
    let elapsed = started.elapsed().as_nanos();
    times.sort_unstable();
    let percentile = |p: usize| times[(ROUNDS * p).div_ceil(100) - 1];
    let family = if ip.is_ipv4() { 4 } else { 6 };
    let sent = 2 * ROUNDS;
    let rate = u128::try_from(sent).unwrap() * 1_000_000_000 / elapsed;
    println!(
        "{sample},{family},{size},{sent},{elapsed},{rate},{},{},{}",
        percentile(50),
        percentile(95),
        percentile(99)
    );
    Ok(())
}

fn main() -> io::Result<()> {
    let families = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    println!(
        "sample,ip,payload_bytes,delivered,elapsed_ns,combined_pps,pair_p50_ns,pair_p95_ns,pair_p99_ns"
    );
    for sample in 0..5 {
        for offset in 0..2 {
            for size in [64, 512, 1400] {
                run(families[(offset + sample) % 2], size, sample)?;
            }
        }
    }
    Ok(())
}
