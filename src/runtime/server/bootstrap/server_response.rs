//! Complete a native-initiated provisional handshake, not authentication.

use std::io;
use std::time::Instant;

use super::{Bootstrap, BootstrapError, ResponseHint, full_send};
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::protocol::wire::FrameError;
use crate::runtime::server::ServerCore;
use crate::session::SessionError;
use crate::session::provisional::{Candidate, Reply, Token};

impl Bootstrap {
    fn server_response_hint(
        &self,
        core: &ServerCore,
        candidate: Candidate,
        native: &NativeMessage<'_>,
        now: Instant,
    ) -> Result<(Token, ResponseHint), SessionError> {
        self.check_owner(core)?;
        let NativeHeader::Response { sender, receiver } = native.header() else {
            return Err(SessionError::Invalid);
        };
        let pending = self.server_pending.as_ref().ok_or(SessionError::Stale)?;
        let token = pending.capture(receiver, now).ok_or(SessionError::Stale)?;
        let (expected, peer) = pending
            .unanswered_known(token, receiver, now)
            .ok_or(SessionError::Stale)?;
        if candidate != expected
            || sender == 0
            || core.sessions.lookup(sender, now).is_some()
            || core.sessions.native_index_busy(receiver, now)
            || self.provisional.capture(sender, now).is_some()
        {
            return Err(SessionError::Ownership);
        }
        let table = self.leases.as_ref().ok_or(SessionError::Stale)?;
        if table.occupied_client(sender, now).is_some()
            || table.occupied_server(receiver, now).is_some()
        {
            return Err(SessionError::Ownership);
        }
        let entry = table
            .unique_peer_route(peer, now)
            .ok_or(SessionError::Ownership)?;
        let route = self
            .lease_hint(core, entry, now)
            .ok_or(SessionError::Stale)?
            .route;
        if route.address != candidate.address || route.profile != candidate.profile {
            return Err(SessionError::Ownership);
        }
        Ok((
            token,
            ResponseHint {
                route,
                client_index: sender,
                server_index: receiver,
            },
        ))
    }

    /// Synchronous response handling from the exact source/profile of a
    /// current native initiation. UDP send is not cryptographic approval.
    /// No pending record or working route changes on short/failed send.
    /// After one full send the pending record cannot publish another lease.
    pub fn forward_server_response(
        &mut self,
        core: &ServerCore,
        candidate: Candidate,
        wire: &[u8],
        output: &mut [u8],
        now: Instant,
        send: impl FnOnce(&[u8]) -> io::Result<usize>,
    ) -> Result<ResponseHint, BootstrapError> {
        let converted = core.codecs.decode(candidate.profile, wire, output)?;
        let native = NativeMessage::parse(&output[..converted.length], 1500)
            .map_err(|_| FrameError::InvalidNative)?;
        self.forward_decoded_server_response(core, candidate, &native, now, send)
    }

    pub(super) fn forward_decoded_server_response(
        &mut self,
        core: &ServerCore,
        candidate: Candidate,
        native: &NativeMessage<'_>,
        now: Instant,
        send: impl FnOnce(&[u8]) -> io::Result<usize>,
    ) -> Result<ResponseHint, BootstrapError> {
        let (token, hint) = self.server_response_hint(core, candidate, native, now)?;
        let pending = self.server_pending.as_mut().ok_or(SessionError::Stale)?;
        // This separate provisional table is keyed by the initiator's
        // server index; its reply field stores the responder's client index.
        let reply = pending.reserve_reply(
            token,
            hint.server_index,
            Reply {
                peer: hint.route.peer,
                server: hint.client_index,
            },
            now,
        )?;
        let lease = self.leases.as_mut().ok_or(SessionError::Stale)?.reserve(
            token,
            hint.client_index,
            hint.server_index,
            hint.route,
            now,
        )?;
        let bytes = native.as_bytes();
        full_send(send(bytes).map_err(BootstrapError::Io)?, bytes.len())?;
        reply.commit();
        lease.commit();
        Ok(hint)
    }
}
