//! Prospective route state and periodic DNS checks for a supervised endpoint.
//! The selector is a local policy decision, independent of DNS and wire data.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::component::ComponentError;
pub use super::fixed::probe::RouteChoice;
use super::fixed::probe::{Probe, Verdict};
use super::fixed::{Discarded, FixedAdapter, Poll, RemoteEpoch, ReplaceError};
use crate::config::endpoint::{Host, RemoteEndpoint};
use crate::config::general::{GeneralConfig, Mode};
use crate::dns::{Candidates, LookupError, Query, Resolver, Rotation};
use crate::failover::watchdog::{Decision, DnsChange};
use crate::transport::Endpoint;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefreshStatus {
    Disabled,
    Idle,
    Resolving,
    Current,
    FirstAbsence,
    Probing,
    ProbeExpired,
    Declined,
    LookupFailed(LookupError),
    HandoffFailed(ReplaceError),
    Replaced(Discarded),
    ProfileProbing,
    ProfileExpired,
    ProfileReplaced(Discarded),
    RecoveryResolving,
    RecoveryProbing,
    RecoveryExpired,
    RecoveryLookupFailed(LookupError),
    RecoveryDeclined,
    RecoveryReplaced(Discarded),
}

/// A resolved endpoint may use the legacy local handoff or a verified trial.
#[derive(Clone, Copy)]
pub enum ResolvedHandoff {
    Direct(Endpoint),
    Verified(RouteChoice),
}

/// Both unchanged-codec and profile trials own the same spare reservation.
pub(super) struct RecoveryTrial {
    pub(super) decision: Decision,
    pub(super) probe: Box<Probe>,
}

pub(super) struct RecoveryAnswer {
    pub(super) epoch: RemoteEpoch,
    pub(super) decision: Decision,
    pub(super) candidates: Candidates,
}

pub(super) struct Refresh {
    resolver: Resolver,
    remote: RemoteEndpoint,
    interval: Duration,
    timeout: Duration,
    last: Instant,
    flight: Option<RemoteEpoch>,
    recovery: Option<Decision>,
    change: DnsChange,
    delay: Duration,
    probe: Option<Box<Probe>>,
}

fn query(remote: &RemoteEndpoint, adapter: &FixedAdapter) -> Result<Query, LookupError> {
    let current = adapter.remote_peer().ok_or(LookupError::InvalidEndpoint)?;
    Query::new(remote, current.port(), Some(current.ip()), Rotation::Keep)
}

impl Refresh {
    pub(super) fn configure(
        adapter: &FixedAdapter,
        config: &GeneralConfig,
        timeout: Duration,
        now: Instant,
    ) -> Result<Option<Self>, LookupError> {
        if adapter.active_mode() != Some(config.mode) {
            return Err(LookupError::InvalidEndpoint);
        }
        if config.dns_refresh_seconds <= 0 || matches!(config.remote.host, Host::Ip(_)) {
            return Ok(None);
        }
        if config.dns_server.is_some() || !(0..=5000).contains(&config.family_delay_ms) {
            return Err(LookupError::InvalidEndpoint);
        }
        if timeout.is_zero() || now.checked_add(timeout).is_none() {
            return Err(LookupError::Deadline);
        }
        query(&config.remote, adapter)?;
        let ticks = u64::try_from(config.dns_refresh_seconds / 5)
            .map_err(|_| LookupError::InvalidEndpoint)?;
        Ok(Some(Self {
            resolver: Resolver::new()?,
            remote: config.remote.clone(),
            interval: Duration::from_secs(ticks.max(1) * 5),
            timeout,
            last: now,
            flight: None,
            recovery: None,
            change: DnsChange::default(),
            delay: Duration::from_millis(
                u64::try_from(config.family_delay_ms).map_err(|_| LookupError::InvalidEndpoint)?,
            ),
            probe: None,
        }))
    }

