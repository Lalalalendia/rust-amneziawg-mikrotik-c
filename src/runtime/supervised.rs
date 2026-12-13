//! Single-owner watchdog integration for a fixed profile. The caller supplies
//! observations and approved candidates. This code never learns a peer from UDP.

use std::time::{Duration, Instant};

use super::component::ComponentError;
use super::fixed::{Discarded, FixedAdapter, Poll, RemoteEpoch, ReplaceError};
use super::lifecycle::StopReason;
use super::refresh::{Refresh, RefreshStatus};
use crate::config::general::GeneralConfig;
use crate::dns::{Candidates, LookupError};
use crate::failover::watchdog::{Activity, Decision, Watchdog};
use crate::transport::Endpoint;

const INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Update {
    Early,
    Hold,
    AwaitingCandidate(Decision),
    Replaced(Decision, Discarded),
}

pub struct Supervised {
    adapter: FixedAdapter,
    watchdog: Watchdog,
    last: Instant,
    pending: Option<Decision>,
    refresh: Option<Refresh>,
}

impl Supervised {
    /// Take exclusive ownership. A stopped adapter cannot start a new watchdog.
    pub fn new(
        adapter: FixedAdapter,
        timeout_seconds: u32,
        multiple_ports: bool,
        now: Instant,
    ) -> Option<Self> {
        let watchdog = Watchdog::new(
            adapter.active_mode()?,
            1,
            timeout_seconds,
            0,
            multiple_ports,
        )?;
        Some(Self {
            adapter,
            watchdog,
            last: now,
            pending: None,
            refresh: None,
        })
    }

    pub fn adapter(&self) -> &FixedAdapter {
        &self.adapter
    }

    pub fn step(&mut self) -> Option<Poll> {
        self.adapter.step()
    }

    /// Enable one periodic system resolver. A zero interval or IP literal
    /// leaves it disabled. Reconfiguration cannot create additional workers.
    pub fn enable_dns(
        &mut self,
        config: &GeneralConfig,
        timeout: Duration,
        now: Instant,
    ) -> Result<bool, LookupError> {
        if self.refresh.is_some() {
            return Err(LookupError::Busy);
        }
        self.refresh = Refresh::configure(&self.adapter, config, timeout, now)?;
        Ok(self.refresh.is_some())
    }

    /// Drive DNS and both UDP directions without waiting for a lookup.
    /// Use a monotonic clock. The caller authorizes the address and bind
    /// policy. The selector must be nonblocking and may decline the change.
    pub fn step_with_dns(
        &mut self,
        now: Instant,
        choose: impl FnOnce(Candidates) -> Option<Endpoint>,
    ) -> (RefreshStatus, Option<Poll>) {
        let status = match &mut self.refresh {
            None => RefreshStatus::Disabled,
            Some(_) if self.pending.is_some() => RefreshStatus::Idle,
            Some(refresh) => refresh.tick(&mut self.adapter, now, choose),
        };
        if matches!(status, RefreshStatus::Replaced(_)) {
            self.watchdog.reset_remote();
            self.last = now;
        }
        (status, self.step())
    }

    /// One complete observation per interval, captured against the remote epoch.
    /// Pre-resolve candidates outside the poll path. The selector must not block.
    /// A failed bind preserves the old route and schedules one retry for a later
    /// interval. An intervening reply cancels that retry.
    pub fn observe(
        &mut self,
        observed: &RemoteEpoch,
        now: Instant,
        sample: Activity,
        choose: impl FnOnce(Decision) -> Option<Endpoint>,
    ) -> Result<Update, ReplaceError> {
        self.adapter.check_remote(observed)?;
        if now.saturating_duration_since(self.last) < INTERVAL {
            return Ok(Update::Early);
        }
        self.last = now;
        if sample.remote_replied {
            self.pending = None;
        }
        let decision = self.pending.unwrap_or_else(|| self.watchdog.tick(sample));
        if !matches!(decision, Decision::Reconnect | Decision::RetryPort { .. }) {
            return Ok(Update::Hold);
        }
        if let Some(refresh) = &mut self.refresh {
            refresh.reset(now);
        }
        self.pending = Some(decision);
        let Some(endpoint) = choose(decision) else {
            return Ok(Update::AwaitingCandidate(decision));
        };
        let discarded = self.adapter.replace_remote(observed, endpoint)?;
        self.pending = None;
        Ok(Update::Replaced(decision, discarded))
    }

    pub fn stop(&mut self, reason: StopReason) -> Result<(), ComponentError> {
        self.watchdog.stop();
        self.refresh = None;
        self.pending = None;
        self.adapter.stop(reason)
    }
}
