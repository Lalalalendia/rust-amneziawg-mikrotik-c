//! Asynchronous recovery lookup using the existing periodic resolver.

use crate::config::general::Mode;

use super::{
    Activity, Candidates, Decision, Endpoint, INTERVAL, Instant, LookupError, Poll, RefreshStatus,
    RemoteEpoch, ReplaceError, ResolvedHandoff, RouteChoice, SocketAddr, Supervised, Update,
};

impl Supervised {
    pub(super) fn cancel_recovery_lookup(&mut self, now: Instant) {
        if let Some(refresh) = &mut self.refresh {
            if refresh.recovery_pending() {
                refresh.reset(now);
            }
        }
    }

    /// Explicit resolver-backed observation path. Select the configured port
    /// once per lookup attempt, retain the current pair while resolution runs,
    /// and never fall back to an arbitrary endpoint on lookup failure.
    /// Requires an already enabled hostname DNS resolver.
    pub fn observe_resolving(
        &mut self,
        observed: &RemoteEpoch,
        now: Instant,
        sample: Activity,
        choose_port: impl FnOnce(Decision, SocketAddr) -> Option<u16>,
    ) -> Result<Update, ReplaceError> {
        self.adapter.check_remote(observed)?;
        if now.saturating_duration_since(self.last) < INTERVAL {
            return Ok(Update::Early);
        }
        if !sample.remote_replied {
            if let Some(refresh) = &self.refresh {
                if refresh.recovery_pending() {
                    self.last = now;
                    return self
                        .pending
                        .map(Update::Resolving)
                        .ok_or(ReplaceError::Stale);
                }
            }
        }
        let update = self.observe(observed, now, sample, |_| None)?;
        let Update::AwaitingCandidate(decision) = update else {
            return Ok(update);
        };
        let Some(refresh) = &mut self.refresh else {
            return Ok(Update::LookupFailed(LookupError::InvalidEndpoint));
        };
        let current = self.adapter.remote_peer().ok_or(ReplaceError::Stopped)?;
        let Some(port) = choose_port(decision, current) else {
            return Ok(update);
        };
        Ok(
            match refresh.begin_recovery(&self.adapter, now, decision, port) {
                Ok(()) => Update::Resolving(decision),
                Err(error) => Update::LookupFailed(error),
            },
        )
    }

    fn advance_lookup(
        &mut self,
        now: Instant,
        choose: impl FnOnce(Decision, Candidates) -> Option<ResolvedHandoff>,
    ) -> Option<RefreshStatus> {
        let result = self.refresh.as_mut()?.poll_recovery(&self.adapter, now)?;
        if let Err(status) = result {
            if status != RefreshStatus::RecoveryResolving {
                self.last = now;
            }
            return Some(status);
        }
        let answer = result.ok()?;
        self.last = now;
        if self.pending != Some(answer.decision) {
            return Some(RefreshStatus::HandoffFailed(ReplaceError::Stale));
        }
        let candidates = answer.candidates;
        let endpoint = match choose(answer.decision, candidates) {
            Some(ResolvedHandoff::Direct(next))
                if (candidates.v4 == Some(next.peer) || candidates.v6 == Some(next.peer))
                    && next.bind.is_ipv4() == next.peer.is_ipv4() =>
            {
                next
            }
            Some(ResolvedHandoff::Verified(choice)) => {
                return Some(self.start_resolved_trial(
                    now,
                    answer.epoch,
                    answer.decision,
                    candidates,
                    choice,
                ));
            }
            _ => return Some(RefreshStatus::RecoveryDeclined),
        };
        Some(
            match self.complete_handoff(&answer.epoch, now, answer.decision, endpoint) {
                Ok(Update::Replaced(_, discarded)) => RefreshStatus::RecoveryReplaced(discarded),
                Ok(Update::Probing(_)) => RefreshStatus::ProfileProbing,
                Err(error) => RefreshStatus::HandoffFailed(error),
                Ok(_) => RefreshStatus::HandoffFailed(ReplaceError::Stale),
            },
        )
    }

    fn start_resolved_trial(
        &mut self,
        now: Instant,
        epoch: RemoteEpoch,
        decision: Decision,
        answer: Candidates,
        choice: RouteChoice,
    ) -> RefreshStatus {
        let compatible = |next: Endpoint| next.bind.is_ipv4() == next.peer.is_ipv4();
        if self.adapter.active_mode() != Some(Mode::Normal)
            || !choice.listed(answer)
            || !compatible(choice.preferred)
            || !choice.alternate.is_none_or(compatible)
        {
            return RefreshStatus::RecoveryDeclined;
        }
        let Some(refresh) = &self.refresh else {
            return RefreshStatus::RecoveryDeclined;
        };
        let delay = refresh.recovery_delay();
        match self.begin_recovery_trial(epoch, decision, choice, now, delay) {
            Ok(()) if matches!(decision, Decision::SwitchProfile(_)) => {
                RefreshStatus::ProfileProbing
            }
            Ok(()) => RefreshStatus::RecoveryProbing,
            Err(error) => RefreshStatus::HandoffFailed(error),
        }
    }

    /// Poll the shared resolver first, otherwise use the existing verified
    /// profile/DNS path. The endpoint selector must independently authorize
    /// the exact returned address. The result is not proof of peer liveness.
    pub fn step_with_resolved_recovery(
        &mut self,
        now: Instant,
        choose_recovery: impl FnOnce(Decision, Candidates) -> Option<Endpoint>,
        choose_dns: impl FnOnce(Candidates) -> Option<RouteChoice>,
        approve_dns: impl FnMut(SocketAddr, &[u8]) -> bool,
        approve_profile: impl FnMut(u8, SocketAddr, &[u8]) -> bool,
    ) -> (RefreshStatus, Option<Poll>) {
        self.step_with_resolved_handoff(
            now,
            |decision, answer| choose_recovery(decision, answer).map(ResolvedHandoff::Direct),
            choose_dns,
            approve_dns,
            approve_profile,
        )
    }

    /// A verified choice retains the active pair while the preferred family
    /// and then its authorized alternate are tested using one spare socket.
    /// The DNS approval callback also authorizes unchanged-codec recovery
    /// replies; profile changes use the separate profile approval callback.
    pub fn step_with_resolved_handoff(
        &mut self,
        now: Instant,
        choose_recovery: impl FnOnce(Decision, Candidates) -> Option<ResolvedHandoff>,
        choose_dns: impl FnOnce(Candidates) -> Option<RouteChoice>,
        approve_dns: impl FnMut(SocketAddr, &[u8]) -> bool,
        approve_profile: impl FnMut(u8, SocketAddr, &[u8]) -> bool,
    ) -> (RefreshStatus, Option<Poll>) {
        if let Some(status) = self.advance_lookup(now, choose_recovery) {
            return (status, self.adapter.step());
        }
        self.step_with_verified_recovery(now, choose_dns, approve_dns, approve_profile)
    }
}
