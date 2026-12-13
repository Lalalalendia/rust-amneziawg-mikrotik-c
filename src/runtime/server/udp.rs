//! Development-only, single-owner loopback UDP adapter for ServerCore.
//! No listening on external interfaces, background task or implicit peer trust.

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use zeroize::{Zeroize, Zeroizing};

use super::{ClientApproval, ServerCore, ServerError};
use crate::config::profile_set::ProfileSet;
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::session::delivery::Target;
use crate::session::{PendingToken, Route, Ticket};
use crate::transport::{Endpoint, Port};

const MAX_FRAME: usize = 1500;

#[derive(Debug)]
pub enum UdpError {
    Closed,
    Io(io::Error),
    Core(ServerError),
}

impl From<io::Error> for UdpError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub enum ClientStep {
    Idle,
    Dropped,
    Rejected(ServerError),
    Forwarded(Ticket),
}

pub enum NativeStep {
    Idle,
    Dropped,
    Rejected(ServerError),
    Forwarded(Option<PendingToken>),
}

struct Live {
    core: ServerCore,
    front: UdpSocket,
    native: Port,
    input: Zeroizing<[u8; MAX_FRAME + 1]>,
    output: Zeroizing<[u8; MAX_FRAME]>,
}

/// Two actual UDP sockets; no send queue yet. An I/O failure closes both
/// sockets and retires the core, rather than retaining partially committed
/// session state. WouldBlock on a receive is ordinary idle; on send it is
/// terminal in this conservative development adapter.
pub struct LoopbackServer {
    live: Option<Box<Live>>,
}

impl LoopbackServer {
    pub fn bind(
        front: SocketAddr,
        native: Endpoint,
        profiles: &ProfileSet<'_>,
        ttl: Duration,
    ) -> Result<Self, UdpError> {
        if !front.ip().is_loopback()
            || !native.bind.ip().is_loopback()
            || !native.peer.ip().is_loopback()
        {
            return Err(io::Error::from(ErrorKind::InvalidInput).into());
        }
        let core = ServerCore::new(profiles, ttl).map_err(UdpError::Core)?;
        let front = UdpSocket::bind(front)?;
        front.set_nonblocking(true)?;
        let native = native.open()?;
        Ok(Self {
            live: Some(Box::new(Live {
                core,
                front,
                native,
                input: Zeroizing::new([0; MAX_FRAME + 1]),
                output: Zeroizing::new([0; MAX_FRAME]),
            })),
        })
    }

    pub fn addresses(&self) -> Result<(SocketAddr, SocketAddr), UdpError> {
        let live = self.live.as_ref().ok_or(UdpError::Closed)?;
        Ok((live.front.local_addr()?, live.native.local_addr()?))
    }

    pub fn core(&self) -> Option<&ServerCore> {
        self.live.as_ref().map(|live| &live.core)
    }

    pub fn socket_count(&self) -> usize {
        if self.live.is_some() { 2 } else { 0 }
    }

    pub fn stop(&mut self) {
        self.live = None;
    }

    /// The caller selects an explicit candidate peer/profile for this actual
    /// datagram, then independently approves its decoded bytes and source.
    /// No implicit routing from UDP addresses or public packet headers.
    pub fn poll_client(
        &mut self,
        now: Instant,
        select: impl FnOnce(SocketAddr, &[u8]) -> Option<(u8, u8)>,
        approve: impl FnOnce(&NativeMessage<'_>, Route) -> Option<ClientApproval>,
    ) -> Result<ClientStep, UdpError> {
        let live = self.live.as_mut().ok_or(UdpError::Closed)?;
        let result = live.client_step(now, select, approve);
        live.clear();
        if result.is_err() {
            self.stop();
        }
        result
    }

    /// The connected native socket accepts only its configured endpoint.
    /// A separately trusted caller must choose the exact destination ticket
    /// or peer for every native packet, including server-initiated handshakes.
    pub fn poll_native(
        &mut self,
        now: Instant,
        approve: impl FnOnce(&NativeMessage<'_>) -> Option<Target>,
    ) -> Result<NativeStep, UdpError> {
        let live = self.live.as_mut().ok_or(UdpError::Closed)?;
        let result = live.native_step(now, approve);
        live.clear();
        if result.is_err() {
            self.stop();
        }
        result
    }
}

impl Live {
    fn clear(&mut self) {
        self.input.zeroize();
        self.output.zeroize();
    }

    fn client_step(
        &mut self,
        now: Instant,
        select: impl FnOnce(SocketAddr, &[u8]) -> Option<(u8, u8)>,
        approve: impl FnOnce(&NativeMessage<'_>, Route) -> Option<ClientApproval>,
    ) -> Result<ClientStep, UdpError> {
        let (size, address) = match self.front.recv_from(&mut self.input[..]) {
            Ok(value) => value,
            Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(ClientStep::Idle),
            Err(error) => return Err(error.into()),
        };
        if size > MAX_FRAME || !address.ip().is_loopback() {
            return Ok(ClientStep::Dropped);
        }
        let wire = &self.input[..size];
        let Some((peer, profile)) = select(address, wire) else {
            return Ok(ClientStep::Dropped);
        };
        let source = Route {
            peer,
            profile,
            address,
        };
        let plan = match self
            .core
            .receive(source, wire, &mut self.output[..], now, approve)
        {
            Ok(plan) => plan,
            Err(error) => return Ok(ClientStep::Rejected(error)),
        };
        if self.core.resolve_ingress(&plan, now) != Some(source) {
            return Err(UdpError::Core(ServerError::Declined));
        }
        self.native.send(plan.native())?;
        Ok(ClientStep::Forwarded(plan.ticket()))
    }

    fn native_step(
        &mut self,
        now: Instant,
        approve: impl FnOnce(&NativeMessage<'_>) -> Option<Target>,
    ) -> Result<NativeStep, UdpError> {
        let size = match self.native.read(&mut self.input[..]) {
            Ok(size) => size,
            Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(NativeStep::Idle),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                return Ok(NativeStep::Dropped);
            }
            Err(error) => return Err(error.into()),
        };
        if size > MAX_FRAME {
            return Ok(NativeStep::Dropped);
        }
        let bytes = &self.input[..size];
        let Ok(message) = NativeMessage::parse(bytes, MAX_FRAME) else {
            return Ok(NativeStep::Dropped);
        };
        let Some(target) = approve(&message) else {
            return Ok(NativeStep::Dropped);
        };
        let prepared = match self.core.prepare_delivery(
            bytes,
            target,
            &mut self.output[..],
            MAX_FRAME,
            now,
        ) {
            Ok(plan) => plan,
            Err(error) => return Ok(NativeStep::Rejected(error)),
        };
        let (route, wire) = self
            .core
            .resolve_delivery(&prepared, now)
            .ok_or(UdpError::Core(ServerError::Declined))?;
        if !route.address.ip().is_loopback() {
            return Err(UdpError::Core(ServerError::Declined));
        }
        if self.front.send_to(wire, route.address)? != wire.len() {
            return Err(io::Error::from(ErrorKind::WriteZero).into());
        }
        let pending = if matches!(message.header(), NativeHeader::Initiation { .. }) {
            Some(
                self.core
                    .confirm_initiation_sent(&prepared, now)
                    .map_err(UdpError::Core)?,
            )
        } else {
            None
        };
        Ok(NativeStep::Forwarded(pending))
    }
}
