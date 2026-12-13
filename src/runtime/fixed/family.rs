//! Bounded, single-owner dual-stack startup for a normal fixed profile.
//! Both peer addresses must be independently approved before binding.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use zeroize::{Zeroize, Zeroizing};

use super::{FixedAdapter, FixedPair, Live, StartError, WireProfile};
use crate::config::general::{GeneralConfig, Mode};
use crate::config::profile_set::ProfileSet;
use crate::dns::{Candidates, Query, Rotation};
use crate::protocol::native::{NativeHeader, NativeMessage, RESPONSE_BYTES};
use crate::transport::{Endpoint, Port};

pub(super) const WINDOW: Duration = Duration::from_secs(15);
const RETRY_FLOOR: Duration = Duration::from_millis(250);
const SLOWEST: Duration = Duration::from_secs(5);

fn recovery_span(config: &GeneralConfig) -> Duration {
    if !matches!(&config.remote.ports[..], [range] if range.low == range.high) {
        return WINDOW;
    }
    let seconds = u64::try_from(config.timeout_seconds)
        .ok()
        .filter(|seconds| *seconds > 0)
        .unwrap_or(180);
    Duration::from_secs((seconds / 5).max(1) * 5)
}

fn retry_interval(delay: Duration, quiet: Duration) -> Duration {
    let base = if delay.is_zero() { RETRY_FLOOR } else { delay };
    // 13 doublings already saturate even the smallest positive delay (1 ms).
    let windows = (quiet.as_secs() / WINDOW.as_secs()).min(13);
    (base * (1_u32 << windows)).min(SLOWEST)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DialStatus {
    Waiting,
    Primary,
    Alternate,
    TimedOut,
    OtherTraffic,
    Unavailable(ErrorKind),
    PrimaryUnavailable(ErrorKind),
}

struct Replay {
    frame: Zeroizing<[u8; 1500]>,
    length: usize,
    sender: u32,
    sent: Instant,
    last_attempt: Option<Instant>,
    contacted: bool,
}

struct Trial {
    alternate: Port,
    started: Instant,
    deadline: Instant,
    recovery: bool,
    delay: Duration,
    limit: usize,
    replay: Option<Replay>,
}

/// Own the startup sockets until selection, timeout or explicit cancellation.
/// Only the latest admitted native initiation is eligible for duplication.
pub struct FamilyDial {
    adapter: FixedAdapter,
    trial: Option<Trial>,
    status: DialStatus,
}

fn validate(
    config: &GeneralConfig,
    candidates: Candidates,
    first: SocketAddr,
    other: SocketAddr,
) -> Result<Duration, StartError> {
    let bad = StartError::Transport(ErrorKind::InvalidInput);
    let (v4, v6) = if first.is_ipv4() {
        (first, other)
    } else {
        (other, first)
    };
    if config.mode != Mode::Normal
        || !matches!(config.remote.host, crate::config::endpoint::Host::Dns(_))
        || config.dns_server.is_some()
        || !v4.is_ipv4()
        || !v6.is_ipv6()
        || v4.port() != v6.port()
        || candidates.v4 != Some(v4)
        || candidates.v6 != Some(v6)
        || !(0..=5000).contains(&config.family_delay_ms)
    {
        return Err(bad);
    }
    Query::new(&config.remote, first.port(), None, Rotation::Keep).map_err(|_| bad)?;
    let delay = u64::try_from(config.family_delay_ms).map_err(|_| bad)?;
    Ok(Duration::from_millis(delay))
}

impl FamilyDial {
    /// The caller orders, authorizes and supplies the bind policies for both
    /// resolved endpoints. An unusable alternate leaves the primary available.
    pub fn bind(
        pair: FixedPair,
        profiles: &ProfileSet<'_>,
        config: &GeneralConfig,
        candidates: Candidates,
        alternate: Endpoint,
        now: Instant,
    ) -> Result<Self, StartError> {
        let delay = validate(config, candidates, pair.remote.peer, alternate.peer)?;
        let deadline = now
            .checked_add(WINDOW)
            .ok_or(StartError::Transport(ErrorKind::InvalidInput))?;
        let limit = pair.limits.max_payload;
        let fallback = FixedPair {
            remote: alternate,
            ..pair
        };
        let mut adapter = match FixedAdapter::bind(pair, profiles, config.mode) {
            Ok(adapter) => adapter,
            Err(StartError::Transport(
                kind @ (ErrorKind::AddrNotAvailable
                | ErrorKind::AddrInUse
                | ErrorKind::NetworkUnreachable
                | ErrorKind::HostUnreachable
                | ErrorKind::Unsupported),
            )) => {
                let adapter = FixedAdapter::bind(fallback, profiles, config.mode)?;
                return Ok(Self {
                    adapter,
                    trial: None,
                    status: DialStatus::PrimaryUnavailable(kind),
                });
            }
            Err(error) => return Err(error),
        };
        adapter.sockets.reserve(1).map_err(StartError::Accounting)?;
        let (trial, status) = match alternate.open() {
            Ok(alternate) => (
                Some(Trial {
                    alternate,
                    started: now,
                    deadline,
                    recovery: false,
                    delay,
                    limit,
                    replay: None,
                }),
                DialStatus::Waiting,
            ),
            Err(error) => {
                adapter.sockets.release(1).map_err(StartError::Accounting)?;
                (None, DialStatus::Unavailable(error.kind()))
            }
        };
        Ok(Self {
            adapter,
            trial,
            status,
        })
    }

    /// Continue a silent startup up to the reconnect or port-retry budget.
    /// While comparing, poll also forwards one local datagram to the primary.
    /// This does not start or reset a background timer.
    pub fn bind_recovering(
        pair: FixedPair,
        profiles: &ProfileSet<'_>,
        config: &GeneralConfig,
        candidates: Candidates,
        alternate: Endpoint,
        now: Instant,
    ) -> Result<Self, StartError> {
        let deadline = now
            .checked_add(recovery_span(config))
            .ok_or(StartError::Transport(ErrorKind::InvalidInput))?;
        let mut dial = Self::bind(pair, profiles, config, candidates, alternate, now)?;
        if let Some(trial) = &mut dial.trial {
            trial.deadline = deadline;
            trial.recovery = true;
        }
        Ok(dial)
    }

    pub fn addresses(&self) -> std::io::Result<(SocketAddr, SocketAddr)> {
        self.adapter.addresses()
    }

    /// Approve a decoded, correlated reply without blocking. Header matching
    /// alone is not peer authentication. Rejected replies are discarded.
    pub fn poll(
        &mut self,
        now: Instant,
        mut approve: impl FnMut(SocketAddr, &[u8]) -> bool,
    ) -> Result<DialStatus, super::ComponentError> {
        if let (Some(trial), Some(live)) = (&mut self.trial, &mut self.adapter.live) {
            self.status = trial.advance(live, now, &mut approve);
            live.scratch.zeroize();
            if self.status != DialStatus::Waiting {
                self.finish()?;
            }
        }
        Ok(self.status)
    }

    fn finish(&mut self) -> Result<(), super::ComponentError> {
        if let Some(trial) = self.trial.take() {
            if let (DialStatus::Alternate, Some(live)) = (self.status, &mut self.adapter.live) {
                live.udp.install_remote(trial.alternate);
            }
            self.adapter.sockets.release(1)?;
        }
        Ok(())
    }

    /// Taking the adapter early cancels the comparison and keeps the primary.
    pub fn into_adapter(mut self) -> Result<FixedAdapter, super::ComponentError> {
        self.finish()?;
        Ok(self.adapter)
    }
}

impl Trial {
    fn forward(&mut self, live: &mut Live, now: Instant) -> Result<(), DialStatus> {
        let (local, primary) = live.udp.ports();
        let data = &mut live.scratch[..];
        let size = local.peek(data).map_err(|error| match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::Interrupted => DialStatus::Waiting,
            kind => DialStatus::Unavailable(kind),
        })?;
        let sender = match NativeMessage::parse(&data[..size], self.limit)
            .ok()
            .map(|message| message.header())
        {
            Some(NativeHeader::Initiation { sender }) => Some(sender),
            _ if self.replay.is_none() => return Err(DialStatus::OtherTraffic),
            Some(_) => None,
            None => {
                // Invalid input cannot replace the last admitted initiation.
                local
                    .read(data)
                    .map_err(|e| DialStatus::Unavailable(e.kind()))?;
                return Ok(());
            }
        };
        let mut frame = Zeroizing::new([0; 1500]);
        let encoded = live
            .profile
            .encode(&data[..size], &mut frame[..self.limit], live.udp_window)
            .map_err(|_| DialStatus::Unavailable(ErrorKind::InvalidData))?;
        primary
            .send(&frame[..encoded.length])
            .map_err(|e| DialStatus::Unavailable(e.kind()))?;
        local
            .read(data)
            .map_err(|e| DialStatus::Unavailable(e.kind()))?;
        let Some(sender) = sender else {
            return Ok(());
        };
        self.replay = Some(Replay {
            frame,
            length: encoded.length,
            sender,
            sent: now,
            last_attempt: None,
            contacted: false,
        });
        Ok(())
    }

    fn advance(
        &mut self,
        live: &mut Live,
        now: Instant,
        approve: &mut impl FnMut(SocketAddr, &[u8]) -> bool,
    ) -> DialStatus {
        let quiet = now.saturating_duration_since(self.started);
        if now >= self.deadline || (self.replay.is_none() && quiet >= WINDOW) {
            return DialStatus::TimedOut;
        }
        if let Some(replay) = &self.replay {
            let (_, primary) = live.udp.ports();
            if replied(primary, &live.profile, replay.sender, self.limit, approve) {
                return DialStatus::Primary;
            }
            if replay.contacted
                && replied(
                    &self.alternate,
                    &live.profile,
                    replay.sender,
                    self.limit,
                    approve,
                )
            {
                return DialStatus::Alternate;
            }
        }
        if self.replay.is_none() || self.recovery {
            match self.forward(live, now) {
                Ok(()) | Err(DialStatus::Waiting) => {}
                Err(status) => return status,
            }
        }
        let Some(replay) = &mut self.replay else {
            return DialStatus::Waiting;
        };
        let (since, interval) = match replay.last_attempt {
            None => (replay.sent, self.delay),
            Some(last) => (last, retry_interval(self.delay, quiet)),
        };
        if now.saturating_duration_since(since) >= interval {
            replay.last_attempt = Some(now);
            replay.contacted |= self.alternate.send(&replay.frame[..replay.length]).is_ok();
        }
        DialStatus::Waiting
    }
}

pub(super) fn replied(
    port: &Port,
    profile: &WireProfile,
    sender: u32,
    limit: usize,
    approve: &mut impl FnMut(SocketAddr, &[u8]) -> bool,
) -> bool {
    let mut wire = Zeroizing::new([0; 1501]);
    let Ok(size) = port.peek(&mut wire[..]) else {
        return false;
    };
    let mut native = Zeroizing::new([0; RESPONSE_BYTES]);
    if size <= limit {
        if let Ok(frame) = profile.decode(&wire[..size], &mut native[..]) {
            let bytes = &native[..frame.length];
            let header = NativeMessage::parse(bytes, limit)
                .ok()
                .map(|message| message.header());
            let matches_sender = matches!(header, Some(NativeHeader::Response { receiver, .. } | NativeHeader::Cookie { receiver }) if receiver == sender);
            if matches_sender && approve(port.peer(), bytes) {
                return true;
            }
        }
    }
    let _ = port.read(&mut wire[..]);
    false
}
