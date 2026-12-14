//! Restricted multi-client server entry point with a connected local backend.
//! No public deployment claim, source authentication or trusted promotion.

use std::ffi::OsString;
use std::io::{self, ErrorKind, Write};
use std::net::{SocketAddr, UdpSocket};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use zeroize::{Zeroize, Zeroizing};

use super::{Failure, literal, profiles, snapshot};
use crate::config::endpoint::Host;
use crate::config::general::{GeneralConfig, Mode};
use crate::config::input::ConfigInput;
use crate::runtime::server::ServerCore;
use crate::runtime::server::bootstrap::{Bootstrap, BootstrapError};
use crate::session::provisional::Candidate;

const MAX_PEERS: usize = 256;
const MAX_FRAME: usize = 1500;

struct Arguments {
    backend_bind: SocketAddr,
    duration: Duration,
    clients: Vec<SocketAddr>,
}

fn address(value: OsString) -> Result<SocketAddr, Failure> {
    value
        .into_string()
        .map_err(|_| "invalid address")?
        .parse()
        .map_err(|_| "invalid address")
}

fn arguments(mut args: impl Iterator<Item = OsString>) -> Result<Arguments, Failure> {
    let backend_bind = address(args.next().ok_or("missing backend bind")?)?;
    let seconds: u64 = args
        .next()
        .and_then(|value| value.into_string().ok())
        .ok_or("missing duration")?
        .parse()
        .map_err(|_| "invalid duration")?;
    if !(1..=3600).contains(&seconds) {
        return Err("invalid duration");
    }
    let mut clients = args
        .take(MAX_PEERS + 1)
        .map(address)
        .collect::<Result<Vec<_>, _>>()?;
    if clients.is_empty() || clients.len() > MAX_PEERS {
        return Err("invalid client address count");
    }
    clients.sort_unstable();
    if clients.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err("duplicate client address");
    }
    Ok(Arguments {
        backend_bind,
        duration: Duration::from_secs(seconds),
        clients,
    })
}

fn endpoints(config: &GeneralConfig, args: &Arguments) -> Result<(SocketAddr, SocketAddr), Failure> {
    if config.mode != Mode::Server {
        return Err("server mode required");
    }
    let Host::Ip(remote_ip) = config.remote.host else {
        return Err("numeric backend required");
    };
    let [port] = config.remote.ports.as_slice() else {
        return Err("one backend port required");
    };
    if port.low != port.high {
        return Err("backend port ranges are not enabled");
    }
    let front = SocketAddr::new(config.listen.address, config.listen.port);
    let backend = SocketAddr::new(remote_ip, port.low);
    if !literal(front, false)
        || !literal(backend, false)
        || !backend.ip().is_loopback()
        || !args.backend_bind.ip().is_loopback()
        || backend.is_ipv4() != args.backend_bind.is_ipv4()
        || backend == args.backend_bind
        || front == backend
        || args.clients.iter().any(|client| {
            !literal(*client, false) || client.is_ipv4() != front.is_ipv4() || *client == front
        })
    {
        return Err("invalid server endpoints");
    }
    Ok((front, backend))
}

#[derive(Default)]
struct Counts {
    outbound: u64,
    inbound: u64,
    rejected: u64,
    io_dropped: u64,
}

fn transient(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::WouldBlock
            | ErrorKind::Interrupted
            | ErrorKind::TimedOut
            | ErrorKind::ConnectionRefused
    )
}

impl Counts {
    fn reject(&mut self) -> bool {
        self.rejected = self.rejected.saturating_add(1);
        false
    }

    fn record(&mut self, result: Result<(), BootstrapError>, front: bool) -> io::Result<bool> {
        match result {
            Ok(()) => {
                let count = if front {
                    &mut self.outbound
                } else {
                    &mut self.inbound
                };
                *count = count.saturating_add(1);
                Ok(true)
            }
            Err(BootstrapError::Rejected(_)) => Ok(self.reject()),
            Err(BootstrapError::Io(error)) if transient(error.kind()) => {
                self.io_dropped = self.io_dropped.saturating_add(1);
                Ok(false)
            }
            Err(BootstrapError::Io(error)) => Err(error),
        }
    }
}

struct Owner {
    core: ServerCore,
    routes: Bootstrap,
    front: UdpSocket,
    native: UdpSocket,
    backend: SocketAddr,
    clients: Vec<SocketAddr>,
    counts: Counts,
}

fn receive(socket: &UdpSocket, input: &mut [u8]) -> io::Result<Option<(usize, SocketAddr)>> {
    match socket.recv_from(input) {
        Ok(packet) => Ok(Some(packet)),
        Err(error) if transient(error.kind()) => Ok(None),
        Err(error) => Err(error),
    }
}

