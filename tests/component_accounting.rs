use std::io::{self, Write};

use awg_proxy_rust::metrics::accounting::UsageError;
use awg_proxy_rust::metrics::diagnostics::{Event, Severity, emit};
use awg_proxy_rust::runtime::component::{ComponentAccounting, ComponentError, Update};
use awg_proxy_rust::runtime::lifecycle::{Action, FailureKind, State, StopReason, Transition};

fn start_stop(component: &mut ComponentAccounting) {
    component.apply(Action::Start).unwrap();
    component
        .apply(Action::RequestStop(StopReason::Requested))
        .unwrap();
}

#[test]
fn completion_requires_a_zero_outstanding_balance() {
    let mut component = ComponentAccounting::new(8);
    component.reserve(3).unwrap();
    start_stop(&mut component);
    assert_eq!(
        component.apply(Action::CompleteStop),
        Err(ComponentError::ResourcesOutstanding)
    );
    assert_eq!(component.state(), State::Stopping(StopReason::Requested));
    assert_eq!(component.events().get(Event::ShutdownCompleted).value, 0);
    component.release(3).unwrap();
    assert_eq!(
        component.apply(Action::CompleteStop).unwrap(),
        Update {
            transition: Transition::Changed,
            event: Some(Event::ShutdownCompleted),
        }
    );
    assert_eq!(component.state(), State::Stopped(StopReason::Requested));
    assert_eq!(component.usage().peak(), 3);
    assert_eq!(component.events().get(Event::ShutdownCompleted).value, 1);
}

#[test]
fn repeated_stop_notices_do_not_duplicate_events() {
    let mut component = ComponentAccounting::new(0);
    start_stop(&mut component);
    assert_eq!(
        component.apply(Action::RequestStop(StopReason::Deadline)),
        Ok(Update {
            transition: Transition::Unchanged,
            event: None,
        })
    );
    component.apply(Action::CompleteStop).unwrap();
    assert_eq!(
        component.apply(Action::CompleteStop),
        Ok(Update {
            transition: Transition::Unchanged,
            event: None,
        })
    );
    assert_eq!(component.events().get(Event::ShutdownStarted).value, 1);
    assert_eq!(component.events().get(Event::ShutdownCompleted).value, 1);
}

#[test]
fn failure_retains_outstanding_units_and_never_becomes_success() {
    let mut component = ComponentAccounting::new(4);
    component.reserve(4).unwrap();
    start_stop(&mut component);
    assert_eq!(
        component
            .apply(Action::Fail(FailureKind::Cleanup))
            .unwrap()
            .event,
        Some(Event::ComponentFailed)
    );
    assert_eq!(component.usage().current(), 4);
    assert_eq!(
        component.apply(Action::Fail(FailureKind::Operation)),
        Ok(Update {
            transition: Transition::Unchanged,
            event: None,
        })
    );
    assert_eq!(component.reserve(0), Err(ComponentError::AdmissionClosed));
    component.release(4).unwrap();
    assert_eq!(component.usage().current(), 0);
    assert_eq!(
        component.apply(Action::CompleteStop),
        Err(ComponentError::InvalidTransition)
    );
    assert_eq!(
        component.state(),
        State::Failed {
            cause: FailureKind::Cleanup,
            requested_stop: Some(StopReason::Requested),
        }
    );
    assert_eq!(component.events().get(Event::ComponentFailed).value, 1);
    assert_eq!(component.events().get(Event::ShutdownCompleted).value, 0);
}

#[test]
fn failed_reservations_count_limits_without_mutating_usage() {
    let mut component = ComponentAccounting::new(u64::MAX);
    component.reserve(u64::MAX).unwrap();
    assert_eq!(
        component.reserve(1),
        Err(ComponentError::Usage(UsageError::LimitExceeded))
    );
    assert_eq!(component.usage().current(), u64::MAX);
    assert_eq!(component.events().get(Event::ResourceLimit).value, 1);
    component.release(u64::MAX).unwrap();
    assert_eq!(
        component.release(1),
        Err(ComponentError::Usage(UsageError::ReleaseExceedsUsage))
    );
    assert_eq!(component.usage().current(), 0);
    start_stop(&mut component);
    assert_eq!(component.reserve(1), Err(ComponentError::AdmissionClosed));
    assert_eq!(component.events().get(Event::ResourceLimit).value, 1);
}

#[test]
fn every_small_budget_drains_before_completion() {
    let mut cases = 0;
    for limit in 0..=8 {
        for initial in 0..=limit {
            for release in 0..=initial {
                let mut component = ComponentAccounting::new(limit);
                component.reserve(initial).unwrap();
                start_stop(&mut component);
                component.release(release).unwrap();
                let result = component.apply(Action::CompleteStop);
                if initial == release {
                    assert!(result.is_ok());
                    assert!(component.state().is_terminal());
                } else {
                    assert_eq!(result, Err(ComponentError::ResourcesOutstanding));
                    assert_eq!(component.state(), State::Stopping(StopReason::Requested));
                    component.release(initial - release).unwrap();
                    component.apply(Action::CompleteStop).unwrap();
                }
                assert_eq!(component.usage().current(), 0);
                assert_eq!(component.events().get(Event::ShutdownCompleted).value, 1);
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 165);
}

struct ClosedWriter;

impl Write for ClosedWriter {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn disabled_or_failed_logging_cannot_change_counted_transitions() {
    let mut component = ComponentAccounting::new(0);
    let update = component
        .apply(Action::RequestStop(StopReason::Requested))
        .unwrap();
    let event = update.event.unwrap();
    assert!(!emit(&mut ClosedWriter, None, event).unwrap());
    assert_eq!(
        emit(&mut ClosedWriter, Some(Severity::Info), event)
            .unwrap_err()
            .kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(component.events().get(Event::ShutdownStarted).value, 1);
    assert_eq!(component.state(), State::Stopping(StopReason::Requested));
    component.apply(Action::CompleteStop).unwrap();
    assert_eq!(component.events().get(Event::ShutdownCompleted).value, 1);
}
