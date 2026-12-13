//! A fixed pair of pre-authorized endpoints. No discovery, roaming or routing.

use std::io::{self, ErrorKind};
use std::net::SocketAddr;

use zeroize::Zeroizing;

use super::component::{ComponentAccounting, ComponentError};
use super::lifecycle::{Action, StopReason};
use crate::config::general::Mode;
use crate::config::profile_set::ProfileSet;
use crate::protocol::wire::{Conversion, FrameError, WireProfile};
use crate::transport::{Endpoint, Limits, Step, UdpBridge};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartError {
    UnsupportedProfile,
    Transport(ErrorKind),
    Accounting(ComponentError),
}

/// Endpoints are in listen/remote order, as in the reference. In reverse
/// mode the listener receives wire frames and the remote sends native ones.
pub struct FixedPair {
    pub listener: Endpoint,
    pub remote: Endpoint,
    pub limits: Limits,
    pub udp_window: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Poll {
    pub io: Step,
    pub outbound_rejection: Option<FrameError>,
    pub inbound_rejection: Option<FrameError>,
}

struct Live {
    udp: UdpBridge,
    profile: WireProfile,
    normal: bool,
    scratch: Zeroizing<[u8; 1501]>,
    udp_window: usize,
}

/// Own the codec and both sockets together. Explicit stop releases both
/// before reporting completion. Drop also cancels all remaining traffic.
pub struct FixedAdapter {
    live: Option<Live>,
    sockets: ComponentAccounting,
}

fn select(profiles: &ProfileSet<'_>, mode: Mode) -> Result<WireProfile, StartError> {
    let keys = profiles.keys();
    if mode == Mode::Server
        || profiles.summary().profile_count != 1
        || profiles.primary().junk_count != 0
        || profiles.templates().values.iter().any(Option::is_some)
        || *keys.server.as_bytes() == [0; 32]
        || keys
            .client
            .as_ref()
            .is_none_or(|key| *key.as_bytes() == [0; 32])
    {
        return Err(StartError::UnsupportedProfile);
    }
    WireProfile::new(profiles, mode, 0).map_err(|_| StartError::UnsupportedProfile)
}

fn mapped(
    result: Result<Conversion, FrameError>,
    rejection: &mut Option<FrameError>,
) -> io::Result<usize> {
    result.map(|frame| frame.length).map_err(|error| {
        *rejection = Some(error);
        ErrorKind::InvalidData.into()
    })
}

impl Live {
    fn poll(&mut self) -> Poll {
        let mut outbound_rejection = None;
        let mut inbound_rejection = None;
        let map = |encode: bool, input: &[u8], output: &mut [u8]| {
            if encode {
                self.profile.encode(input, output, self.udp_window)
            } else {
                self.profile.decode(input, output)
            }
        };
        let io = self.udp.step_mapped(
            &mut self.scratch[..],
            |input, output| mapped(map(self.normal, input, output), &mut outbound_rejection),
            |input, output| mapped(map(!self.normal, input, output), &mut inbound_rejection),
        );
        Poll {
            io,
            outbound_rejection,
            inbound_rejection,
        }
    }
}

impl FixedAdapter {
    pub fn bind(
        pair: FixedPair,
        profiles: &ProfileSet<'_>,
        mode: Mode,
    ) -> Result<Self, StartError> {
        let profile = select(profiles, mode)?;
        if pair.limits.max_payload > 1500 {
            return Err(StartError::Transport(ErrorKind::InvalidInput));
        }
        let udp = UdpBridge::bind(pair.listener, pair.remote, pair.limits)
            .map_err(|e| StartError::Transport(e.kind()))?;
        let mut sockets = ComponentAccounting::new(2);
        sockets.reserve(2).map_err(StartError::Accounting)?;
        sockets
            .apply(Action::Start)
            .map_err(StartError::Accounting)?;
        Ok(Self {
            sockets,
            live: Some(Live {
                udp,
                profile,
                normal: mode == Mode::Normal,
                scratch: Zeroizing::new([0; 1501]),
                udp_window: pair.udp_window,
            }),
        })
    }

    pub fn sockets(&self) -> &ComponentAccounting {
        &self.sockets
    }

    pub fn addresses(&self) -> io::Result<(SocketAddr, SocketAddr)> {
        self.live
            .as_ref()
            .ok_or(ErrorKind::NotConnected)?
            .udp
            .addresses()
    }

    /// The caller sets the polling cadence. No autonomous forwarding after stop.
    pub fn step(&mut self) -> Option<Poll> {
        self.live.as_mut().map(Live::poll)
    }

    pub fn stop(&mut self, reason: StopReason) -> Result<(), ComponentError> {
        self.sockets.apply(Action::RequestStop(reason))?;
        if let Some(owner) = self.live.take() {
            drop(owner);
            self.sockets.release(2)?;
        }
        self.sockets.apply(Action::CompleteStop)?;
        Ok(())
    }
}
