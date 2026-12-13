//! Portable nonblocking UDP for two fixed, explicitly configured peers.
//! Payloads remain opaque. The executable does not start a relay.

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};
use std::time::Instant;

mod queue;

use queue::Queue;
pub use queue::{Limits, Progress, Receive, Transmit};

#[derive(Clone, Copy)]
pub struct Endpoint {
    pub bind: SocketAddr,
    pub peer: SocketAddr,
}

impl Endpoint {
    fn open(self) -> io::Result<Port> {
        if self.bind.is_ipv4() != self.peer.is_ipv4()
            || self.peer.port() == 0
            || self.peer.ip().is_unspecified()
            || self.peer.ip().is_multicast()
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let socket = UdpSocket::bind(self.bind)?;
        socket.connect(self.peer)?;
        socket.set_nonblocking(true)?;
        let peer = socket.peer_addr()?;
        Ok(Port { socket, peer })
    }
}

struct Port {
    socket: UdpSocket,
    peer: SocketAddr,
}

impl Port {
    fn read(&self, slot: &mut [u8]) -> io::Result<usize> {
        // A datagram may have been queued between bind and connect.
        let (size, from) = self.socket.recv_from(slot)?;
        if from != self.peer {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(size)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    pub outbound: Progress,
    pub inbound: Progress,
}

/// Own both sockets and both queues. Dropping the bridge cancels queued traffic.
/// There is no background worker and no API to redirect an occupied queue.
pub struct UdpBridge {
    local: Port,
    remote: Port,
    outbound: Queue,
    inbound: Queue,
}

impl UdpBridge {
    /// Each bind may request an ephemeral local port. Both peers must be known.
    pub fn bind(local: Endpoint, remote: Endpoint, limits: Limits) -> io::Result<Self> {
        Ok(Self {
            outbound: Queue::new(limits)?,
            inbound: Queue::new(limits)?,
            local: local.open()?,
            remote: remote.open()?,
        })
    }

    pub fn addresses(&self) -> io::Result<(SocketAddr, SocketAddr)> {
        Ok((
            self.local.socket.local_addr()?,
            self.remote.socket.local_addr()?,
        ))
    }

    /// Drive both directions once. The caller schedules further polls, including
    /// retry and expiry while a send is pending. No sleep, spin or blocking read.
    pub fn step(&mut self) -> Step {
        Step {
            outbound: self.outbound.poll(
                Instant::now(),
                |slot| self.local.read(slot),
                |packet| self.remote.socket.send(packet),
            ),
            inbound: self.inbound.poll(
                Instant::now(),
                |slot| self.remote.read(slot),
                |packet| self.local.socket.send(packet),
            ),
        }
    }
}
