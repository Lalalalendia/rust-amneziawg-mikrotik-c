//! Single-owner composition of bounded session routing and shared wire codecs.
//! The caller independently approves the message and peer. No live socket
//! service, peer authentication, key exchange or payload decryption here.

pub mod bootstrap;
pub mod udp;

use std::io::{self, ErrorKind};
use std::time::{Duration, Instant};

use crate::config::profile_set::ProfileSet;
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::protocol::wire::{Conversion, FrameError, ServerCodecs};
use crate::session::delivery::{Delivery, Target as DeliveryTarget};
use crate::session::ingress::{Binding, Ingress, Target as IngressTarget};
use crate::session::{PendingToken, Route, SessionError, Sessions, Ticket, TransportStamp};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServerError {
    Session(SessionError),
    Wire(FrameError),
    Declined,
    PreludeRequired,
}

impl From<SessionError> for ServerError {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

impl From<FrameError> for ServerError {
    fn from(error: FrameError) -> Self {
        Self::Wire(error)
    }
}

#[derive(Debug)]
pub(super) enum ControlSendError {
    Rejected(ServerError),
    Io(io::Error),
}

/// Authorization from a caller-owned trusted control path, never inferred
/// by this component from a UDP source, public MAC1 or packet counter.
#[derive(Clone, Copy)]
pub enum ClientApproval {
    Initiation,
    Transport(Binding),
    Handshake(PendingToken),
}

pub(super) enum ClientReceive<'a> {
    Transport(Ingress<'a>),
    Control(Ticket),
}

/// The approved native bytes and encoded output stay borrowed for the
/// lifetime of the plan. Revalidate the exact plan before any send.
pub struct Prepared<'native, 'wire> {
    delivery: Delivery<'native>,
    wire: &'wire [u8],
}

impl<'wire> Prepared<'_, 'wire> {
    pub(crate) fn transport_payload(&self) -> Option<(TransportStamp, &'wire [u8])> {
        Some((self.delivery.transport_stamp()?, self.wire))
    }
}

pub struct ServerCore {
    sessions: Sessions,
    codecs: ServerCodecs,
}

impl ServerCore {
    pub fn new(profiles: &ProfileSet<'_>, ttl: Duration) -> Result<Self, ServerError> {
        Ok(Self {
            codecs: ServerCodecs::new(profiles)?,
            sessions: Sessions::new(ttl)?,
        })
    }

    fn validate_route(&self, route: Route) -> Result<(), ServerError> {
        if usize::from(route.peer) >= self.codecs.peer_count()
            || usize::from(route.profile) >= self.codecs.profile_count()
        {
            return Err(FrameError::Profile.into());
        }
        Ok(())
    }

    pub fn capture_ingress(&self, ticket: Ticket, now: Instant) -> Option<Binding> {
        self.sessions.capture_ingress(ticket, now)
    }

