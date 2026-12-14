//! Shared server-mode wire layouts and bounded recipient MAC1 material.
//! The caller owns session authorization; MAC1 names a recipient, not a sender.

use super::profile::{
    Conversion, FrameError, MAX_FRAME, Material, WireProfile, derive, mac_offset,
};
use crate::config::general::Mode;
use crate::config::keys::MAX_SERVER_PEERS;
use crate::config::profile_set::ProfileSet;
use crate::crypto::hash::verify_blake2s128;
use crate::protocol::native::{MessageKind, NativeMessage};

#[cfg(test)]
mod tests;

/// Construct once for one immutable, admitted server configuration. At most
/// four layouts and 256 recipient MAC1 keys; no peer-by-profile matrix.
/// Peer slots follow the completed direct list, or the sole legacy client
/// when that list is empty. No implicit legacy fallback for an unknown peer.
pub struct ServerCodecs {
    layouts: [Option<WireProfile>; 4],
    peers: Vec<Material>,
}

impl ServerCodecs {
    pub fn new(profiles: &ProfileSet<'_>) -> Result<Self, FrameError> {
        let keys = profiles.keys();
        if keys.server.as_bytes() == &[0; 32] {
            return Err(FrameError::Profile);
        }
        let admitted = if keys.direct_peers.is_empty() {
            std::slice::from_ref(keys.client.as_ref().ok_or(FrameError::Profile)?)
        } else {
            keys.direct_peers.as_slice()
        };
        if admitted.is_empty() || admitted.len() > MAX_SERVER_PEERS {
            return Err(FrameError::Profile);
        }
        let mut peers = Vec::new();
        peers
            .try_reserve_exact(admitted.len())
            .map_err(|_| FrameError::Profile)?;
        for public in admitted {
            peers.push(derive(public.as_bytes()).ok_or(FrameError::Profile)?);
        }
        let count = usize::from(profiles.summary().profile_count);
        if !(1..=4).contains(&count) {
            return Err(FrameError::Profile);
        }
        let mut layouts = [None, None, None, None];
        for (index, slot) in layouts.iter_mut().take(count).enumerate() {
            let mut codec = WireProfile::new(profiles, Mode::Server, index)?;
            // Outbound MAC1 must always come from the selected peer slot.
            codec.outgoing = None;
            *slot = Some(codec);
        }
        Ok(Self { layouts, peers })
    }

    pub fn peer_count(&self) -> usize {
        self.peers.len()
    }

    pub fn profile_count(&self) -> usize {
        self.layouts.iter().flatten().count()
    }

    fn layout(&self, profile: u8) -> Result<&WireProfile, FrameError> {
        self.layouts
            .get(usize::from(profile))
            .and_then(Option::as_ref)
            .ok_or(FrameError::Profile)
    }

    /// Identify the intended recipient of a native initiation/response.
    /// The public-key-derived MAC is not proof of sender authentication.
    /// Unknown and ambiguous matches have no destination.
    pub fn intended_peer(&self, native: &NativeMessage<'_>) -> Option<u8> {
        let offset = mac_offset(native.kind())?;
        let bytes = native.as_bytes();
        let mut matches = self.peers.iter().enumerate().filter(|(_, key)| {
            verify_blake2s128(key, &bytes[..offset], &bytes[offset..offset + 16])
        });
        let (index, _) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        u8::try_from(index).ok()
    }

    /// The trusted routing owner supplies the exact peer and profile. A
    /// native handshake must already name that recipient before any rewrite.
    /// Transport and cookie packets have no recipient MAC1; the caller must
    /// validate their current session binding independently.
    pub fn encode(
        &self,
        peer: u8,
        profile: u8,
        native: &[u8],
        output: &mut [u8],
        udp_window: usize,
    ) -> Result<Conversion, FrameError> {
        let layout = self.layout(profile)?;
        let key = self
            .peers
            .get(usize::from(peer))
            .ok_or(FrameError::Profile)?;
        let message =
            NativeMessage::parse(native, MAX_FRAME).map_err(|_| FrameError::InvalidNative)?;
        if mac_offset(message.kind()).is_some_and(|offset| {
            !verify_blake2s128(key, &native[..offset], &native[offset..offset + 16])
        }) {
            return Err(FrameError::InvalidNative);
        }
        layout.encode_admitted(&message, output, udp_window, Some(key))
    }

    /// A native cookie has no recipient MAC1. Before an initiation has
    /// identified a peer, the provisional route supplies only its profile.
    /// No other native message is admitted by this peerless conversion.
    pub(crate) fn encode_candidate_cookie(
        &self,
        profile: u8,
        native: &NativeMessage<'_>,
        output: &mut [u8],
        udp_window: usize,
    ) -> Result<Conversion, FrameError> {
        if native.kind() != MessageKind::Cookie {
            return Err(FrameError::InvalidNative);
        }
        self.layout(profile)?
            .encode_admitted(native, output, udp_window, None)
    }

    /// Client messages name the same native server, regardless of peer slot.
    /// Decode only the explicitly selected profile. No peer identification or
    /// session admission is performed here.
    pub fn decode(
        &self,
        profile: u8,
        wire: &[u8],
        output: &mut [u8],
    ) -> Result<Conversion, FrameError> {
        self.layout(profile)?.decode(wire, output)
    }
}
