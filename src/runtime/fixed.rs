//! A fixed pair of pre-authorized endpoints. No discovery, roaming or routing.

mod bank;
pub mod driver;
pub mod family;
pub(super) mod probe;
pub mod profiles;

use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::sync::Arc;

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

/// A control-plane ticket for one live remote. A held Arc prevents address
/// reuse from making a late result valid for another generation or owner.
#[derive(Clone)]
pub struct RemoteEpoch(Arc<()>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Discarded {
    pub outbound: usize,
    pub inbound: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplaceError {
    Stopped,
    Stale,
    Transport(ErrorKind),
    Accounting(ComponentError),
}

struct Live {
    remote: RemoteEpoch,
    udp: UdpBridge,
    profile: WireProfile,
    alternatives: Option<Box<bank::ProfileBank>>,
    normal: bool,
    scratch: Zeroizing<[u8; 1501]>,
    udp_window: usize,
    limit: usize,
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
        self.poll_observed(|_, _| {})
    }

    /// The observer only sees successfully encoded, newly admitted packets.
    /// Retries of blocked writes never invoke it a second time.
    fn poll_observed(&mut self, admitted: impl FnOnce(&[u8], &[u8])) -> Poll {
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
            |input, output| {
                let length = mapped(map(self.normal, input, output), &mut outbound_rejection)?;
                if self.normal {
                    admitted(input, &output[..length]);
                }
                Ok(length)
            },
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
        if profiles.summary().profile_count != 1 {
            return Err(StartError::UnsupportedProfile);
        }
        let profile = select(profiles, mode)?;
        Self::bind_selected(pair, profile, mode, None)
    }

    fn bind_selected(
        pair: FixedPair,
        profile: WireProfile,
        mode: Mode,
        alternatives: Option<Box<bank::ProfileBank>>,
    ) -> Result<Self, StartError> {
        if pair.limits.max_payload > 1500 {
            return Err(StartError::Transport(ErrorKind::InvalidInput));
        }
        let udp = UdpBridge::bind(pair.listener, pair.remote, pair.limits)
            .map_err(|e| StartError::Transport(e.kind()))?;
        let mut sockets = ComponentAccounting::new(3);
        sockets.reserve(2).map_err(StartError::Accounting)?;
        sockets
            .apply(Action::Start)
            .map_err(StartError::Accounting)?;
        Ok(Self {
            sockets,
            live: Some(Live {
                remote: RemoteEpoch(Arc::new(())),
                udp,
                profile,
                alternatives,
                normal: mode == Mode::Normal,
                scratch: Zeroizing::new([0; 1501]),
                udp_window: pair.udp_window,
                limit: pair.limits.max_payload,
            }),
        })
    }

    pub(super) fn remote_peer(&self) -> Option<SocketAddr> {
        self.live.as_ref().map(|live| live.udp.remote_peer())
    }

    pub(super) fn active_mode(&self) -> Option<Mode> {
        self.live.as_ref().map(|live| {
            if live.normal {
                Mode::Normal
            } else {
                Mode::Reverse
            }
        })
    }

    pub(super) fn check_remote(&self, observed: &RemoteEpoch) -> Result<(), ReplaceError> {
        let live = self.live.as_ref().ok_or(ReplaceError::Stopped)?;
        if Arc::ptr_eq(&observed.0, &live.remote.0) {
            Ok(())
        } else {
            Err(ReplaceError::Stale)
        }
    }

    /// Take a ticket before starting DNS or another asynchronous observation.
    pub fn remote_epoch(&self) -> Option<RemoteEpoch> {
        self.live.as_ref().map(|live| live.remote.clone())
    }

    /// Replace the remote for this same profile. The caller must independently
    /// authorize the endpoint. A connected UDP socket does not prove liveness.
    pub fn replace_remote(
        &mut self,
        observed: &RemoteEpoch,
        next: Endpoint,
    ) -> Result<Discarded, ReplaceError> {
        self.check_remote(observed)?;
        let live = self.live.as_mut().ok_or(ReplaceError::Stopped)?;
        self.sockets.reserve(1).map_err(ReplaceError::Accounting)?;
        let result = live.udp.replace_remote(next);
        self.sockets.release(1).map_err(ReplaceError::Accounting)?;
        let (outbound, inbound) = result.map_err(|e| ReplaceError::Transport(e.kind()))?;
        live.remote = RemoteEpoch(Arc::new(()));
        Ok(Discarded { outbound, inbound })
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

    /// Readiness observation only. A borrow cannot outlive this owner or a
    /// socket replacement. The caller must not perform I/O through the handles.
    #[cfg(target_os = "linux")]
    pub fn readiness_fds(&self) -> Option<[std::os::fd::BorrowedFd<'_>; 2]> {
        self.live.as_ref().map(|live| live.udp.readiness_fds())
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
