//! Keep the current pair forwarding while a DNS replacement proves responsive.
//! Only one prospective socket can exist alongside the two running sockets.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::family::{WINDOW, replied};
use super::{ComponentError, Discarded, FixedAdapter, Poll, RemoteEpoch, ReplaceError};
use crate::dns::Candidates;
use crate::protocol::native::{NativeHeader, NativeMessage};
use crate::transport::{Endpoint, Port};

/// Independently authorized endpoints, in preferred order. Both must occur
/// in this DNS answer and use the active port. A single family is sufficient.
#[derive(Clone, Copy)]
pub struct RouteChoice {
    pub preferred: Endpoint,
    pub alternate: Option<Endpoint>,
}

impl RouteChoice {
    pub(in crate::runtime) fn listed(self, answer: Candidates) -> bool {
        let contains = |peer| answer.v4 == Some(peer) || answer.v6 == Some(peer);
        let first = self.preferred.peer;
        contains(first)
            && self.alternate.is_none_or(|other| {
                other.peer.is_ipv4() != first.is_ipv4()
                    && other.peer.port() == first.port()
                    && contains(other.peer)
            })
    }
}

struct Request {
    frame: Zeroizing<[u8; 1500]>,
    length: usize,
    sender: u32,
    sent: Option<Instant>,
    contacted: bool,
}

impl Request {
    fn capture(native: &[u8], wire: &[u8]) -> Option<Self> {
        let NativeHeader::Initiation { sender } = NativeMessage::parse(native, 1500).ok()?.header()
        else {
            return None;
        };
        let mut frame = Zeroizing::new([0; 1500]);
        frame.get_mut(..wire.len())?.copy_from_slice(wire);
        Some(Self {
            frame,
            length: wire.len(),
            sender,
            sent: None,
            contacted: false,
        })
    }
}

pub(in crate::runtime) enum Verdict {
    Pending,
    Approved,
    Expired,
}

pub(in crate::runtime) struct Probe {
    epoch: RemoteEpoch,
    port: Option<Port>,
    next: Option<Endpoint>,
    deadline: Instant,
    delay: Duration,
    request: Option<Request>,
}

impl Probe {
    pub(in crate::runtime) fn open(
        adapter: &mut FixedAdapter,
        epoch: RemoteEpoch,
        choice: RouteChoice,
        now: Instant,
        interval: Duration,
        delay: Duration,
    ) -> Result<Box<Self>, ReplaceError> {
        adapter.check_remote(&epoch)?;
        let deadline = now
            .checked_add(interval.min(WINDOW))
            .ok_or(ReplaceError::Transport(ErrorKind::InvalidInput))?;
        adapter
            .sockets
            .reserve(1)
            .map_err(ReplaceError::Accounting)?;
        let mut next = choice.alternate;
        let opened = choice
            .preferred
            .open()
            .or_else(|first| next.take().ok_or(first)?.open());
        let port = match opened {
            Ok(port) => port,
            Err(error) => {
                adapter
                    .sockets
                    .release(1)
                    .map_err(ReplaceError::Accounting)?;
                return Err(ReplaceError::Transport(error.kind()));
            }
        };
        Ok(Box::new(Self {
            epoch,
            port: Some(port),
            next,
            deadline,
            delay,
            request: None,
        }))
    }

    /// Check the current socket before rotating. A reply already queued
    /// at the delay boundary gets priority over switching to the other family.
    pub(in crate::runtime) fn check(
        &mut self,
        adapter: &FixedAdapter,
        now: Instant,
        approve: &mut impl FnMut(SocketAddr, &[u8]) -> bool,
    ) -> Result<Verdict, ReplaceError> {
        adapter.check_remote(&self.epoch)?;
        if now >= self.deadline {
            return Ok(Verdict::Expired);
        }
        let Some(request) = &mut self.request else {
            return Ok(Verdict::Pending);
        };
        let live = adapter.live.as_ref().ok_or(ReplaceError::Stopped)?;
        let port = self.port.as_ref().ok_or(ReplaceError::Stale)?;
        if let Some(sent) = request.sent {
            if request.contacted && replied(port, live, request.sender, live.limit, approve) {
                return Ok(Verdict::Approved);
            }
            if now.saturating_duration_since(sent) >= self.delay {
                if let Some(endpoint) = self.next.take() {
                    // Retire before binding so the three-socket limit holds.
                    self.port = None;
                    self.port = Some(
                        endpoint
                            .open()
                            .map_err(|e| ReplaceError::Transport(e.kind()))?,
                    );
                    request.sent = None;
                    request.contacted = false;
                }
            }
        }
        Ok(Verdict::Pending)
    }

    /// Keep both old directions live. Copy only an admitted initiation and
    /// never forward ordinary client data to an unconfirmed candidate.
    pub(in crate::runtime) fn forward(
        &mut self,
        adapter: &mut FixedAdapter,
        now: Instant,
    ) -> Option<Poll> {
        let live = adapter.live.as_mut()?;
        let poll = live.poll_observed(|native, wire| {
            if let Some(request) = Request::capture(native, wire) {
                self.request = Some(request);
            }
        });
        if let (Some(request), Some(port)) = (&mut self.request, &self.port) {
            let retry = self.delay.max(Duration::from_millis(250));
            if request
                .sent
                .is_none_or(|sent| now.saturating_duration_since(sent) >= retry)
            {
                // Consume at most one pre-existing datagram per step. Only
                // start a request after observing an empty receive queue.
                if !request.contacted
                    && !matches!(port.read(&mut [0; 1]), Err(e) if e.kind() == ErrorKind::WouldBlock)
                {
                    return Some(poll);
                }
                request.sent = Some(now);
                request.contacted |= port.send(&request.frame[..request.length]).is_ok();
            }
        }
        Some(poll)
    }

    pub(in crate::runtime) fn cancel(
        self,
        adapter: &mut FixedAdapter,
    ) -> Result<(), ComponentError> {
        drop(self);
        adapter.sockets.release(1)
    }

    pub(in crate::runtime) fn install(
        mut self,
        adapter: &mut FixedAdapter,
    ) -> Result<Discarded, ReplaceError> {
        let result = self.publish(adapter);
        self.cancel(adapter).map_err(ReplaceError::Accounting)?;
        result
    }

    fn publish(&mut self, adapter: &mut FixedAdapter) -> Result<Discarded, ReplaceError> {
        adapter.check_remote(&self.epoch)?;
        let live = adapter.live.as_mut().ok_or(ReplaceError::Stopped)?;
        let port = self.port.take().ok_or(ReplaceError::Stale)?;
        let (outbound, inbound) = live.udp.install_remote(port);
        live.remote = RemoteEpoch(Arc::new(()));
        Ok(Discarded { outbound, inbound })
    }
}
