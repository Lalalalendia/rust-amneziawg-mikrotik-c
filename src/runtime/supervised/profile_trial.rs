//! One make-before-break recovery trial, sharing the existing DNS probe.

use std::time::Duration;

use super::super::fixed::probe::{Probe, Verdict};
use super::{
    Candidates, ComponentError, Decision, Endpoint, FixedAdapter, Instant, Poll, RecoveryTrial,
    RefreshStatus, RemoteEpoch, ReplaceError, RouteChoice, SocketAddr, Supervised,
};

impl Supervised {
    /// Explicit opt-in to a verified fallback policy. The legacy fallback
    /// constructor remains available for C-style switch-and-reconnect.
    pub fn new_verified_fallback(
        adapter: FixedAdapter,
        timeout_seconds: u32,
        fallback_seconds: u32,
        multiple_ports: bool,
        now: Instant,
    ) -> Option<Self> {
        let mut service = Self::new_fallback(
            adapter,
            timeout_seconds,
            fallback_seconds,
            multiple_ports,
            now,
        )?;
        service.verify_profiles = true;
        Some(service)
    }

    pub(super) fn begin_profile_trial(
        &mut self,
        epoch: RemoteEpoch,
        stage: u8,
        endpoint: Endpoint,
        now: Instant,
    ) -> Result<(), ReplaceError> {
        let choice = RouteChoice {
            preferred: endpoint,
            alternate: None,
        };
        self.begin_recovery_trial(
            epoch,
            Decision::SwitchProfile(stage),
            choice,
            now,
            Duration::from_millis(250),
        )
    }

    pub(super) fn begin_recovery_trial(
        &mut self,
        epoch: RemoteEpoch,
        decision: Decision,
        choice: RouteChoice,
        now: Instant,
        delay: Duration,
    ) -> Result<(), ReplaceError> {
        let probe = if let Decision::SwitchProfile(stage) = decision {
            Probe::open_profile(
                &mut self.adapter,
                epoch,
                usize::from(stage),
                choice,
                now,
                delay,
            )?
        } else {
            Probe::open(
                &mut self.adapter,
                epoch,
                choice,
                now,
                Duration::from_secs(15),
                delay,
            )?
        };
        self.recovery_trial = Some(RecoveryTrial { decision, probe });
        Ok(())
    }

    pub(super) fn cancel_recovery_trial(&mut self) -> Result<(), ComponentError> {
        if let Some(trial) = self.recovery_trial.take() {
            trial.probe.cancel(&mut self.adapter)?;
        }
        Ok(())
    }

    fn next_profile(&self, stage: u8) -> Option<Decision> {
        let active = u8::try_from(self.adapter.active_profile()?).ok()?;
        let count = self.adapter.profile_count()?;
        let mut next = (stage + 1) % count;
        if next == active {
            next = (next + 1) % count;
        }
        Some(Decision::SwitchProfile(next))
    }

    fn advance_trial(
        &mut self,
        now: Instant,
        approve_route: &mut impl FnMut(SocketAddr, &[u8]) -> bool,
        mut approve_profile: impl FnMut(u8, SocketAddr, &[u8]) -> bool,
    ) -> Option<(RefreshStatus, Option<Poll>)> {
        let mut trial = self.recovery_trial.take()?;
        let decision = trial.decision;
        let verdict = trial
            .probe
            .check(&self.adapter, now, &mut |peer, native| match decision {
                Decision::SwitchProfile(stage) => approve_profile(stage, peer, native),
                _ => approve_route(peer, native),
            });
        if matches!(verdict, Ok(Verdict::Pending)) {
            let poll = trial.probe.forward(&mut self.adapter, now);
            self.recovery_trial = Some(trial);
            let status = if matches!(decision, Decision::SwitchProfile(_)) {
                RefreshStatus::ProfileProbing
            } else {
                RefreshStatus::RecoveryProbing
            };
            return Some((status, poll));
        }
        self.last = now;
        let status = self
            .finish_trial(trial, verdict)
            .unwrap_or_else(RefreshStatus::HandoffFailed);
        Some((status, self.adapter.step()))
    }

    fn finish_trial(
        &mut self,
        trial: RecoveryTrial,
        verdict: Result<Verdict, ReplaceError>,
    ) -> Result<RefreshStatus, ReplaceError> {
        let decision = trial.decision;
        if matches!(verdict, Ok(Verdict::Approved)) {
            let discarded = trial.probe.install(&mut self.adapter)?;
            self.pending = None;
            if let Decision::SwitchProfile(stage) = decision {
                if !self.watchdog.confirm_profile(stage) {
                    return Err(ReplaceError::Accounting(ComponentError::InvalidTransition));
                }
                return Ok(RefreshStatus::ProfileReplaced(discarded));
            }
            self.watchdog.reset_remote();
            return Ok(RefreshStatus::RecoveryReplaced(discarded));
        }
        trial
            .probe
            .cancel(&mut self.adapter)
            .map_err(ReplaceError::Accounting)?;
        verdict?;
        if let Decision::SwitchProfile(stage) = decision {
            self.pending = self.next_profile(stage);
            Ok(RefreshStatus::ProfileExpired)
        } else {
            self.pending = Some(decision);
            Ok(RefreshStatus::RecoveryExpired)
        }
    }

    /// Drive either one candidate-profile probe or the existing DNS path.
    /// Both approval policies must be independently authorized and nonblocking.
    /// A correlated reply indicates responsiveness, not WireGuard authentication.
    /// There is no implicit downgrade to an unverified profile handoff.
    pub fn step_with_verified_recovery(
        &mut self,
        now: Instant,
        choose_dns: impl FnOnce(Candidates) -> Option<RouteChoice>,
        mut approve_dns: impl FnMut(SocketAddr, &[u8]) -> bool,
        approve_profile: impl FnMut(u8, SocketAddr, &[u8]) -> bool,
    ) -> (RefreshStatus, Option<Poll>) {
        if let Some(result) = self.advance_trial(now, &mut approve_dns, approve_profile) {
            result
        } else {
            self.step_with_verified_dns(now, choose_dns, approve_dns)
        }
    }
}
