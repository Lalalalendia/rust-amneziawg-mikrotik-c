//! A bounded, caller-owned fixed-pair driver. Not a production event backend.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::time::{Duration, Instant};

use super::super::component::ComponentError;
use super::super::lifecycle::StopReason;
use super::{FixedAdapter, Poll};
use crate::transport::{Progress, Receive, Transmit};

const IDLE_WAIT: Duration = Duration::from_millis(1);

/// One bounded stop request. Dropping this handle also stops the driver.
pub struct StopHandle(SyncSender<()>);

/// Exclusive receiver; its channel has room for only one request.
pub struct StopSignal(Receiver<()>);

pub fn stop_channel() -> (StopHandle, StopSignal) {
    let (sender, receiver) = mpsc::sync_channel(1);
    (StopHandle(sender), StopSignal(receiver))
}

impl StopHandle {
    /// Nonblocking and idempotent while the receiver exists.
    pub fn request(&self) -> bool {
        matches!(self.0.try_send(()), Ok(()) | Err(TrySendError::Full(())))
    }
}

impl StopSignal {
    fn check(&self) -> Option<StopReason> {
        match self.0.try_recv() {
            Ok(()) => Some(StopReason::Requested),
            Err(TryRecvError::Disconnected) => Some(StopReason::DependencyStopped),
            Err(TryRecvError::Empty) => None,
        }
    }

    fn wait(&self, duration: Duration) -> Option<StopReason> {
        match self.0.recv_timeout(duration) {
            Ok(()) => Some(StopReason::Requested),
            Err(RecvTimeoutError::Disconnected) => Some(StopReason::DependencyStopped),
            Err(RecvTimeoutError::Timeout) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RunCounts {
    pub polls: u64,
    pub idle_waits: u64,
    pub outbound_sent: u64,
    pub inbound_sent: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunReport {
    pub reason: StopReason,
    pub counts: RunCounts,
    pub peak_sockets: u64,
    pub remaining_sockets: u64,
}

fn productive(progress: Progress) -> bool {
    matches!(progress.receive, Receive::Queued(_))
        || matches!(progress.transmit, Transmit::Sent(_) | Transmit::Expired(_))
}

impl RunCounts {
    fn observe(&mut self, poll: Poll) -> bool {
        self.polls = self.polls.saturating_add(1);
        if matches!(poll.io.outbound.transmit, Transmit::Sent(_)) {
            self.outbound_sent = self.outbound_sent.saturating_add(1);
        }
        if matches!(poll.io.inbound.transmit, Transmit::Sent(_)) {
            self.inbound_sent = self.inbound_sent.saturating_add(1);
        }
        productive(poll.io.outbound) || productive(poll.io.inbound)
    }
}

pub(in crate::runtime) fn drive(
    deadline: Instant,
    signal: StopSignal,
    mut step: impl FnMut(Instant) -> Result<Poll, ComponentError>,
) -> Result<(StopReason, RunCounts), ComponentError> {
    let mut counts = RunCounts::default();
    let reason = loop {
        if let Some(reason) = signal.check() {
            break reason;
        }
        let now = Instant::now();
        if now >= deadline {
            break StopReason::Deadline;
        }
        let poll = step(now)?;
        if !counts.observe(poll) {
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .min(IDLE_WAIT);
            counts.idle_waits = counts.idle_waits.saturating_add(1);
            if let Some(reason) = signal.wait(wait) {
                break reason;
            }
        }
    };
    Ok((reason, counts))
}

/// Run both directions under one owner until a stop request, disconnect or
/// absolute monotonic deadline. A stop cancels queued traffic, not a drain.
/// Check control before every poll. Idle and error-only polls wait briefly
/// without spinning; an arriving stop wakes the wait. No thread is spawned,
/// no socket is learned from traffic, and no service is enabled by this API.
/// The caller chooses the execution thread and an absolute deadline.
pub fn run_fixed(
    mut adapter: FixedAdapter,
    deadline: Instant,
    signal: StopSignal,
) -> Result<RunReport, ComponentError> {
    if adapter.active_mode().is_none() {
        return Err(ComponentError::AdmissionClosed);
    }
    let (reason, counts) = drive(deadline, signal, |_| {
        adapter.step().ok_or(ComponentError::AdmissionClosed)
    })?;
    adapter.stop(reason)?;
    Ok(RunReport {
        reason,
        counts,
        peak_sockets: adapter.sockets().usage().peak(),
        remaining_sockets: adapter.sockets().usage().current(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    #[test]
    fn only_actual_admission_or_transmit_progress_skips_wait() {
        for (receive, transmit, expected) in [
            (Receive::Idle, Transmit::Idle, false),
            (
                Receive::Backpressure,
                Transmit::Deferred(ErrorKind::WouldBlock),
                false,
            ),
            (
                Receive::Failed(ErrorKind::InvalidData),
                Transmit::Idle,
                false,
            ),
            (Receive::Oversized, Transmit::Idle, false),
            (Receive::Idle, Transmit::Failed(ErrorKind::Other), false),
            (Receive::Queued(0), Transmit::Idle, true),
            (Receive::Idle, Transmit::Sent(0), true),
            (Receive::Backpressure, Transmit::Expired(20), true),
        ] {
            assert_eq!(
                productive(Progress {
                    receive,
                    transmit,
                    pending: 0,
                    pending_bytes: 0,
                }),
                expected
            );
        }
    }

    #[test]
    fn bounded_signal_coalesces_requests_and_preserves_a_queued_request() {
        let (handle, signal) = stop_channel();
        assert_eq!(signal.check(), None);
        for _ in 0..100 {
            assert!(handle.request());
        }
        drop(handle);
        assert_eq!(signal.check(), Some(StopReason::Requested));
        assert_eq!(signal.check(), Some(StopReason::DependencyStopped));
    }
}
