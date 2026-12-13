//! Combine local lifecycle and resource-accounting contracts.
//! No external acquisition, cancellation, I/O or worker execution occurs.

use std::fmt;

use super::lifecycle::{Action, Lifecycle, State, Transition};
use crate::metrics::accounting::{EventCounts, ResourceUsage, UsageError};
use crate::metrics::diagnostics::Event;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComponentError {
    InvalidTransition,
    AdmissionClosed,
    ResourcesOutstanding,
    Usage(UsageError),
}

impl fmt::Display for ComponentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTransition => f.write_str("invalid component transition"),
            Self::AdmissionClosed => f.write_str("component admission is closed"),
            Self::ResourcesOutstanding => f.write_str("recorded resources remain outstanding"),
            Self::Usage(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl std::error::Error for ComponentError {}

/// Event returned to the caller for optional emission. It has already been
/// counted, so writing or retrying the diagnostic must not count it again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Update {
    pub transition: Transition,
    pub event: Option<Event>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ComponentAccounting {
    lifecycle: Lifecycle,
    usage: ResourceUsage,
    events: EventCounts,
}

impl ComponentAccounting {
    pub fn new(limit: u64) -> Self {
        Self {
            lifecycle: Lifecycle::new(),
            usage: ResourceUsage::new(limit),
            events: EventCounts::default(),
        }
    }

    pub const fn state(&self) -> State {
        self.lifecycle.state()
    }

    pub const fn usage(&self) -> &ResourceUsage {
        &self.usage
    }

    pub const fn events(&self) -> &EventCounts {
        &self.events
    }

    /// Admission is allowed during initialization and normal operation.
    /// Once stopping starts, even a zero-unit reservation is rejected.
    /// A limit rejection is counted; the logical usage remains unchanged.
    pub fn reserve(&mut self, units: u64) -> Result<(), ComponentError> {
        if !matches!(self.state(), State::New | State::Running) {
            return Err(ComponentError::AdmissionClosed);
        }
        if let Err(error) = self.usage.reserve(units) {
            self.events.record(Event::ResourceLimit);
            return Err(ComponentError::Usage(error));
        }
        Ok(())
    }

    /// Record a confirmed release, including late cleanup after failure.
    /// This does not turn a failed lifecycle into a successful stop.
    pub fn release(&mut self, units: u64) -> Result<(), ComponentError> {
        self.usage.release(units).map_err(ComponentError::Usage)
    }

    /// Completion is rejected until the recorded outstanding usage is zero.
    /// Lifecycle notices are counted once on an actual state transition.
    pub fn apply(&mut self, action: Action) -> Result<Update, ComponentError> {
        if matches!(action, Action::CompleteStop)
            && matches!(self.state(), State::Stopping(_))
            && self.usage.current() != 0
        {
            return Err(ComponentError::ResourcesOutstanding);
        }
        let transition = self
            .lifecycle
            .apply(action)
            .map_err(|_| ComponentError::InvalidTransition)?;
        let event = if transition == Transition::Changed {
            match action {
                Action::Start => None,
                Action::RequestStop(_) => Some(Event::ShutdownStarted),
                Action::CompleteStop => Some(Event::ShutdownCompleted),
                Action::Fail(_) => Some(Event::ComponentFailed),
            }
        } else {
            None
        };
        if let Some(event) = event {
            self.events.record(event);
        }
        Ok(Update { transition, event })
    }
}
