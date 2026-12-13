//! Opt-in weighted port selection for the continuous recovery driver.

use std::net::SocketAddr;

use super::driver::ControlPolicy;
use super::{
    Activity, Candidates, Decision, Endpoint, Instant, RemoteEpoch, ResolvedHandoff, RouteChoice,
};
use crate::config::endpoint::{Host, RemoteEndpoint};
use crate::failover::pick_port;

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
    resolve_dns: bool,
}

impl<'a, P, F> PortPolicy<'a, P, F>
where
    P: ControlPolicy,
    F: Fn(Decision, SocketAddr, u16) -> Option<Endpoint>,
{
    /// Supply the entropy source at the composition boundary. The runtime
    /// does not import crypto or invent a fallback random source.
    pub fn new(
        remote: &'a RemoteEndpoint,
        base: &'a P,
        authorize: F,
        draws: fn() -> Option<[u64; 2]>,
    ) -> Option<Self> {
        // Reuse the reference-compatible bounded validation, without entropy.
        pick_port(&remote.ports, 0, || 0)?;
        Some(Self {
            remote,
            base,
            authorize,
            draws,
            resolve_dns: false,
        })
    }

    /// Use the shared asynchronous resolver instead of the direct authorizer.
    /// The base policy must separately authorize the exact resolved endpoint.
    /// A supervised hostname resolver must already be enabled.
    pub fn with_dns_recovery(mut self) -> Option<Self> {
        if !matches!(&self.remote.host, Host::Dns(_)) {
            return None;
        }
        self.resolve_dns = true;
        Some(self)
    }

    /// The reference counts weighted entries, including overlapping ranges.
    pub fn multiple_ports(&self) -> bool {
        !matches!(&self.remote.ports[..], [range] if range.low == range.high)
    }

    fn select_port(&self, decision: Decision, current: SocketAddr) -> Option<u16> {
        if !matches!(
            decision,
            Decision::Reconnect | Decision::RetryPort { .. } | Decision::SwitchProfile(_)
        ) || !permitted(self.remote, current)
        {
            return None;
        }
        if self.multiple_ports() {
            let [first, second] = (self.draws)()?;
            let mut draws = [first, second].into_iter();
            pick_port(&self.remote.ports, current.port(), || {
                draws.next().unwrap_or(second)
            })
        } else {
            Some(current.port())
        }
    }

    fn select(&self, decision: Decision, current: SocketAddr) -> Option<Endpoint> {
        let port = self.select_port(decision, current)?;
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
        if self.resolve_dns {
            return None;
        }
        self.select(decision, current)
    }

    fn resolves_recovery(&self) -> bool {
        self.resolve_dns
    }

    fn recovery_port(&self, decision: Decision, current: SocketAddr) -> Option<u16> {
        if !self.resolve_dns {
            return None;
        }
        self.select_port(decision, current)
    }

    fn choose_resolved_recovery(&self, decision: Decision, answer: Candidates) -> Option<Endpoint> {
        if !self.resolve_dns {
            return None;
        }
        self.base
            .choose_resolved_recovery(decision, answer)
            .filter(|next| permitted(self.remote, next.peer))
    }

    fn choose_resolved_handoff(
        &self,
        decision: Decision,
        answer: Candidates,
    ) -> Option<ResolvedHandoff> {
        if !self.resolve_dns {
            return None;
        }
        self.base
            .choose_resolved_handoff(decision, answer)
            .filter(|choice| match choice {
                ResolvedHandoff::Direct(next) => permitted(self.remote, next.peer),
                ResolvedHandoff::Verified(route) => {
                    permitted(self.remote, route.preferred.peer)
                        && route
                            .alternate
                            .is_none_or(|next| permitted(self.remote, next.peer))
                }
            })
    }
}
