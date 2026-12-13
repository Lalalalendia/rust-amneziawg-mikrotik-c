use awg_proxy_rust::runtime::lifecycle::{
    Action, FailureKind, InvalidTransition, Lifecycle, State, StopReason, Transition,
};

const REASONS: [StopReason; 3] = [
    StopReason::Requested,
    StopReason::Deadline,
    StopReason::DependencyStopped,
];

const FAILURES: [FailureKind; 3] = [
    FailureKind::Initialization,
    FailureKind::Operation,
    FailureKind::Cleanup,
];

const ACTIONS: [Action; 8] = [
    Action::Start,
    Action::RequestStop(StopReason::Requested),
    Action::RequestStop(StopReason::Deadline),
    Action::RequestStop(StopReason::DependencyStopped),
    Action::CompleteStop,
    Action::Fail(FailureKind::Initialization),
    Action::Fail(FailureKind::Operation),
    Action::Fail(FailureKind::Cleanup),
];

fn reach(state: State) -> Lifecycle {
    let mut lifecycle = Lifecycle::new();
    match state {
        State::New => {}
        State::Running => {
            lifecycle.apply(Action::Start).unwrap();
        }
        State::Stopping(reason) => {
            lifecycle.apply(Action::RequestStop(reason)).unwrap();
        }
        State::Stopped(reason) => {
            lifecycle.apply(Action::RequestStop(reason)).unwrap();
            lifecycle.apply(Action::CompleteStop).unwrap();
        }
        State::Failed {
            cause,
            requested_stop,
        } => {
            if let Some(reason) = requested_stop {
                lifecycle.apply(Action::RequestStop(reason)).unwrap();
            }
            lifecycle.apply(Action::Fail(cause)).unwrap();
        }
    }
    assert_eq!(lifecycle.state(), state);
    lifecycle
}

fn states() -> Vec<State> {
    let mut values = vec![State::New, State::Running];
    for reason in REASONS {
        values.push(State::Stopping(reason));
        values.push(State::Stopped(reason));
    }
    for cause in FAILURES {
        values.push(State::Failed {
            cause,
            requested_stop: None,
        });
        for reason in REASONS {
            values.push(State::Failed {
                cause,
                requested_stop: Some(reason),
            });
        }
    }
    values
}

fn row(state: State) -> usize {
    match state {
        State::New => 0,
        State::Running => 1,
        State::Stopping(_) => 2,
        State::Stopped(_) => 3,
        State::Failed { .. } => 4,
    }
}

fn action_column(action: Action) -> usize {
    match action {
        Action::Start => 0,
        Action::RequestStop(_) => 1,
        Action::CompleteStop => 2,
        Action::Fail(_) => 3,
    }
}

#[test]
fn all_reachable_states_and_actions_match_transition_matrix() {
    let changed = Ok(Transition::Changed);
    let unchanged = Ok(Transition::Unchanged);
    let invalid = Err(InvalidTransition);
    // Columns: start, stop request, cleanup completion, failure.
    let matrix = [
        [changed, changed, invalid, changed],
        [invalid, changed, invalid, changed],
        [invalid, unchanged, changed, changed],
        [invalid, unchanged, unchanged, invalid],
        [invalid, invalid, invalid, unchanged],
    ];
    let mut cases = 0;
    for state in states() {
        for action in ACTIONS {
            let mut lifecycle = reach(state);
            let expected = matrix[row(state)][action_column(action)];
            let result = lifecycle.apply(action);
            assert_eq!(result, expected, "{state:?} + {action:?}");
            if result != changed {
                assert_eq!(lifecycle.state(), state);
            } else {
                assert_ne!(lifecycle.state(), state);
                let target = match action {
                    Action::Start => State::Running,
                    Action::RequestStop(reason) => State::Stopping(reason),
                    Action::CompleteStop => match state {
                        State::Stopping(reason) => State::Stopped(reason),
                        _ => unreachable!("matrix permits completion only from stopping"),
                    },
                    Action::Fail(cause) => State::Failed {
                        cause,
                        requested_stop: match state {
                            State::Stopping(reason) => Some(reason),
                            _ => None,
                        },
                    },
                };
                assert_eq!(lifecycle.state(), target);
            }
            cases += 1;
        }
    }
    assert_eq!(cases, 160);
}

#[test]
fn default_is_new_and_not_terminal() {
    assert_eq!(Lifecycle::default(), Lifecycle::new());
    assert_eq!(Lifecycle::new().state(), State::New);
    for state in states() {
        assert_eq!(state.is_terminal(), row(state) >= 3);
    }
}

#[test]
fn cleanup_failure_preserves_first_stop_reason_and_first_failure() {
    let mut lifecycle = Lifecycle::new();
    lifecycle.apply(Action::Start).unwrap();
    lifecycle
        .apply(Action::RequestStop(StopReason::Requested))
        .unwrap();
    assert_eq!(
        lifecycle.apply(Action::RequestStop(StopReason::Deadline)),
        Ok(Transition::Unchanged)
    );
    lifecycle.apply(Action::Fail(FailureKind::Cleanup)).unwrap();
    assert_eq!(
        lifecycle.apply(Action::Fail(FailureKind::Operation)),
        Ok(Transition::Unchanged)
    );
    assert_eq!(
        lifecycle.state(),
        State::Failed {
            cause: FailureKind::Cleanup,
            requested_stop: Some(StopReason::Requested),
        }
    );
    assert_eq!(
        lifecycle.apply(Action::CompleteStop),
        Err(InvalidTransition)
    );
}

#[test]
fn a_prestart_stop_cannot_be_followed_by_start() {
    let mut lifecycle = Lifecycle::new();
    lifecycle
        .apply(Action::RequestStop(StopReason::Requested))
        .unwrap();
    assert_eq!(lifecycle.apply(Action::Start), Err(InvalidTransition));
    lifecycle.apply(Action::CompleteStop).unwrap();
    assert_eq!(lifecycle.state(), State::Stopped(StopReason::Requested));
    assert_eq!(lifecycle.apply(Action::Start), Err(InvalidTransition));
}
