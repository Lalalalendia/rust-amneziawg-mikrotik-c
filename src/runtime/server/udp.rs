//! Development-only, single-owner loopback UDP adapter for ServerCore.
//! No listening on external interfaces, background task or implicit peer trust.

use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use zeroize::{Zeroize, Zeroizing};

use super::{ClientApproval, ClientReceive, ControlSendError, ServerCore, ServerError};
use crate::config::profile_set::ProfileSet;
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::runtime::server_queue::{Destination, PayloadQueue};
use crate::session::delivery::Target;
use crate::session::{PendingToken, Route, Ticket};
use crate::transport::{Endpoint, Limits, Port, Receive, Transmit};

mod front;
use front::Front;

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
    Queued(Ticket),
    Backpressure,
}

pub enum NativeStep {
    Idle,
    Dropped,
    Rejected(ServerError),
    Forwarded(Option<PendingToken>),
    Queued,
    Backpressure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueProgress {
    pub to_native: Transmit,
    pub to_client: Transmit,
}

struct QueuePair {
    to_native: PayloadQueue,
    to_client: PayloadQueue,
    capacity: usize,
}

impl QueuePair {
    fn new(limits: Limits) -> io::Result<Self> {
        if limits.max_payload != MAX_FRAME {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            to_native: PayloadQueue::new(limits)?,
            to_client: PayloadQueue::new(limits)?,
            capacity: limits.slots,
        })
    }
}

struct Live {
    core: ServerCore,
    front: Front,
    native: Port,
    input: Zeroizing<[u8; MAX_FRAME + 1]>,
    output: Zeroizing<[u8; MAX_FRAME]>,
    queues: Option<QueuePair>,
}

/// Two or three actual loopback UDP sockets. The original bind uses immediate sends;
/// bind_queued opts into separate bounded transport-only queues. Control
/// packets still use synchronous sends. A fatal I/O failure retires the
/// whole owner rather than continuing with partially committed state.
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
        Self::bind_inner(front, None, native, profiles, ttl, None)
    }

    /// Allocate both queues once. All admitted transport frames must fit
    /// without truncation. No socket or worker is added.
    pub fn bind_queued(
        front: SocketAddr,
        native: Endpoint,
        profiles: &ProfileSet<'_>,
        ttl: Duration,
        limits: Limits,
    ) -> Result<Self, UdpError> {
        Self::bind_inner(front, None, native, profiles, ttl, Some(limits))
    }

    /// Explicit IPv4 and IPv6 loopback listeners, one native endpoint and
    /// one session owner. Ports may be equal or independently assigned.
    pub fn bind_dual(
        v4: SocketAddr,
        v6: SocketAddr,
        native: Endpoint,
        profiles: &ProfileSet<'_>,
        ttl: Duration,
        limits: Option<Limits>,
    ) -> Result<Self, UdpError> {
        if !v4.is_ipv4() || !v6.is_ipv6() {
            return Err(io::Error::from(ErrorKind::InvalidInput).into());
        }
        Self::bind_inner(v4, Some(v6), native, profiles, ttl, limits)
    }

    fn bind_inner(
        primary: SocketAddr,
        secondary: Option<SocketAddr>,
        native: Endpoint,
        profiles: &ProfileSet<'_>,
        ttl: Duration,
        limits: Option<Limits>,
    ) -> Result<Self, UdpError> {
        Front::validate(primary, secondary)?;
        if !native.bind.ip().is_loopback() || !native.peer.ip().is_loopback() {
            return Err(io::Error::from(ErrorKind::InvalidInput).into());
        }
        let queues = limits.map(QueuePair::new).transpose()?;
        let core = ServerCore::new(profiles, ttl).map_err(UdpError::Core)?;
        let front = Front::bind(primary, secondary)?;
        let native = native.open()?;
        Ok(Self {
            live: Some(Box::new(Live {
                core,
                front,
                native,
                input: Zeroizing::new([0; MAX_FRAME + 1]),
                output: Zeroizing::new([0; MAX_FRAME]),
                queues,
            })),
        })
    }

    /// Counts and payload bytes in order: to native, to clients.
    pub fn pending_payloads(&self) -> Option<[(usize, usize); 2]> {
        let queues = self.live.as_ref()?.queues.as_ref()?;
        Some([queues.to_native.pending(), queues.to_client.pending()])
    }

    /// Attempt at most one queued send per direction. The caller must
    /// schedule this even when no new datagrams are received. Transient
    /// failures preserve the exact admitted bytes and tag.
    pub fn flush_payloads(&mut self, now: Instant) -> Result<QueueProgress, UdpError> {
        let live = self.live.as_mut().ok_or(UdpError::Closed)?;
        let result = live.flush(now);
        if result.is_err() {
            self.stop();
        }
        result
    }

    pub fn addresses(&self) -> Result<(SocketAddr, SocketAddr), UdpError> {
        let live = self.live.as_ref().ok_or(UdpError::Closed)?;
        Ok((live.front.addresses()?.0, live.native.local_addr()?))
    }

    pub fn client_addresses(&self) -> Result<(SocketAddr, Option<SocketAddr>), UdpError> {
        let live = self.live.as_ref().ok_or(UdpError::Closed)?;
        Ok(live.front.addresses()?)
    }

    pub fn core(&self) -> Option<&ServerCore> {
        self.live.as_ref().map(|live| &live.core)
    }

    pub fn socket_count(&self) -> usize {
        self.live.as_ref().map_or(0, |live| live.front.count() + 1)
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

fn transient(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::WouldBlock | ErrorKind::Interrupted | ErrorKind::TimedOut
    )
}