impl Owner {
    fn bind(
        core: ServerCore,
        front: SocketAddr,
        backend: SocketAddr,
        args: Arguments,
    ) -> Result<Self, Failure> {
        let routes =
            Bootstrap::with_server_initiation_leases(&core).map_err(|_| "route allocation failed")?;
        let listener = UdpSocket::bind(front).map_err(|_| "front bind failed")?;
        let native = UdpSocket::bind(args.backend_bind).map_err(|_| "backend bind failed")?;
        native
            .connect(backend)
            .map_err(|_| "backend connect failed")?;
        listener
            .set_nonblocking(true)
            .map_err(|_| "front nonblocking setup failed")?;
        native
            .set_nonblocking(true)
            .map_err(|_| "backend nonblocking setup failed")?;
        Ok(Self {
            core,
            routes,
            front: listener,
            native,
            backend,
            clients: args.clients,
            counts: Counts::default(),
        })
    }

    fn poll_client(
        &mut self,
        input: &mut [u8],
        output: &mut [u8],
        now: Instant,
    ) -> io::Result<bool> {
        let Some((length, source)) = receive(&self.front, input)? else {
            return Ok(false);
        };
        if length > MAX_FRAME || self.clients.binary_search(&source).is_err() {
            return Ok(self.counts.reject());
        }
        let candidate = Candidate {
            address: source,
            profile: 0,
        };
        let result = self.routes.forward_client_datagram(
            &self.core,
            candidate,
            &input[..length],
            output,
            now,
            |bytes| self.native.send(bytes),
        );
        self.counts.record(result, true)
    }

    fn poll_native(
        &mut self,
        input: &mut [u8],
        output: &mut [u8],
        now: Instant,
    ) -> io::Result<bool> {
        let Some((length, source)) = receive(&self.native, input)? else {
            return Ok(false);
        };
        if length > MAX_FRAME || source != self.backend {
            return Ok(self.counts.reject());
        }
        let result = self.routes.forward_native_datagram(
            &self.core,
            &input[..length],
            output,
            now,
            |address, bytes| self.front.send_to(bytes, address),
        );
        self.counts.record(result, false)
    }

    fn drive(mut self, duration: Duration) -> io::Result<Counts> {
        let mut input = Zeroizing::new([0; MAX_FRAME + 1]);
        let mut output = Zeroizing::new([0; MAX_FRAME]);
        let started = Instant::now();
        let mut last_expiry = started;
        while started.elapsed() < duration {
            let now = Instant::now();
            let front = self.poll_client(&mut input[..], &mut output[..], now)?;
            input.zeroize();
            output.zeroize();
            let native = self.poll_native(&mut input[..], &mut output[..], now)?;
            input.zeroize();
            output.zeroize();
            if now.duration_since(last_expiry) >= Duration::from_secs(1) {
                self.routes.expire(now);
                last_expiry = now;
            }
            if !(front || native) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(self.counts)
    }
}

fn run(args: Arguments) -> Result<Counts, Failure> {
    let values = snapshot(true)?;
    let input = ConfigInput::new(&values);
    let config = GeneralConfig::parse(&input).map_err(|_| "invalid general configuration")?;
    let (front, backend) = endpoints(&config, &args)?;
    let profiles = profiles(&input, config.mode)?;
    if profiles.keys().direct_peers.is_empty()
        || profiles.keys().client.is_some()
        || profiles.summary().profile_count != 1
        || profiles.primary().junk_count != 0
        || profiles.templates().values.iter().any(Option::is_some)
    {
        return Err("explicit server peer list and single supported profile required");
    }
    let core = ServerCore::new(&profiles, Duration::from_secs(60))
        .map_err(|_| "server core initialization failed")?;
    let duration = args.duration;
    Owner::bind(core, front, backend, args)?
        .drive(duration)
        .map_err(|_| "server adapter stopped with I/O error")
}

/// Opt-in process mode. A completed report does not establish authentication.
pub fn command(args: impl Iterator<Item = OsString>) -> ExitCode {
    match arguments(args).and_then(run) {
        Ok(counts) => {
            let result = writeln!(
                io::stdout().lock(),
                "server MVP stopped: outbound={} inbound={} rejected={} io_dropped={} remaining_sockets=0",
                counts.outbound, counts.inbound, counts.rejected, counts.io_dropped,
            );
            if result.is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(reason) => {
            let _ = writeln!(io::stderr().lock(), "server MVP refused: {reason}");
            ExitCode::FAILURE
        }
    }
}