    #[cfg(test)]
    pub(super) fn use_test_resolver(&mut self, resolver: Resolver) {
        self.resolver = resolver;
    }

    pub(super) fn reset(&mut self, now: Instant) {
        self.resolver.cancel();
        self.flight = None;
        self.recovery = None;
        self.change = DnsChange::default();
        self.last = now;
    }

    pub(super) fn recovery_delay(&self) -> Duration {
        self.delay
    }

    pub(super) fn recovery_pending(&self) -> bool {
        self.recovery.is_some()
    }

    /// Reuse the periodic resolver slot for an explicitly selected port.
    /// No second worker, no blocking wait, and no double-absence requirement
    /// for a watchdog recovery decision.
    pub(super) fn begin_recovery(
        &mut self,
        adapter: &FixedAdapter,
        now: Instant,
        decision: Decision,
        port: u16,
    ) -> Result<(), LookupError> {
        if self.flight.is_some() {
            return Err(LookupError::Busy);
        }
        let current = adapter.remote_peer().ok_or(LookupError::InvalidEndpoint)?;
        let epoch = adapter.remote_epoch().ok_or(LookupError::InvalidEndpoint)?;
        let request = Query::new(&self.remote, port, Some(current.ip()), Rotation::Next)?;
        let deadline = now.checked_add(self.timeout).ok_or(LookupError::Deadline)?;
        self.resolver.begin(request, deadline)?;
        self.flight = Some(epoch);
        self.recovery = Some(decision);
        Ok(())
    }

    pub(super) fn poll_recovery(
        &mut self,
        adapter: &FixedAdapter,
        now: Instant,
    ) -> Option<Result<RecoveryAnswer, RefreshStatus>> {
        let decision = self.recovery?;
        let epoch = match self.flight.clone() {
            Some(epoch) => epoch,
            None => {
                self.reset(now);
                return Some(Err(RefreshStatus::HandoffFailed(ReplaceError::Stale)));
            }
        };
        if let Err(error) = adapter.check_remote(&epoch) {
            self.reset(now);
            return Some(Err(RefreshStatus::HandoffFailed(error)));
        }
        let Some(answer) = self.resolver.poll(now) else {
            return Some(Err(RefreshStatus::RecoveryResolving));
        };
        self.reset(now);
        Some(
            answer
                .map(|candidates| RecoveryAnswer {
                    epoch,
                    decision,
                    candidates,
                })
                .map_err(RefreshStatus::RecoveryLookupFailed),
        )
    }

    fn begin(&mut self, adapter: &FixedAdapter, now: Instant) -> Result<(), LookupError> {
        self.last = now;
        let deadline = now.checked_add(self.timeout).ok_or(LookupError::Deadline)?;
        let epoch = adapter.remote_epoch().ok_or(LookupError::InvalidEndpoint)?;
        self.resolver
            .begin(query(&self.remote, adapter)?, deadline)?;
        self.flight = Some(epoch);
        Ok(())
    }

    pub(super) fn cancel_probe(
        &mut self,
        adapter: &mut FixedAdapter,
    ) -> Result<(), ComponentError> {
        if let Some(probe) = self.probe.take() {
            probe.cancel(adapter)?;
        }
        Ok(())
    }

    fn confirmed(
        &mut self,
        adapter: &FixedAdapter,
        now: Instant,
    ) -> Result<(RemoteEpoch, Candidates), RefreshStatus> {
        let Some(epoch) = &self.flight else {
            if now.saturating_duration_since(self.last) < self.interval {
                return Err(RefreshStatus::Idle);
            }
            self.begin(adapter, now)
                .map_err(RefreshStatus::LookupFailed)?;
            return Err(RefreshStatus::Resolving);
        };
        if let Err(error) = adapter.check_remote(epoch) {
            self.reset(now);
            return Err(RefreshStatus::HandoffFailed(error));
        }
        let answer = self.resolver.poll(now).ok_or(RefreshStatus::Resolving)?;
        let epoch = self
            .flight
            .take()
            .ok_or(RefreshStatus::HandoffFailed(ReplaceError::Stale))?;
        let candidates = answer.map_err(RefreshStatus::LookupFailed)?;
        if !self.change.refresh(Some(candidates.current_present)) {
            return Err(if candidates.current_present {
                RefreshStatus::Current
            } else {
                RefreshStatus::FirstAbsence
            });
        }
        Ok((epoch, candidates))
    }

