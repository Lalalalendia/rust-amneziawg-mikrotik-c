//! Continuous supervised polling with independently supplied control decisions.

use super::super::fixed::driver::{RunReport, StopSignal, drive};
use super::{
    Activity, Candidates, ComponentError, Decision, Endpoint, INTERVAL, Instant, Poll,
    RefreshStatus, RemoteEpoch, ReplaceError, ResolvedHandoff, RouteChoice, SocketAddr, StopReason,
    Supervised, Update,
};

/// All methods must be nonblocking. Observation is not inferred from traffic
/// or a visible wire header. The caller supplies the original epoch for each
/// independently authorized interval; stale observations are rejected.
/// Candidate selection and DNS response approval retain their existing trust
/// boundaries. A missing observation does not fabricate a watchdog tick.
pub trait ControlPolicy {
    fn choose_dns(&self, candidates: Candidates) -> Option<RouteChoice>;
    fn approve_dns(&self, peer: SocketAddr, native: &[u8]) -> bool;
    /// Separate authorization for the candidate codec. Default deny.
    fn approve_profile(&self, _stage: u8, _peer: SocketAddr, _native: &[u8]) -> bool {
        false
    }
    fn activity(&self, now: Instant, current: &RemoteEpoch) -> Option<(RemoteEpoch, Activity)>;
    fn choose_recovery(&self, decision: Decision) -> Option<Endpoint>;

    /// Optional context-aware selection. The address is the actual current
    /// peer, not the previously proposed or locally bound socket address.
    fn choose_recovery_from(&self, decision: Decision, _current: SocketAddr) -> Option<Endpoint> {
        self.choose_recovery(decision)
    }

    /// Explicit opt-in; the original direct-candidate behavior is unchanged.
    fn resolves_recovery(&self) -> bool {
        false
    }

    fn recovery_port(&self, _decision: Decision, _current: SocketAddr) -> Option<u16> {
        None
    }

    /// Independently authorize an exact returned endpoint. Default deny.
    fn choose_resolved_recovery(
        &self,
        _decision: Decision,
        _answer: Candidates,
    ) -> Option<Endpoint> {
        None
    }

