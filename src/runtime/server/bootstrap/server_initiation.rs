//! First half of the native-initiated handshake experiment.
//! No external response is admitted and no new working route is published.

use std::io;
use std::net::SocketAddr;
use std::time::Instant;

use super::{Bootstrap, BootstrapError, full_send};
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::runtime::server::ServerCore;
use crate::session::SessionError;
use crate::session::provisional::{Candidate, Provisional, Token};

impl Bootstrap {
    /// Opt in to a distinct bounded native-initiated correlation table.
    /// The ordinary static and rehandshake modes are unchanged.
    pub fn with_server_initiation_leases(core: &ServerCore) -> Result<Self, BootstrapError> {
        let mut owner = Self::with_rehandshake_leases(core)?;
        owner.server_pending = Some(Provisional::new()?);
        Ok(owner)
    }

    /// Forward an initiation from the connected native socket only to an
    /// unambiguous previously correlated recipient route. MAC1 selects
    /// the recipient; it does not authenticate an external source.
    /// A complete send records a 15-second correlation, not a session.
    pub fn forward_server_initiation(
        &mut self,
        core: &ServerCore,
        native: &NativeMessage<'_>,
        output: &mut [u8],
        now: Instant,
        send: impl FnOnce(SocketAddr, &[u8]) -> io::Result<usize>,
    ) -> Result<Token, BootstrapError> {
        self.check_owner(core)?;
        let NativeHeader::Initiation { sender } = native.header() else {
            return Err(SessionError::Invalid.into());
        };
        let peer = core
            .codecs
            .intended_peer(native)
            .ok_or(SessionError::Ownership)?;
        let table = self.leases.as_ref().ok_or(SessionError::Stale)?;
        if sender == 0
            || core.sessions.native_index_busy(sender, now)
            || table.occupied_server(sender, now).is_some()
            || self.provisional.capture_server(sender, now).is_some()
        {
            return Err(SessionError::Ownership.into());
        }
        let entry = table
            .unique_peer_route(peer, now)
            .ok_or(SessionError::Ownership)?;
        let route = self
            .lease_hint(core, entry, now)
            .ok_or(SessionError::Stale)?
            .route;
        let converted = core
            .convert(route, native.as_bytes(), output, 1500)
            .map_err(BootstrapError::Rejected)?;
        let pending = self.server_pending.as_mut().ok_or(SessionError::Stale)?;
        let candidate = Candidate {
            address: route.address,
            profile: route.profile,
        };
        let reservation = pending.reserve_known(candidate, peer, native, now)?;
        let wire = &output[..converted.length];
        full_send(
            send(route.address, wire).map_err(BootstrapError::Io)?,
            wire.len(),
        )?;
        Ok(reservation.commit())
    }
}