    /// Classify and decode with an explicit candidate layout, then request
    /// independent approval of the exact native bytes and source route.
    /// Rejected output is scratch only: no forwarding plan is returned.
    pub fn receive<'a>(
        &mut self,
        source: Route,
        wire: &[u8],
        output: &'a mut [u8],
        now: Instant,
        approve: impl FnOnce(&NativeMessage<'_>, Route) -> Option<ClientApproval>,
    ) -> Result<Ingress<'a>, ServerError> {
        let (message, target) = self.decode_approved(source, wire, output, approve)?;
        Ok(self.sessions.plan_approved_ingress(message, target, now)?)
    }

    fn decode_approved<'a>(
        &self,
        source: Route,
        wire: &[u8],
        output: &'a mut [u8],
        approve: impl FnOnce(&NativeMessage<'_>, Route) -> Option<ClientApproval>,
    ) -> Result<(NativeMessage<'a>, IngressTarget), ServerError> {
        self.validate_route(source)?;
        let converted = self.codecs.decode(source.profile, wire, output)?;
        let message = NativeMessage::parse(&output[..converted.length], 1500)
            .map_err(|_| FrameError::InvalidNative)?;
        let target = match approve(&message, source).ok_or(ServerError::Declined)? {
            ClientApproval::Initiation => IngressTarget::Initiation(source),
            ClientApproval::Transport(binding) => IngressTarget::Transport { binding, source },
            ClientApproval::Handshake(pending) => IngressTarget::Handshake { pending, source },
        };
        Ok((message, target))
    }

    /// Transport retains its independently approved observation semantics.
    /// For control, all validation precedes a synchronous send under an
    /// exclusive table borrow. Only a full send publishes the new state.
    pub(super) fn receive_for_send<'a>(
        &mut self,
        source: Route,
        wire: &[u8],
        output: &'a mut [u8],
        now: Instant,
        approve: impl FnOnce(&NativeMessage<'_>, Route) -> Option<ClientApproval>,
        send: impl FnOnce(&[u8]) -> io::Result<usize>,
    ) -> Result<ClientReceive<'a>, ControlSendError> {
        let (message, target) = self
            .decode_approved(source, wire, output, approve)
            .map_err(ControlSendError::Rejected)?;
        if matches!(message.header(), NativeHeader::Transport { .. }) {
            let plan = self
                .sessions
                .plan_approved_ingress(message, target, now)
                .map_err(|error| ControlSendError::Rejected(error.into()))?;
            return Ok(ClientReceive::Transport(plan));
        }
        let transaction = self
            .sessions
            .prepare_control_ingress(message.header(), target, now)
            .map_err(|error| ControlSendError::Rejected(error.into()))?;
        let native = message.as_bytes();
        let count = send(native).map_err(ControlSendError::Io)?;
        if count != native.len() {
            return Err(ControlSendError::Io(ErrorKind::WriteZero.into()));
        }
        Ok(ClientReceive::Control(transaction.commit()))
    }

    pub fn resolve_ingress(&self, plan: &Ingress<'_>, now: Instant) -> Option<Route> {
        self.sessions.resolve_ingress(plan, now)
    }

    fn convert(
        &self,
        route: Route,
        native: &[u8],
        output: &mut [u8],
        udp_window: usize,
    ) -> Result<Conversion, ServerError> {
        self.validate_route(route)?;
        let result = self
            .codecs
            .encode(route.peer, route.profile, native, output, udp_window)?;
        if result.prelude_required {
            return Err(ServerError::PreludeRequired);
        }
        Ok(result)
    }

    /// The trusted native-side caller explicitly authorizes the target.
    /// Preview the route and convert before committing a response binding.
    /// The single mutable owner prevents interleaved session changes.
    /// A failed conversion or rejected binding yields no sendable plan.
    pub fn prepare_delivery<'native, 'wire>(
        &mut self,
        native: &'native [u8],
        target: DeliveryTarget,
        output: &'wire mut [u8],
        udp_window: usize,
        now: Instant,
    ) -> Result<Prepared<'native, 'wire>, ServerError> {
        let message = NativeMessage::parse(native, 1500).map_err(|_| FrameError::InvalidNative)?;
        let route = self.sessions.preview_delivery(&message, target, now)?;
        let result = self.convert(route, native, output, udp_window)?;
        let delivery = self.sessions.plan_approved_delivery(message, target, now)?;
        Ok(Prepared {
            delivery,
            wire: &output[..result.length],
        })
    }

    /// Synchronous native-side control transaction. Conversion and all
    /// fallible table checks precede the send. Exclusive session ownership
    /// prevents any intervening rebind or generation change. A failed send
    /// drops the unpublished guard; a full send commits its checked change.
    pub(super) fn send_control(
        &mut self,
        message: NativeMessage<'_>,
        target: DeliveryTarget,
        output: &mut [u8],
        now: Instant,
        send: impl FnOnce(Route, &[u8]) -> io::Result<usize>,
    ) -> Result<Option<PendingToken>, ControlSendError> {
        let route = self
            .sessions
            .preview_delivery(&message, target, now)
            .map_err(|error| ControlSendError::Rejected(error.into()))?;
        let result = self
            .convert(route, message.as_bytes(), output, 1500)
            .map_err(ControlSendError::Rejected)?;
        let transaction = self
            .sessions
            .prepare_control_delivery(message, target, now)
            .map_err(|error| ControlSendError::Rejected(error.into()))?;
        let wire = &output[..result.length];
        let count = send(transaction.route(), wire).map_err(ControlSendError::Io)?;
        if count != wire.len() {
            return Err(ControlSendError::Io(ErrorKind::WriteZero.into()));
        }
        Ok(transaction.commit())
    }

    pub fn resolve_delivery<'wire>(
        &self,
        plan: &Prepared<'_, 'wire>,
        now: Instant,
    ) -> Option<(Route, &'wire [u8])> {
        let route = self.sessions.resolve_delivery(&plan.delivery, now)?;
        Some((route, plan.wire))
    }

    /// Report a successful initiation send by the eventual socket owner.
    /// This API does not itself send or prove that a datagram was delivered.
    pub fn confirm_initiation_sent(
        &mut self,
        plan: &Prepared<'_, '_>,
        now: Instant,
    ) -> Result<PendingToken, ServerError> {
        Ok(self.sessions.confirm_initiation_sent(&plan.delivery, now)?)
    }

    pub fn capture_pending(&self, peer: u8, server: u32, now: Instant) -> Option<PendingToken> {
        self.sessions.capture_pending(peer, server, now)
    }

    pub(crate) fn resolve_transport(&self, stamp: TransportStamp, now: Instant) -> Option<Route> {
        self.sessions.resolve_transport(stamp, now)
    }

    pub fn expire(&mut self, now: Instant) -> usize {
        self.sessions.expire(now)
    }
}
