//! Periodic system DNS checks for a single supervised endpoint.
//! The selector is a local policy decision, independent of DNS and wire data.

use std::time::{Duration, Instant};

use super::fixed::{Discarded, FixedAdapter, RemoteEpoch, ReplaceError};
use crate::config::endpoint::{Host, RemoteEndpoint};
use crate::config::general::GeneralConfig;
use crate::dns::{Candidates, LookupError, Query, Resolver, Rotation};
use crate::failover::watchdog::DnsChange;
use crate::transport::Endpoint;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefreshStatus {
    Disabled,
    Idle,
    Resolving,
    Current,
    FirstAbsence,
    Declined,
    LookupFailed(LookupError),
    HandoffFailed(ReplaceError),
    Replaced(Discarded),
}

pub(super) struct Refresh {
    resolver: Resolver,
    remote: RemoteEndpoint,
    interval: Duration,
    timeout: Duration,
    last: Instant,
    flight: Option<RemoteEpoch>,
    change: DnsChange,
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
        if config.dns_server.is_some() {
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
            change: DnsChange::default(),
        }))
    }

    pub(super) fn reset(&mut self, now: Instant) {
        self.resolver.cancel();
        self.flight = None;
        self.change = DnsChange::default();
        self.last = now;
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

    pub(super) fn tick(
        &mut self,
        adapter: &mut FixedAdapter,
        now: Instant,
        choose: impl FnOnce(Candidates) -> Option<Endpoint>,
    ) -> RefreshStatus {
        let Some(epoch) = &self.flight else {
            if now.saturating_duration_since(self.last) < self.interval {
                return RefreshStatus::Idle;
            }
            return match self.begin(adapter, now) {
                Ok(()) => RefreshStatus::Resolving,
                Err(error) => RefreshStatus::LookupFailed(error),
            };
        };
        if let Err(error) = adapter.check_remote(epoch) {
            self.reset(now);
            return RefreshStatus::HandoffFailed(error);
        }
        let Some(answer) = self.resolver.poll(now) else {
            return RefreshStatus::Resolving;
        };
        let Some(epoch) = self.flight.take() else {
            return RefreshStatus::HandoffFailed(ReplaceError::Stale);
        };
        let candidates = match answer {
            Ok(candidates) => candidates,
            Err(error) => return RefreshStatus::LookupFailed(error),
        };
        if !self.change.refresh(Some(candidates.current_present)) {
            return if candidates.current_present {
                RefreshStatus::Current
            } else {
                RefreshStatus::FirstAbsence
            };
        }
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
}