fn send_native_control(
    core: &mut ServerCore,
    front: &Front,
    message: NativeMessage<'_>,
    target: Target,
    output: &mut [u8],
    now: Instant,
) -> Result<NativeStep, UdpError> {
    let result = core.send_control(message, target, output, now, |route, wire| {
        if !route.address.ip().is_loopback() {
            return Err(ErrorKind::InvalidData.into());
        }
        front.send_to(wire, route.address)
    });
    match result {
        Ok(token) => Ok(NativeStep::Forwarded(token)),
        Err(ControlSendError::Rejected(error)) => Ok(NativeStep::Rejected(error)),
        Err(ControlSendError::Io(error)) if transient(&error) => Ok(NativeStep::Dropped),
        Err(ControlSendError::Io(error)) => Err(error.into()),
    }
}

fn admitted(outcome: Receive) -> Result<(), UdpError> {
    match outcome {
        Receive::Queued(_) => Ok(()),
        Receive::Failed(kind) => Err(io::Error::from(kind).into()),
        _ => Err(io::Error::from(ErrorKind::InvalidData).into()),
    }
}

fn flush_one(
    queue: &mut PayloadQueue,
    core: &ServerCore,
    now: Instant,
    send: impl FnOnce(Destination, &[u8]) -> io::Result<usize>,
) -> Result<Transmit, UdpError> {
    let mut attempted = false;
    let outcome = queue.transmit(core, now, |destination, bytes| {
        attempted = true;
        send(destination, bytes)
    });
    match outcome {
        Transmit::Failed(kind) if attempted || kind != ErrorKind::PermissionDenied => {
            Err(io::Error::from(kind).into())
        }
        Transmit::ShortWrite(_) => Err(io::Error::from(ErrorKind::WriteZero).into()),
        _ => Ok(outcome),
    }
}

impl Live {
    fn flush(&mut self, now: Instant) -> Result<QueueProgress, UdpError> {
        let Some(queues) = self.queues.as_mut() else {
            return Ok(QueueProgress {
                to_native: Transmit::Idle,
                to_client: Transmit::Idle,
            });
        };
        let native = &self.native;
        let front = &self.front;
        let to_native = flush_one(
            &mut queues.to_native,
            &self.core,
            now,
            |destination, bytes| match destination {
                Destination::Native(_) => native.send(bytes).map(|()| bytes.len()),
                _ => Err(ErrorKind::InvalidData.into()),
            },
        )?;
        let to_client = flush_one(
            &mut queues.to_client,
            &self.core,
            now,
            |destination, bytes| match destination {
                Destination::Client(route) if route.address.ip().is_loopback() => {
                    front.send_to(bytes, route.address)
                }
                _ => Err(ErrorKind::InvalidData.into()),
            },
        )?;
        Ok(QueueProgress {
            to_native,
            to_client,
        })
    }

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
        if self
            .queues
            .as_ref()
            .is_some_and(|queues| queues.to_native.pending().0 >= queues.capacity)
        {
            return Ok(ClientStep::Backpressure);
        }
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
        let native = &self.native;
        let result =
            self.core
                .receive_for_send(source, wire, &mut self.output[..], now, approve, |bytes| {
                    native.send(bytes).map(|()| bytes.len())
                });
        let plan = match result {
            Ok(ClientReceive::Transport(plan)) => plan,
            Ok(ClientReceive::Control(ticket)) => return Ok(ClientStep::Forwarded(ticket)),
            Err(ControlSendError::Rejected(error)) => return Ok(ClientStep::Rejected(error)),
            Err(ControlSendError::Io(error)) if transient(&error) => {
                return Ok(ClientStep::Dropped);
            }
            Err(ControlSendError::Io(error)) => return Err(error.into()),
        };
        if self.core.resolve_ingress(&plan, now) != Some(source) {
            return Err(UdpError::Core(ServerError::Declined));
        }
        if let Some(queues) = self
            .queues
            .as_mut()
            .filter(|_| plan.transport_stamp().is_some())
        {
            admitted(queues.to_native.enqueue_ingress(&self.core, &plan, now))?;
            return Ok(ClientStep::Queued(plan.ticket()));
        }
        self.native.send(plan.native())?;
        Ok(ClientStep::Forwarded(plan.ticket()))
    }

    fn native_step(
        &mut self,
        now: Instant,
        approve: impl FnOnce(&NativeMessage<'_>) -> Option<Target>,
    ) -> Result<NativeStep, UdpError> {
        if self
            .queues
            .as_ref()
            .is_some_and(|queues| queues.to_client.pending().0 >= queues.capacity)
        {
            return Ok(NativeStep::Backpressure);
        }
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
        if !matches!(message.header(), NativeHeader::Transport { .. }) {
            return send_native_control(
                &mut self.core,
                &self.front,
                message,
                target,
                &mut self.output[..],
                now,
            );
        }
        let prepared =
            match self
                .core
                .prepare_delivery(bytes, target, &mut self.output[..], MAX_FRAME, now)
            {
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
        if let Some(queues) = self
            .queues
            .as_mut()
            .filter(|_| prepared.transport_payload().is_some())
        {
            admitted(
                queues
                    .to_client
                    .enqueue_delivery(&self.core, &prepared, now),
            )?;
            return Ok(NativeStep::Queued);
        }
        if self.front.send_to(wire, route.address)? != wire.len() {
            return Err(io::Error::from(ErrorKind::WriteZero).into());
        }
        Ok(NativeStep::Forwarded(None))
    }
}
