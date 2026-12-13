//! Opt-in weighted port selection for the continuous recovery driver.

use std::net::SocketAddr;

use super::driver::ControlPolicy;
use super::{Activity, Candidates, Decision, Endpoint, Instant, RemoteEpoch, RouteChoice};
use crate::config::endpoint::{Host, RemoteEndpoint};
use crate::crypto::entropy::fill_system_random;
use crate::failover::pick_port;

fn system_draws() -> Option<[u64; 2]> {
    let mut bytes = [0; 16];
    fill_system_random(&mut bytes).ok()?;
    Some([
        u64::from_le_bytes(bytes[..8].try_into().ok()?),
        u64::from_le_bytes(bytes[8..].try_into().ok()?),
    ])
}

fn permitted(remote: &RemoteEndpoint, peer: SocketAddr) -> bool {
    peer.port() != 0
        && !peer.ip().is_unspecified()
        && !peer.ip().is_multicast()
        && remote
            .ports
            .iter()
            .any(|range| (range.low..=range.high).contains(&peer.port()))
        && match remote.host {
            Host::Ip(ip) => peer.ip() == ip,
            Host::Dns(_) => true,
        }
}

/// Wrap a trusted nonblocking control policy. Only recovery selection is
/// changed. The authorizer supplies an approved bind/address for the exact
/// selected port and receives the watchdog's family-reset decision unchanged.
/// For a DNS name the authorizer must independently validate resolved IPs.
/// No DNS lookup, new socket or unbounded retry is performed by this wrapper.
pub struct PortPolicy<'a, P, F> {
    remote: &'a RemoteEndpoint,
    base: &'a P,
    authorize: F,
    draws: fn() -> Option<[u64; 2]>,
}

impl<'a, P, F> PortPolicy<'a, P, F>
where
    P: ControlPolicy,
    F: Fn(Decision, SocketAddr, u16) -> Option<Endpoint>,
{
    pub fn new(remote: &'a RemoteEndpoint, base: &'a P, authorize: F) -> Option<Self> {
        // Reuse the reference-compatible bounded validation, without entropy.
        pick_port(&remote.ports, 0, || 0)?;
        Some(Self {
            remote,
            base,
            authorize,
            draws: system_draws,
        })
    }

    /// The reference counts weighted entries, including overlapping ranges.
    pub fn multiple_ports(&self) -> bool {
        !matches!(&self.remote.ports[..], [range] if range.low == range.high)
    }

    #[cfg(test)]
    pub(super) fn with_draws(mut self, draws: fn() -> Option<[u64; 2]>) -> Self {
        self.draws = draws;
        self
    }

    fn select(&self, decision: Decision, current: SocketAddr) -> Option<Endpoint> {
        if !matches!(
            decision,
            Decision::Reconnect | Decision::RetryPort { .. } | Decision::SwitchProfile(_)
        ) || !permitted(self.remote, current)
        {
            return None;
        }
        let port = if self.multiple_ports() {
            let [first, second] = (self.draws)()?;
            let mut draws = [first, second].into_iter();
            pick_port(&self.remote.ports, current.port(), || {
                draws.next().unwrap_or(second)
            })?
        } else {
            current.port()
        };
        let next = (self.authorize)(decision, current, port)?;
        if next.peer.port() == port
            && next.bind.is_ipv4() == next.peer.is_ipv4()
            && permitted(self.remote, next.peer)
        {
            Some(next)
        } else {
            None
        }
    }
}

impl<P, F> ControlPolicy for PortPolicy<'_, P, F>
where
    P: ControlPolicy,
    F: Fn(Decision, SocketAddr, u16) -> Option<Endpoint>,
{
    fn choose_dns(&self, candidates: Candidates) -> Option<RouteChoice> {
        self.base.choose_dns(candidates).filter(|choice| {
            permitted(self.remote, choice.preferred.peer)
                && choice
                    .alternate
                    .is_none_or(|next| permitted(self.remote, next.peer))
        })
    }

    fn approve_dns(&self, peer: SocketAddr, native: &[u8]) -> bool {
        permitted(self.remote, peer) && self.base.approve_dns(peer, native)
    }

    fn approve_profile(&self, stage: u8, peer: SocketAddr, native: &[u8]) -> bool {
        permitted(self.remote, peer) && self.base.approve_profile(stage, peer, native)
    }

    fn activity(&self, now: Instant, current: &RemoteEpoch) -> Option<(RemoteEpoch, Activity)> {
        self.base.activity(now, current)
    }

    fn choose_recovery(&self, _: Decision) -> Option<Endpoint> {
        // A context-free selection cannot reliably avoid the current port.
        None
    }

    fn choose_recovery_from(&self, decision: Decision, current: SocketAddr) -> Option<Endpoint> {
        self.select(decision, current)
    }
}
