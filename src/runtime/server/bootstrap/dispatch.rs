//! One decode per datagram, shared by the explicit compatibility service.

use std::io;
use std::net::SocketAddr;
use std::time::Instant;

use super::{Bootstrap, BootstrapError};
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::protocol::wire::FrameError;
use crate::runtime::server::ServerCore;
use crate::session::SessionError;
use crate::session::provisional::Candidate;

impl Bootstrap {
    /// The socket owner supplies an explicitly admitted source and profile.
    /// Decoding once does not authenticate the external sender.
    pub fn forward_client_datagram(
        &mut self,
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
        match native.header() {
            NativeHeader::Initiation { .. } => self
                .forward_decoded_initiation(core, candidate, &native, now, send)
                .map(|_| ()),
            NativeHeader::Response { .. } => self
                .forward_decoded_server_response(core, candidate, &native, now, send)
                .map(|_| ()),
            NativeHeader::Transport { .. } => {
                self.forward_decoded_static_client(core, candidate, &native, now, send)
            }
            NativeHeader::Cookie { .. } => Err(SessionError::Invalid.into()),
        }
    }

    /// The caller must receive native bytes from its connected backend.
    /// All route publication remains transactional.
    pub fn forward_native_datagram(
        &mut self,
        core: &ServerCore,
        bytes: &[u8],
        output: &mut [u8],
        now: Instant,
        send: impl FnOnce(SocketAddr, &[u8]) -> io::Result<usize>,
    ) -> Result<(), BootstrapError> {
        self.check_owner(core)?;
        let native = NativeMessage::parse(bytes, 1500).map_err(|_| FrameError::InvalidNative)?;
        match native.header() {
            NativeHeader::Initiation { .. } => self
                .forward_server_initiation(core, &native, output, now, send)
                .map(|_| ()),
            NativeHeader::Response { .. } => {
                let token = self
                    .capture_response(&native, now)
                    .ok_or(SessionError::Stale)?;
                self.forward_response(core, token, &native, output, now, send)
                    .map(|_| ())
            }
            NativeHeader::Cookie { .. } => {
                let token = self
                    .capture_cookie(&native, now)
                    .ok_or(SessionError::Stale)?;
                self.forward_cookie(core, token, &native, output, now, send)
            }
            NativeHeader::Transport { .. } => {
                self.forward_static_native(core, &native, output, now, send)
            }
        }
    }
}
