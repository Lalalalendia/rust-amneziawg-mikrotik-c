//! Single-owner watchdog integration for admitted fixed profiles. The caller supplies
//! observations and approved candidates. This code never learns a peer from UDP.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::component::ComponentError;
use super::fixed::{Discarded, FixedAdapter, Poll, RemoteEpoch, ReplaceError};
use super::lifecycle::StopReason;
pub use super::refresh::ResolvedHandoff;
use super::refresh::{RecoveryTrial, Refresh, RefreshStatus, RouteChoice};
use crate::config::general::GeneralConfig;
use crate::dns::{Candidates, LookupError};
use crate::failover::watchdog::{Activity, Decision, Watchdog};
use crate::transport::Endpoint;

pub mod driver;
pub mod ports;
mod profile_trial;
mod recovery_dns;

const INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Update {
    Early,
    Hold,
    AwaitingCandidate(Decision),
    Probing(Decision),
    Resolving(Decision),
    LookupFailed(LookupError),
    Replaced(Decision, Discarded),
}

pub struct Supervised {
    adapter: FixedAdapter,
    watchdog: Watchdog,
    last: Instant,
    pending: Option<Decision>,
    refresh: Option<Refresh>,
    verify_profiles: bool,
    recovery_trial: Option<RecoveryTrial>,
}

impl Supervised {
    /// Take exclusive ownership. A stopped adapter cannot start a new watchdog.
    pub fn new(
        adapter: FixedAdapter,
        timeout_seconds: u32,
        multiple_ports: bool,
        now: Instant,
    ) -> Option<Self> {
        if adapter.profile_count()? != 1 {
            return None;
        }
        Self::new_for_profiles(adapter, timeout_seconds, 0, multiple_ports, now)
    }

    /// Explicit opt-in for a pre-admitted normal-mode fallback chain.
    pub fn new_fallback(
        adapter: FixedAdapter,
        timeout_seconds: u32,
        fallback_seconds: u32,
        multiple_ports: bool,
        now: Instant,
    ) -> Option<Self> {
        if adapter.profile_count()? < 2 {
            return None;
        }
        Self::new_for_profiles(
            adapter,
            timeout_seconds,
            fallback_seconds,
            multiple_ports,
            now,
        )
    }

    fn new_for_profiles(
        adapter: FixedAdapter,
        timeout_seconds: u32,
        fallback_seconds: u32,
        multiple_ports: bool,
        now: Instant,
    ) -> Option<Self> {
        let mut watchdog = Watchdog::new(
            adapter.active_mode()?,
            adapter.profile_count()?,
            timeout_seconds,
            fallback_seconds,
            multiple_ports,
        )?;
        let active = u8::try_from(adapter.active_profile()?).ok()?;
        if !watchdog.confirm_profile(active) {
            return None;
        }
        Some(Self {
            adapter,
            watchdog,
            last: now,
            pending: None,
            refresh: None,
            verify_profiles: false,
            recovery_trial: None,
        })
    }

    pub fn adapter(&self) -> &FixedAdapter {
        &self.adapter
    }

    /// Leaving the verified loop abandons its pending route change.
    pub fn step(&mut self) -> Option<Poll> {
        self.cancel_probe().ok()?;
        self.cancel_recovery_lookup(Instant::now());
        self.adapter.step()
    }

    fn cancel_probe(&mut self) -> Result<(), ComponentError> {
        self.cancel_recovery_trial()?;
        if let Some(refresh) = &mut self.refresh {
            refresh.cancel_probe(&mut self.adapter)?;
        }
        Ok(())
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
        if let Err(error) = self.cancel_recovery_trial() {
            return (
                RefreshStatus::HandoffFailed(ReplaceError::Accounting(error)),
                None,
            );
        }
        self.cancel_recovery_lookup(now);
        let status = match &mut self.refresh {
            None => RefreshStatus::Disabled,
            Some(_) if self.pending.is_some() => RefreshStatus::Idle,
            Some(refresh) => refresh.tick(&mut self.adapter, now, choose),
        };
        self.after_dns(status, now);
        (status, self.adapter.step())
    }

