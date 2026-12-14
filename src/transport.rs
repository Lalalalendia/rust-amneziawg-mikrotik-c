//! Portable nonblocking UDP for two fixed, explicitly configured peers.
//! Payloads remain opaque. The explicit fixed-peer MVP uses this transport.

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};
use std::time::Instant;

mod queue;

pub(crate) use queue::Queue;
pub use queue::{Limits, Progress, Receive, Transmit};

#[derive(Clone, Copy)]
pub struct Endpoint {
    pub bind: SocketAddr,
    pub peer: SocketAddr,
}

impl Endpoint {
    pub(crate) fn open(self) -> io::Result<Port> {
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

pub(crate) struct Port {
    socket: UdpSocket,
    peer: SocketAddr,
}

impl Port {
    pub(crate) fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub(crate) fn peer(&self) -> SocketAddr {
        self.peer
    }

    pub(crate) fn send(&self, packet: &[u8]) -> io::Result<()> {
        if self.socket.send(packet)? != packet.len() {
            return Err(ErrorKind::WriteZero.into());
        }
        Ok(())
    }

    pub(crate) fn peek(&self, slot: &mut [u8]) -> io::Result<usize> {
        let (size, from) = self.socket.peek_from(slot)?;
        if from != self.peer {
            let _ = self.read(slot);
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(size)
    }

    pub(crate) fn read(&self, slot: &mut [u8]) -> io::Result<usize> {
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

    /// Borrow descriptors for an external readiness observer; ownership stays here.
    #[cfg(target_os = "linux")]
    pub(crate) fn readiness_fds(&self) -> [std::os::fd::BorrowedFd<'_>; 2] {
        use std::os::fd::AsFd;

        [self.local.socket.as_fd(), self.remote.socket.as_fd()]
    }

    pub(crate) fn ports(&self) -> (&Port, &Port) {
        (&self.local, &self.remote)
    }

    pub(crate) fn remote_peer(&self) -> SocketAddr {
        self.remote.peer
    }

    /// Open before retiring. The owner excludes concurrent polls. All admitted
    /// packets belong to the old pair, even when the new address is identical.
    pub(crate) fn replace_remote(&mut self, next: Endpoint) -> io::Result<(usize, usize)> {
        Ok(self.install_remote(next.open()?))
    }

    /// Keep a selected socket and the reply still waiting on it.
    pub(crate) fn install_remote(&mut self, replacement: Port) -> (usize, usize) {
        let discarded = (self.outbound.discard(), self.inbound.discard());
        self.remote = replacement;
        discarded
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

impl Port {
    /// Keep a sentinel byte on input and never pass the sentinel to a codec.
    fn convert(
        &self,
        scratch: &mut [u8],
        slot: &mut [u8],
        map: impl FnOnce(&[u8], &mut [u8]) -> io::Result<usize>,
    ) -> io::Result<usize> {
        use zeroize::Zeroize;

        let size = self.read(scratch)?;
        let result = if size == scratch.len() {
            Ok(slot.len())
        } else {
            let capacity = slot.len() - 1;
            map(&scratch[..size], &mut slot[..capacity])
        };
        scratch[..size].zeroize();
        result
    }
}

impl UdpBridge {
    /// Apply conversion only on admission. Retrying a blocked send never
    /// redraws a header or changes the pending payload.
    pub(crate) fn step_mapped(
        &mut self,
        scratch: &mut [u8],
        outbound: impl FnOnce(&[u8], &mut [u8]) -> io::Result<usize>,
        inbound: impl FnOnce(&[u8], &mut [u8]) -> io::Result<usize>,
    ) -> Step {
        Step {
            outbound: self.outbound.poll(
                Instant::now(),
                |slot| self.local.convert(scratch, slot, outbound),
                |packet| self.remote.socket.send(packet),
            ),
            inbound: self.inbound.poll(
                Instant::now(),
                |slot| self.remote.convert(scratch, slot, inbound),
                |packet| self.local.socket.send(packet),
            ),
        }
    }
}

#[cfg(test)]
mod tests;
