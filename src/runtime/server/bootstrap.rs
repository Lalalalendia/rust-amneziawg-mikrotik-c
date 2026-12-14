//! Shared-socket bootstrap experiment for unknown client initiation routes.
//! Native response evidence is correlative, not external-source authentication.
//! This is deliberately separate from ClientApproval and live UDP ownership.

use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::time::Instant;

use super::{ServerCore, ServerError};
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::protocol::wire::FrameError;
use crate::session::provisional::{Candidate, Provisional, Reply, Token};
use crate::session::route_leases::{RouteLease, RouteLeases};
use crate::session::{Route, SessionError};

#[derive(Debug)]
pub enum BootstrapError {
    Rejected(ServerError),
    Io(io::Error),
}

impl From<SessionError> for BootstrapError {
    fn from(error: SessionError) -> Self {
        Self::Rejected(error.into())
    }
}

impl From<FrameError> for BootstrapError {
    fn from(error: FrameError) -> Self {
        Self::Rejected(error.into())
    }
}

/// A routing hint only. MAC1 names the intended recipient of a native
/// response; neither that nor its receiver index authenticates an external
/// UDP source. This type grants no ClientApproval or session ticket.
#[derive(Clone, Copy)]
pub struct ResponseHint {
    pub route: Route,
    pub client_index: u32,
    pub server_index: u32,
}

mod dispatch;
mod server_initiation;
mod server_response;
mod transport;

pub struct Bootstrap {
    owner: usize,
    provisional: Provisional,
    leases: Option<RouteLeases>,
    server_pending: Option<Provisional>,
}

fn full_send(count: usize, length: usize) -> Result<(), BootstrapError> {
    if count != length {
        return Err(BootstrapError::Io(ErrorKind::WriteZero.into()));
    }
    Ok(())
}

impl Bootstrap {
    /// Bind one candidate owner to the lifetime of its actual server core.
    /// Configuration replacement or service restart requires a new owner.
    pub fn new(core: &ServerCore) -> Result<Self, BootstrapError> {
        Ok(Self {
            owner: core.sessions.owner_id(),
            provisional: Provisional::new()?,
            leases: None,
            server_pending: None,
        })
    }

    /// Opt in to a fixed 180-second compatibility route lifetime, separate
    /// from the 15-second initiation deadline. The default experiment stays
    /// unchanged. Native WireGuard still verifies all cryptographic traffic.
    pub fn with_static_leases(core: &ServerCore) -> Result<Self, BootstrapError> {
        let mut owner = Self::new(core)?;
        owner.leases = Some(RouteLeases::new()?);
        Ok(owner)
    }

    /// Experimental recovery through a newly correlated native handshake.
    /// Existing routes are immutable and keep their original deadlines.
    /// No transport-based address learning or authenticated approval.
    pub fn with_rehandshake_leases(core: &ServerCore) -> Result<Self, BootstrapError> {
        let mut owner = Self::new(core)?;
        owner.leases = Some(RouteLeases::with_rehandshake()?);
        Ok(owner)
    }

    fn lease_hint(
        &self,
        core: &ServerCore,
        entry: RouteLease,
        now: Instant,
    ) -> Option<ResponseHint> {
        self.check_owner(core).ok()?;
        if core.sessions.lookup(entry.client, now).is_some()
            || core.sessions.native_index_busy(entry.server, now)
        {
            return None;
        }
        Some(ResponseHint {
            route: entry.route,
            client_index: entry.client,
            server_index: entry.server,
        })
    }

    fn check_owner(&self, core: &ServerCore) -> Result<(), SessionError> {
        if self.owner != core.sessions.owner_id() {
            return Err(SessionError::Stale);
        }
        Ok(())
    }

    /// Decode one explicit candidate profile and reserve only a previously
    /// unbound client index. The caller sends to its fixed native socket.
    /// No peer is assumed, and no confirmed route is changed.
    pub fn forward_initiation(
        &mut self,
        core: &ServerCore,
        candidate: Candidate,
        wire: &[u8],
        output: &mut [u8],
        now: Instant,
        send: impl FnOnce(&[u8]) -> io::Result<usize>,
    ) -> Result<Token, BootstrapError> {
        self.check_owner(core)?;
        let converted = core.codecs.decode(candidate.profile, wire, output)?;
        let native = NativeMessage::parse(&output[..converted.length], 1500)
            .map_err(|_| FrameError::InvalidNative)?;
        self.forward_decoded_initiation(core, candidate, &native, now, send)
    }

    fn forward_decoded_initiation(
        &mut self,
        core: &ServerCore,
        candidate: Candidate,
        native: &NativeMessage<'_>,
        now: Instant,
        send: impl FnOnce(&[u8]) -> io::Result<usize>,
    ) -> Result<Token, BootstrapError> {
        let NativeHeader::Initiation { sender } = native.header() else {
            return Err(SessionError::Invalid.into());
        };
        if core.sessions.lookup(sender, now).is_some() {
            return Err(SessionError::Ownership.into());
        }
        if let Some(lease) = self
            .leases
            .as_ref()
            .and_then(|table| table.occupied_client(sender, now))
        {
            if self.provisional.capture(sender, now) != Some(lease.token) {
                return Err(SessionError::Ownership.into());
            }
        }
        let reservation = self.provisional.reserve(candidate, native, now)?;
        let bytes = native.as_bytes();
        full_send(send(bytes).map_err(BootstrapError::Io)?, bytes.len())?;
        Ok(reservation.commit())
    }

