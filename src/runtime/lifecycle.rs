//! Explicit lifecycle bookkeeping, independent of I/O and worker ownership.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopReason {
    Requested,
    Deadline,
    DependencyStopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureKind {
    Initialization,
    Operation,
    Cleanup,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    New,
    Running,
    Stopping(StopReason),
    Stopped(StopReason),
    Failed {
        cause: FailureKind,
        requested_stop: Option<StopReason>,
    },
}

impl State {
    /// A terminal bookkeeping state does not prove external resource release.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Stopped(_) | Self::Failed { .. })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Start,
    RequestStop(StopReason),
    CompleteStop,
    Fail(FailureKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transition {
    Changed,
    Unchanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidTransition;

impl fmt::Display for InvalidTransition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid component lifecycle transition")
    }
}

impl std::error::Error for InvalidTransition {}

/// Single-owner lifecycle bookkeeping. The caller must report actual start,
/// stop requests, confirmed cleanup and failures in the appropriate order.
/// No timer, resource acquisition, cancellation or worker execution occurs.
#[derive(Debug, Eq, PartialEq)]
pub struct Lifecycle {
    state: State,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl Lifecycle {
    pub const fn new() -> Self {
        Self { state: State::New }
    }

    pub const fn state(&self) -> State {
        self.state
    }

    /// Reject invalid actions without mutation. Repeated stop/failure notices
    /// preserve the first reason; cleanup completion is explicit.
    pub fn apply(&mut self, action: Action) -> Result<Transition, InvalidTransition> {
        let next = match (self.state, action) {
            (State::New, Action::Start) => State::Running,
            (State::New | State::Running, Action::RequestStop(reason)) => State::Stopping(reason),
            (State::Stopping(reason), Action::CompleteStop) => State::Stopped(reason),
            (State::New | State::Running, Action::Fail(cause)) => State::Failed {
                cause,
                requested_stop: None,
            },
            (State::Stopping(reason), Action::Fail(cause)) => State::Failed {
                cause,
                requested_stop: Some(reason),
            },
            (State::Stopping(_) | State::Stopped(_), Action::RequestStop(_))
            | (State::Stopped(_), Action::CompleteStop)
            | (State::Failed { .. }, Action::Fail(_)) => {
                return Ok(Transition::Unchanged);
            }
            _ => return Err(InvalidTransition),
        };
        self.state = next;
        Ok(Transition::Changed)
    }
}