    /// Choose an explicitly verified route or retain legacy direct behavior.
    fn choose_resolved_handoff(
        &self,
        decision: Decision,
        answer: Candidates,
    ) -> Option<ResolvedHandoff> {
        self.choose_resolved_recovery(decision, answer)
            .map(ResolvedHandoff::Direct)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ControlCounts {
    pub dns_handoffs: u64,
    pub recovery_handoffs: u64,
    pub missing_observations: u64,
    pub stale_observations: u64,
    pub failed_handoffs: u64,
    pub recovery_lookup_failures: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SupervisedReport {
    pub run: RunReport,
    pub control: ControlCounts,
}

pub(super) struct Turn {
    last_check: Instant,
    counts: ControlCounts,
}

impl Turn {
    pub(super) fn new(service: &Supervised) -> Self {
        Self {
            last_check: service.last,
            counts: ControlCounts::default(),
        }
    }

    fn failure(&mut self, error: ReplaceError) -> Result<(), ComponentError> {
        match error {
            ReplaceError::Accounting(error) => return Err(error),
            ReplaceError::Stopped => return Err(ComponentError::AdmissionClosed),
            ReplaceError::Stale => {
                self.counts.stale_observations = self.counts.stale_observations.saturating_add(1);
            }
            ReplaceError::Transport(_) => {
                self.counts.failed_handoffs = self.counts.failed_handoffs.saturating_add(1);
            }
        }
        Ok(())
    }

    fn observe(
        &mut self,
        service: &mut Supervised,
        now: Instant,
        policy: &impl ControlPolicy,
    ) -> Result<(), ComponentError> {
        if now.saturating_duration_since(self.last_check) < INTERVAL {
            return Ok(());
        }
        self.last_check = now;
        let current = service
            .adapter()
            .remote_epoch()
            .ok_or(ComponentError::AdmissionClosed)?;
        let Some((epoch, sample)) = policy.activity(now, &current) else {
            self.counts.missing_observations = self.counts.missing_observations.saturating_add(1);
            return Ok(());
        };
        let peer = service
            .adapter()
            .remote_peer()
            .ok_or(ComponentError::AdmissionClosed)?;
        let update = if policy.resolves_recovery() {
            service.observe_resolving(&epoch, now, sample, |decision, current| {
                policy.recovery_port(decision, current)
            })
        } else {
            service.observe(&epoch, now, sample, |decision| {
                policy.choose_recovery_from(decision, peer)
            })
        };
        match update {
            Ok(Update::Replaced(_, _)) => {
                self.counts.recovery_handoffs = self.counts.recovery_handoffs.saturating_add(1);
            }
            Ok(Update::LookupFailed(_)) => {
                self.counts.recovery_lookup_failures =
                    self.counts.recovery_lookup_failures.saturating_add(1);
            }
            Ok(_) => {}
            Err(error) => self.failure(error)?,
        }
        Ok(())
    }

    pub(super) fn step(
        &mut self,
        service: &mut Supervised,
        now: Instant,
        policy: &impl ControlPolicy,
    ) -> Result<Poll, ComponentError> {
        let resolves = policy.resolves_recovery();
        let (status, poll) = if resolves {
            // Observe a due old-route reply before consuming a queued lookup.
            self.observe(service, now, policy)?;
            service.step_with_resolved_handoff(
                now,
                |decision, candidates| policy.choose_resolved_handoff(decision, candidates),
                |candidates| policy.choose_dns(candidates),
                |peer, native| policy.approve_dns(peer, native),
                |stage, peer, native| policy.approve_profile(stage, peer, native),
            )
        } else {
            service.step_with_verified_recovery(
                now,
                |candidates| policy.choose_dns(candidates),
                |peer, native| policy.approve_dns(peer, native),
                |stage, peer, native| policy.approve_profile(stage, peer, native),
            )
        };
        let poll = poll.ok_or(ComponentError::AdmissionClosed)?;
        match status {
            RefreshStatus::Replaced(_) => {
                self.last_check = now;
                self.counts.dns_handoffs = self.counts.dns_handoffs.saturating_add(1);
            }
            RefreshStatus::ProfileReplaced(_) | RefreshStatus::RecoveryReplaced(_) => {
                self.last_check = now;
                self.counts.recovery_handoffs = self.counts.recovery_handoffs.saturating_add(1);
            }
            RefreshStatus::ProfileExpired | RefreshStatus::RecoveryExpired => {
                self.last_check = now;
                self.counts.failed_handoffs = self.counts.failed_handoffs.saturating_add(1);
            }
            RefreshStatus::RecoveryLookupFailed(_) => {
                self.last_check = now;
                self.counts.recovery_lookup_failures =
                    self.counts.recovery_lookup_failures.saturating_add(1);
            }
            RefreshStatus::RecoveryDeclined => {
                self.last_check = now;
                self.counts.failed_handoffs = self.counts.failed_handoffs.saturating_add(1);
            }
            RefreshStatus::HandoffFailed(error) => self.failure(error)?,
            _ => {}
        }
        if !resolves {
            self.observe(service, now, policy)?;
        }
        Ok(poll)
    }

    pub(super) fn counts(&self) -> ControlCounts {
        self.counts
    }
}

/// Drive the existing verified DNS and watchdog controller using the same
/// bounded cancellation loop as run_fixed. Normal-mode verified DNS only;
/// reverse-mode DNS changes remain declined. There is no implicit fallback
/// to an unverified DNS handoff. The caller owns the control policy and thread.
/// A recoverable transport failure retains the active pair for later retries.
/// On a terminal control failure, attempt cleanup before returning the error.
pub fn run_supervised(
    mut service: Supervised,
    deadline: Instant,
    signal: StopSignal,
    policy: &impl ControlPolicy,
) -> Result<SupervisedReport, ComponentError> {
    if service.adapter().active_mode().is_none() {
        return Err(ComponentError::AdmissionClosed);
    }
    let mut turn = Turn::new(&service);
    let result = drive(deadline, signal, |now| turn.step(&mut service, now, policy));
    let reason = result
        .as_ref()
        .map_or(StopReason::DependencyStopped, |(reason, _)| *reason);
    service.stop(reason)?;
    let (reason, counts) = result?;
    let usage = service.adapter().sockets().usage();
    Ok(SupervisedReport {
        run: RunReport {
            reason,
            counts,
            peak_sockets: usage.peak(),
            remaining_sockets: usage.current(),
        },
        control: turn.counts(),
    })
}
