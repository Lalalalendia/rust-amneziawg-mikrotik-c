//! Shared-socket bootstrap experiment for unknown client initiation routes.
//! Native response evidence is correlative, not external-source authentication.
//! This is deliberately separate from ClientApproval and live UDP ownership.

use std::io::{self, ErrorKind};
use std::time::Instant;

use super::{ServerCore, ServerError};
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::protocol::wire::FrameError;
use crate::session::provisional::{Candidate, Provisional, Token};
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

pub struct Bootstrap {
    provisional: Provisional,
}

impl Bootstrap {
    pub fn new() -> Result<Self, BootstrapError> {
        Ok(Self {
            provisional: Provisional::new()?,
        })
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
        let converted = core.codecs.decode(candidate.profile, wire, output)?;
        let native = NativeMessage::parse(&output[..converted.length], 1500)
            .map_err(|_| FrameError::InvalidNative)?;
        let NativeHeader::Initiation { sender } = native.header() else {
            return Err(SessionError::Invalid.into());
        };
        if core.sessions.lookup(sender, now).is_some() {
            return Err(SessionError::Ownership.into());
        }
        let reservation = self.provisional.reserve(candidate, &native, now)?;
        let bytes = native.as_bytes();
        let count = send(bytes).map_err(BootstrapError::Io)?;
        if count != bytes.len() {
            return Err(BootstrapError::Io(ErrorKind::WriteZero.into()));
        }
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
        if sender == 0 || core.sessions.lookup(receiver, now).is_some() {
            return None;
        }
        let candidate = self.provisional.resolve(token, receiver, now)?;
        let peer = core.codecs.intended_peer(native)?;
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

    pub fn expire(&mut self, now: Instant) -> usize {
        self.provisional.expire(now)
    }
}