    pub(super) fn tick(
        &mut self,
        adapter: &mut FixedAdapter,
        now: Instant,
        choose: impl FnOnce(Candidates) -> Option<Endpoint>,
    ) -> RefreshStatus {
        if let Err(error) = self.cancel_probe(adapter) {
            return RefreshStatus::HandoffFailed(ReplaceError::Accounting(error));
        }
        let (epoch, candidates) = match self.confirmed(adapter, now) {
            Ok(approved) => approved,
            Err(status) => return status,
        };
        let Some(next) = choose(candidates) else {
            return RefreshStatus::Declined;
        };
        if candidates.v4 != Some(next.peer) && candidates.v6 != Some(next.peer) {
            return RefreshStatus::Declined;
        }
        match adapter.replace_remote(&epoch, next) {
            Ok(discarded) => {
                self.reset(now);
                RefreshStatus::Replaced(discarded)
            }
            Err(error) => RefreshStatus::HandoffFailed(error),
        }
    }

    fn start_probe(
        &mut self,
        adapter: &mut FixedAdapter,
        now: Instant,
        choose: impl FnOnce(Candidates) -> Option<RouteChoice>,
    ) -> Result<(), RefreshStatus> {
        if adapter.active_mode() != Some(Mode::Normal) {
            return Err(RefreshStatus::Declined);
        }
        let (epoch, answer) = self.confirmed(adapter, now)?;
        let choice = choose(answer)
            .filter(|choice| choice.listed(answer))
            .ok_or(RefreshStatus::Declined)?;
        let probe = Probe::open(adapter, epoch, choice, now, self.interval, self.delay)
            .map_err(RefreshStatus::HandoffFailed)?;
        self.reset(now);
        self.probe = Some(probe);
        Ok(())
    }

    pub(super) fn verified(
        &mut self,
        adapter: &mut FixedAdapter,
        now: Instant,
        choose: impl FnOnce(Candidates) -> Option<RouteChoice>,
        mut approve: impl FnMut(SocketAddr, &[u8]) -> bool,
    ) -> (RefreshStatus, Option<Poll>) {
        if self.probe.is_none() {
            if let Err(status) = self.start_probe(adapter, now, choose) {
                return (status, adapter.step());
            }
        }
        let Some(probe) = self.probe.as_mut() else {
            return (RefreshStatus::Idle, adapter.step());
        };
        let verdict = probe.check(adapter, now, &mut approve);
        if matches!(verdict, Ok(Verdict::Pending)) {
            return (RefreshStatus::Probing, probe.forward(adapter, now));
        }
        let status = self
            .finish_probe(adapter, verdict)
            .unwrap_or_else(RefreshStatus::HandoffFailed);
        if matches!(status, RefreshStatus::Replaced(_)) {
            self.reset(now);
        }
        (status, adapter.step())
    }

    fn finish_probe(
        &mut self,
        adapter: &mut FixedAdapter,
        verdict: Result<Verdict, ReplaceError>,
    ) -> Result<RefreshStatus, ReplaceError> {
        let probe = self.probe.take().ok_or(ReplaceError::Stale)?;
        if matches!(verdict, Ok(Verdict::Approved)) {
            return probe.install(adapter).map(RefreshStatus::Replaced);
        }
        probe.cancel(adapter).map_err(ReplaceError::Accounting)?;
        verdict.map(|_| RefreshStatus::ProbeExpired)
    }
}