    /// Keep the current traffic path until a separately authorized DNS
    /// candidate replies to an actual initiation. Both callbacks must be
    /// nonblocking. Correlation is not authentication. Normal mode only.
    pub fn step_with_verified_dns(
        &mut self,
        now: Instant,
        choose: impl FnOnce(Candidates) -> Option<RouteChoice>,
        approve: impl FnMut(SocketAddr, &[u8]) -> bool,
    ) -> (RefreshStatus, Option<Poll>) {
        if let Err(error) = self.cancel_recovery_trial() {
            return (
                RefreshStatus::HandoffFailed(ReplaceError::Accounting(error)),
                None,
            );
        }
        self.cancel_recovery_lookup(now);
        let (status, poll) = match &mut self.refresh {
            None => (RefreshStatus::Disabled, self.adapter.step()),
            Some(_) if self.pending.is_some() => (RefreshStatus::Idle, self.adapter.step()),
            Some(refresh) => refresh.verified(&mut self.adapter, now, choose, approve),
        };
        self.after_dns(status, now);
        (status, poll)
    }

    fn after_dns(&mut self, status: RefreshStatus, now: Instant) {
        if matches!(status, RefreshStatus::Replaced(_)) {
            self.watchdog.reset_remote();
            self.last = now;
        }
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
            self.cancel_recovery_lookup(now);
            self.cancel_recovery_trial()
                .map_err(ReplaceError::Accounting)?;
            self.pending = None;
        } else if let Some(trial) = &self.recovery_trial {
            return Ok(Update::Probing(trial.decision));
        }
        let decision = self
            .pending
            .unwrap_or_else(|| self.watchdog.propose(sample));
        if !matches!(
            decision,
            Decision::Reconnect | Decision::RetryPort { .. } | Decision::SwitchProfile(_)
        ) {
            return Ok(Update::Hold);
        }
        self.cancel_probe().map_err(ReplaceError::Accounting)?;
        if let Some(refresh) = &mut self.refresh {
            refresh.reset(now);
        }
        self.pending = Some(decision);
        let Some(endpoint) = choose(decision) else {
            return Ok(Update::AwaitingCandidate(decision));
        };
        self.complete_handoff(observed, now, decision, endpoint)
    }

    fn complete_handoff(
        &mut self,
        observed: &RemoteEpoch,
        now: Instant,
        decision: Decision,
        endpoint: Endpoint,
    ) -> Result<Update, ReplaceError> {
        if let (true, Decision::SwitchProfile(stage)) = (self.verify_profiles, decision) {
            self.begin_profile_trial(observed.clone(), stage, endpoint, now)?;
            return Ok(Update::Probing(decision));
        }
        let discarded = self.apply_handoff(observed, decision, endpoint)?;
        self.pending = None;
        Ok(Update::Replaced(decision, discarded))
    }

    fn apply_handoff(
        &mut self,
        observed: &RemoteEpoch,
        decision: Decision,
        endpoint: Endpoint,
    ) -> Result<Discarded, ReplaceError> {
        if let Decision::SwitchProfile(stage) = decision {
            let discarded = self
                .adapter
                .switch_profile(observed, usize::from(stage), endpoint)
                .map_err(|error| error.into_replace())?;
            if !self.watchdog.confirm_profile(stage) {
                return Err(ReplaceError::Accounting(ComponentError::InvalidTransition));
            }
            Ok(discarded)
        } else {
            self.adapter.replace_remote(observed, endpoint)
        }
    }

    pub fn stop(&mut self, reason: StopReason) -> Result<(), ComponentError> {
        self.cancel_probe()?;
        self.watchdog.stop();
        self.refresh = None;
        self.pending = None;
        self.adapter.stop(reason)
    }
}

#[cfg(test)]
mod tests;
