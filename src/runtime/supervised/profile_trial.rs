//! One make-before-break fallback trial, sharing the existing DNS probe.

use super::super::fixed::probe::{Probe, Verdict};
use super::{
    Candidates, ComponentError, Decision, Endpoint, FixedAdapter, Instant, Poll, ProfileTrial,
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
        let probe =
            Probe::open_profile(&mut self.adapter, epoch, usize::from(stage), endpoint, now)?;
        self.profile_trial = Some(ProfileTrial { stage, probe });
        Ok(())
    }

    pub(super) fn cancel_profile_trial(&mut self) -> Result<(), ComponentError> {
        if let Some(trial) = self.profile_trial.take() {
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

    fn advance_profile(
        &mut self,
        now: Instant,
        mut approve: impl FnMut(u8, SocketAddr, &[u8]) -> bool,
    ) -> Option<(RefreshStatus, Option<Poll>)> {
        let mut trial = self.profile_trial.take()?;
        let stage = trial.stage;
        let verdict = trial.probe.check(&self.adapter, now, &mut |peer, native| {
            approve(stage, peer, native)
        });
        if matches!(verdict, Ok(Verdict::Pending)) {
            let poll = trial.probe.forward(&mut self.adapter, now);
            self.profile_trial = Some(trial);
            return Some((RefreshStatus::ProfileProbing, poll));
        }
        self.last = now;
        let status = self
            .finish_profile(trial, verdict)
            .unwrap_or_else(RefreshStatus::HandoffFailed);
        Some((status, self.adapter.step()))
    }

    fn finish_profile(
        &mut self,
        trial: ProfileTrial,
        verdict: Result<Verdict, ReplaceError>,
    ) -> Result<RefreshStatus, ReplaceError> {
        if matches!(verdict, Ok(Verdict::Approved)) {
            let discarded = trial.probe.install(&mut self.adapter)?;
            if !self.watchdog.confirm_profile(trial.stage) {
                return Err(ReplaceError::Accounting(ComponentError::InvalidTransition));
            }
            self.pending = None;
            return Ok(RefreshStatus::ProfileReplaced(discarded));
        }
        trial
            .probe
            .cancel(&mut self.adapter)
            .map_err(ReplaceError::Accounting)?;
        verdict?;
        // A silent/declined candidate is never committed. Try the next
        // inactive stage only on a later complete observation.
        self.pending = self.next_profile(trial.stage);
        Ok(RefreshStatus::ProfileExpired)
    }

    /// Drive either one candidate-profile probe or the existing DNS path.
    /// Both approval policies must be independently authorized and nonblocking.
    /// A correlated reply indicates responsiveness, not WireGuard authentication.
    /// There is no implicit downgrade to an unverified profile handoff.
    pub fn step_with_verified_recovery(
        &mut self,
        now: Instant,
        choose_dns: impl FnOnce(Candidates) -> Option<RouteChoice>,
        approve_dns: impl FnMut(SocketAddr, &[u8]) -> bool,
        approve_profile: impl FnMut(u8, SocketAddr, &[u8]) -> bool,
    ) -> (RefreshStatus, Option<Poll>) {
        if let Some(result) = self.advance_profile(now, approve_profile) {
            result
        } else {
            self.step_with_verified_dns(now, choose_dns, approve_dns)
        }
    }
}
