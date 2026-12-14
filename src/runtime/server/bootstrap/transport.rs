//! Experimental static provisional transport. No learning, promotion,
//! roaming, expiry extension or independently authorized session.
//! Opt-in leases allow independent same-address rekey routes.

use std::io;
use std::net::SocketAddr;
use std::time::Instant;

use super::{Bootstrap, BootstrapError, ResponseHint, full_send};
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::protocol::wire::FrameError;
use crate::runtime::server::ServerCore;
use crate::session::SessionError;
use crate::session::provisional::Candidate;

impl Bootstrap {
    fn static_client_hint(
        &self,
        core: &ServerCore,
        receiver: u32,
        now: Instant,
    ) -> Option<ResponseHint> {
        if let Some(table) = self.leases.as_ref() {
            return self.lease_hint(core, table.by_server(receiver, now)?, now);
        }
        let (token, client) = self.provisional.capture_server(receiver, now)?;
        self.sent_response(core, token, client, now)
    }

    fn static_native_hint(
        &self,
        core: &ServerCore,
        receiver: u32,
        now: Instant,
    ) -> Option<ResponseHint> {
        if let Some(table) = self.leases.as_ref() {
            return self.lease_hint(core, table.by_client(receiver, now)?, now);
        }
        let token = self.provisional.capture(receiver, now)?;
        self.sent_response(core, token, receiver, now)
    }

    /// Forward only on the exact address/profile whose provisional native
    /// response has already been sent. This is a fixed, short-lived
    /// routing hint: only native WireGuard can authenticate this payload.
    /// Never turn the observed counter or successful send into approval.
    pub fn forward_static_client(
        &self,
        core: &ServerCore,
        candidate: Candidate,
        wire: &[u8],
        output: &mut [u8],
        now: Instant,
        send: impl FnOnce(&[u8]) -> io::Result<usize>,
    ) -> Result<(), BootstrapError> {
        self.check_owner(core)?;
        let converted = core.codecs.decode(candidate.profile, wire, output)?;
        let native = NativeMessage::parse(&output[..converted.length], 1500)
            .map_err(|_| FrameError::InvalidNative)?;
        self.forward_decoded_static_client(core, candidate, &native, now, send)
    }

    pub(super) fn forward_decoded_static_client(
        &self,
        core: &ServerCore,
        candidate: Candidate,
        native: &NativeMessage<'_>,
        now: Instant,
        send: impl FnOnce(&[u8]) -> io::Result<usize>,
    ) -> Result<(), BootstrapError> {
        let NativeHeader::Transport { receiver, .. } = native.header() else {
            return Err(SessionError::Invalid.into());
        };
        let hint = self
            .static_client_hint(core, receiver, now)
            .ok_or(SessionError::Stale)?;
        if candidate.address != hint.route.address || candidate.profile != hint.route.profile {
            return Err(SessionError::Ownership.into());
        }
        let bytes = native.as_bytes();
        full_send(send(bytes).map_err(BootstrapError::Io)?, bytes.len())
    }

    /// The caller must receive this message from the fixed connected
    /// native endpoint and send synchronously. No queued or retained plan.
    pub fn forward_static_native(
        &self,
        core: &ServerCore,
        native: &NativeMessage<'_>,
        output: &mut [u8],
        now: Instant,
        send: impl FnOnce(SocketAddr, &[u8]) -> io::Result<usize>,
    ) -> Result<(), BootstrapError> {
        self.check_owner(core)?;
        let NativeHeader::Transport { receiver, .. } = native.header() else {
            return Err(SessionError::Invalid.into());
        };
        let hint = self
            .static_native_hint(core, receiver, now)
            .ok_or(SessionError::Stale)?;
        let converted = core
            .convert(hint.route, native.as_bytes(), output, 1500)
            .map_err(BootstrapError::Rejected)?;
        let wire = &output[..converted.length];
        full_send(
            send(hint.route.address, wire).map_err(BootstrapError::Io)?,
            wire.len(),
        )
    }
}