    /// Capture correlation when the connected native owner first reads the
    /// response. This is not a trusted per-packet approval. A delayed packet
    /// cannot safely be recaptured after its original index is reused.
    pub fn capture_response(&self, native: &NativeMessage<'_>, now: Instant) -> Option<Token> {
        let NativeHeader::Response { sender, receiver } = native.header() else {
            return None;
        };
        if sender == 0 {
            return None;
        }
        self.provisional.capture(receiver, now)
    }

    /// Resolve the exact captured candidate. An unrecognized recipient,
    /// expired or conflicting index, wrong token, cookie or transport never
    /// produces a hint. There is intentionally no promotion operation here.
    pub fn correlate_response(
        &self,
        core: &ServerCore,
        token: Token,
        native: &NativeMessage<'_>,
        now: Instant,
    ) -> Option<ResponseHint> {
        let NativeHeader::Response { sender, receiver } = native.header() else {
            return None;
        };
        self.check_owner(core).ok()?;
        if sender == 0
            || core.sessions.lookup(receiver, now).is_some()
            || core.sessions.native_index_busy(sender, now)
            || self
                .server_pending
                .as_ref()
                .is_some_and(|pending| pending.capture(sender, now).is_some())
        {
            return None;
        }
        let candidate = self.provisional.resolve(token, receiver, now)?;
        let peer = core.codecs.intended_peer(native)?;
        self.provisional
            .check_reply(
                token,
                receiver,
                Reply {
                    peer,
                    server: sender,
                },
                now,
            )
            .ok()?;
        Some(ResponseHint {
            route: Route {
                peer,
                profile: candidate.profile,
                address: candidate.address,
            },
            client_index: receiver,
            server_index: sender,
        })
    }

    /// Send only a correlated native response, using the exact candidate
    /// profile. The native socket owner is responsible for provenance.
    /// Completion records a provisional binding, not ClientApproval.
    pub fn forward_response(
        &mut self,
        core: &ServerCore,
        token: Token,
        native: &NativeMessage<'_>,
        output: &mut [u8],
        now: Instant,
        send: impl FnOnce(SocketAddr, &[u8]) -> io::Result<usize>,
    ) -> Result<ResponseHint, BootstrapError> {
        let hint = self
            .correlate_response(core, token, native, now)
            .ok_or(SessionError::Stale)?;
        let converted = core
            .convert(hint.route, native.as_bytes(), output, 1500)
            .map_err(BootstrapError::Rejected)?;
        let reply = Reply {
            peer: hint.route.peer,
            server: hint.server_index,
        };
        let reservation = self
            .provisional
            .reserve_reply(token, hint.client_index, reply, now)?;
        let lease = self
            .leases
            .as_mut()
            .map(|table| {
                table.reserve(token, hint.client_index, hint.server_index, hint.route, now)
            })
            .transpose()?;
        let wire = &output[..converted.length];
        let count = send(hint.route.address, wire).map_err(BootstrapError::Io)?;
        full_send(count, wire.len())?;
        reservation.commit();
        if let Some(lease) = lease {
            lease.commit();
        }
        Ok(hint)
    }

    /// Read only a fully sent provisional response. Never use this hint
    /// as a trusted binding, including on the incoming transport path.
    pub fn sent_response(
        &self,
        core: &ServerCore,
        token: Token,
        client: u32,
        now: Instant,
    ) -> Option<ResponseHint> {
        self.check_owner(core).ok()?;
        let candidate = self.provisional.resolve(token, client, now)?;
        let reply = self.provisional.sent_reply(token, client, now)?;
        if core.sessions.lookup(client, now).is_some()
            || core.sessions.native_index_busy(reply.server, now)
        {
            return None;
        }
        Some(ResponseHint {
            route: Route {
                peer: reply.peer,
                profile: candidate.profile,
                address: candidate.address,
            },
            client_index: client,
            server_index: reply.server,
        })
    }

    /// A native cookie is routed solely to the current provisional token.
    /// It does not identify a peer, publish a binding or extend a deadline.
    pub fn capture_cookie(&self, native: &NativeMessage<'_>, now: Instant) -> Option<Token> {
        let NativeHeader::Cookie { receiver } = native.header() else {
            return None;
        };
        self.provisional.capture(receiver, now)
    }

    pub fn forward_cookie(
        &self,
        core: &ServerCore,
        token: Token,
        native: &NativeMessage<'_>,
        output: &mut [u8],
        now: Instant,
        send: impl FnOnce(SocketAddr, &[u8]) -> io::Result<usize>,
    ) -> Result<(), BootstrapError> {
        self.check_owner(core)?;
        let NativeHeader::Cookie { receiver } = native.header() else {
            return Err(SessionError::Invalid.into());
        };
        if core.sessions.lookup(receiver, now).is_some() {
            return Err(SessionError::Ownership.into());
        }
        let candidate = self
            .provisional
            .resolve(token, receiver, now)
            .ok_or(SessionError::Stale)?;
        let converted =
            core.codecs
                .encode_candidate_cookie(candidate.profile, native, output, 1500)?;
        let wire = &output[..converted.length];
        full_send(
            send(candidate.address, wire).map_err(BootstrapError::Io)?,
            wire.len(),
        )
    }

    /// Count all retired records in this owner (candidate plus lease).
    pub fn expire(&mut self, now: Instant) -> usize {
        self.provisional.expire(now)
            + self.leases.as_mut().map_or(0, |table| table.expire(now))
            + self
                .server_pending
                .as_mut()
                .map_or(0, |table| table.expire(now))
    }
}
