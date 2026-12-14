//! Isolated native WireGuard fixture, NOT the production awg-proxy.
//! Only the exact documentation-range addresses and ports of this lab
//! are admitted. No public bind or trusted session API.
use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::profile_set::{ProfileAdmission, ProfileSet};
use awg_proxy_rust::config::validation::JunkBudget;
use awg_proxy_rust::protocol::native::{MessageKind, NativeMessage};
use awg_proxy_rust::runtime::server::ServerCore;
use awg_proxy_rust::runtime::server::bootstrap::{Bootstrap, BootstrapError};
use awg_proxy_rust::session::provisional::Candidate;
use zeroize::{Zeroize, Zeroizing};

const FRONT: &str = "192.0.2.1:31820";
const NATIVE: &str = "127.0.0.1:51820";
const CLIENTS: [&str; 2] = ["192.0.2.2:31821", "198.51.100.2:31821"];
const MOVED_CLIENT: &str = "192.0.2.2:31822";
const MOVED_IP_CLIENT: &str = "203.0.113.2:31821";
const MAX_FRAME: usize = 1500;

fn core() -> ServerCore {
    // Only the two public peer values are supplied by the isolated fixture.
    // The configuration is otherwise fixed to native identity framing.
    let mut values = BTreeMap::new();
    for field in ["AWG_SERVER_PUB", "AWG_CLIENT_PUBS"] {
        values.insert(field.to_string(), std::env::var(field).unwrap());
    }
    for field in ["JC", "JMIN", "JMAX", "S1", "S2", "S3", "S4"] {
        values.insert(format!("AWG_{field}"), "0".into());
    }
    for index in 1..=4 {
        values.insert(format!("AWG_H{index}"), index.to_string());
    }
    let admitted = ProfileSet::parse(
        &ConfigInput::new(&values),
        Mode::Server,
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
    assert_eq!(admitted.keys().direct_peers.len(), 2);
    ServerCore::new(&admitted, Duration::from_secs(60)).unwrap()
}

struct Fixture {
    core: ServerCore,
    bootstrap: Bootstrap,
    front: UdpSocket,
    native: UdpSocket,
    clients: [SocketAddr; 2],
    moved_client: Option<SocketAddr>,
}

impl Fixture {
    fn new(leased: bool, rehandshake: bool, ip_move: bool) -> Self {
        let core = core();
        let server_init = leased && std::env::var_os("AWG_TEST_SERVER_INIT").is_some();
        let bootstrap = if server_init {
            Bootstrap::with_server_initiation_leases(&core)
        } else if rehandshake {
            Bootstrap::with_rehandshake_leases(&core)
        } else if leased {
            Bootstrap::with_static_leases(&core)
        } else {
            Bootstrap::new(&core)
        }
        .unwrap();
        let front = UdpSocket::bind(FRONT).unwrap();
        let native = UdpSocket::bind("127.0.0.1:0").unwrap();
        native.connect(NATIVE).unwrap();
        front.set_nonblocking(true).unwrap();
        native.set_nonblocking(true).unwrap();
        Self {
            core,
            bootstrap,
            front,
            native,
            clients: CLIENTS.map(|address| address.parse().unwrap()),
            moved_client: rehandshake.then(|| {
                let address = if ip_move {
                    MOVED_IP_CLIENT
                } else {
                    MOVED_CLIENT
                };
                address.parse().unwrap()
            }),
        }
    }

    fn handle_client(
        &mut self,
        input: &[u8],
        source: SocketAddr,
        output: &mut [u8],
        now: Instant,
    ) -> Result<(), BootstrapError> {
        if !self.clients.contains(&source) && self.moved_client != Some(source) {
            return Ok(());
        }
        // Identity framing is fixed in this fixture, not a general AWG
        // profile selector. No learning from malformed or unknown frames.
        let Ok(message) = NativeMessage::parse(input, MAX_FRAME) else {
            return Ok(());
        };
        let candidate = Candidate {
            address: source,
            profile: 0,
        };
        match message.kind() {
            MessageKind::Initiation => self
                .bootstrap
                .forward_initiation(&self.core, candidate, input, output, now, |bytes| {
                    self.native.send(bytes)
                })
                .map(|_| ()),
            MessageKind::Response => self
                .bootstrap
                .forward_server_response(&self.core, candidate, input, output, now, |bytes| {
                    self.native.send(bytes)
                })
                .map(|_| ()),
            MessageKind::Transport => self.bootstrap.forward_static_client(
                &self.core,
                candidate,
                input,
                output,
                now,
                |bytes| self.native.send(bytes),
            ),
            _ => Ok(()),
        }
    }

    fn handle_native(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        now: Instant,
    ) -> Result<(), BootstrapError> {
        let Ok(message) = NativeMessage::parse(input, MAX_FRAME) else {
            return Ok(());
        };
        let send = |address, bytes: &[u8]| self.front.send_to(bytes, address);
        match message.kind() {
            MessageKind::Response => {
                let Some(token) = self.bootstrap.capture_response(&message, now) else {
                    return Ok(());
                };
                self.bootstrap
                    .forward_response(&self.core, token, &message, output, now, send)
                    .map(|_| ())
            }
            MessageKind::Cookie => {
                let Some(token) = self.bootstrap.capture_cookie(&message, now) else {
                    return Ok(());
                };
                self.bootstrap
                    .forward_cookie(&self.core, token, &message, output, now, send)
            }
            MessageKind::Transport => self
                .bootstrap
                .forward_static_native(&self.core, &message, output, now, send),
            MessageKind::Initiation => self
                .bootstrap
                .forward_server_initiation(&self.core, &message, output, now, send)
                .map(|_| ()),
        }
    }

    fn poll(&mut self, input: &mut [u8], output: &mut [u8]) -> io::Result<bool> {
        let now = Instant::now();
        let front = match self.front.recv_from(input) {
            Ok((length, address)) => {
                handle(self.handle_client(&input[..length], address, output, now))?;
                true
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => false,
            Err(error) => return Err(error),
        };
        input.zeroize();
        output.zeroize();
        let back = match self.native.recv(input) {
            Ok(length) => {
                handle(self.handle_native(&input[..length], output, now))?;
                true
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => false,
            Err(error) => return Err(error),
        };
        input.zeroize();
        output.zeroize();
        Ok(front || back)
    }
}

fn handle(result: Result<(), BootstrapError>) -> io::Result<()> {
    match result {
        Ok(()) | Err(BootstrapError::Rejected(_)) => Ok(()),
        Err(BootstrapError::Io(error)) => Err(error),
    }
}

fn main() -> io::Result<()> {
    let leased = std::env::var_os("AWG_TEST_STATIC_LEASE").is_some();
    let rehandshake = leased && std::env::var_os("AWG_TEST_REHANDSHAKE_LEASE").is_some();
    let ip_move = rehandshake && std::env::var_os("AWG_TEST_IP_MOVE").is_some();
    let mut fixture = Fixture::new(leased, rehandshake, ip_move);
    let mut input = Zeroizing::new([0; MAX_FRAME + 1]);
    let mut output = Zeroizing::new([0; MAX_FRAME]);
    let start = Instant::now();
    let rekey = leased && std::env::var_os("AWG_TEST_STATIC_REKEY").is_some();
    let duration = Duration::from_secs(if rekey {
        240
    } else if leased {
        35
    } else {
        14
    });
    while start.elapsed() < duration {
        if !fixture.poll(&mut input[..], &mut output[..])? {
            std::thread::sleep(Duration::from_micros(100));
        }
    }
    Ok(())
}
