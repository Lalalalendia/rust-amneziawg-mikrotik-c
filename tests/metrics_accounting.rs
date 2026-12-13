use awg_proxy_rust::metrics::accounting::{CounterValue, EventCounts, ResourceUsage, UsageError};
use awg_proxy_rust::metrics::diagnostics::Event;

const EVENTS: [Event; 8] = [
    Event::RuntimeUnavailable,
    Event::ConfigurationRejected,
    Event::ResourceLimit,
    Event::IoFailure,
    Event::ShutdownStarted,
    Event::ShutdownCompleted,
    Event::StorageReset,
    Event::ComponentFailed,
];

#[test]
fn every_event_has_an_independent_counter() {
    for selected in EVENTS {
        let mut counts = EventCounts::default();
        counts.record(selected);
        counts.add(selected, 2);
        for event in EVENTS {
            assert_eq!(
                counts.get(event).value,
                if event == selected { 3 } else { 0 }
            );
            assert!(!counts.get(event).overflowed);
        }
    }
}

#[test]
fn exact_maximum_is_distinguished_from_overflow() {
    let mut counts = EventCounts::default();
    let event = Event::ResourceLimit;
    counts.add(event, u64::MAX);
    assert_eq!(
        counts.get(event),
        CounterValue {
            value: u64::MAX,
            overflowed: false,
        }
    );
    counts.record(event);
    assert_eq!(
        counts.get(event),
        CounterValue {
            value: u64::MAX,
            overflowed: true,
        }
    );
    counts.add(event, 0);
    counts.add(event, u64::MAX);
    assert_eq!(counts.get(event).value, u64::MAX);
    assert!(counts.get(event).overflowed);
    assert_eq!(counts.get(Event::IoFailure), CounterValue::default());
}

#[test]
fn snapshots_are_independent_values() {
    let mut counts = EventCounts::default();
    counts.record(Event::IoFailure);
    let before = counts.clone();
    counts.record(Event::IoFailure);
    assert_eq!(before.get(Event::IoFailure).value, 1);
    assert_eq!(counts.get(Event::IoFailure).value, 2);
}

#[test]
fn resource_limit_and_historical_peak_are_separate() {
    let mut usage = ResourceUsage::new(12);
    usage.reserve(8).unwrap();
    usage.release(5).unwrap();
    usage.reserve(7).unwrap();
    assert_eq!(usage.current(), 10);
    assert_eq!(usage.peak(), 10);
    assert_eq!(usage.remaining(), 2);
    usage.release(10).unwrap();
    assert_eq!(usage.current(), 0);
    assert_eq!(usage.peak(), 10);
    assert_eq!(usage.remaining(), usage.limit());
}

#[test]
fn reservation_overflow_and_excess_release_are_atomic() {
    let mut usage = ResourceUsage::new(u64::MAX);
    usage.reserve(u64::MAX).unwrap();
    let full = usage.clone();
    assert_eq!(usage.reserve(1), Err(UsageError::LimitExceeded));
    assert_eq!(usage, full);
    usage.release(u64::MAX - 1).unwrap();
    let partial = usage.clone();
    assert_eq!(usage.release(2), Err(UsageError::ReleaseExceedsUsage));
    assert_eq!(usage, partial);
    usage.reserve(u64::MAX - 1).unwrap();
    assert_eq!(usage, full);
}

#[test]
fn zero_limit_and_zero_units_are_explicit() {
    let mut usage = ResourceUsage::new(0);
    let initial = usage.clone();
    assert_eq!(usage.reserve(0), Ok(()));
    assert_eq!(usage.release(0), Ok(()));
    assert_eq!(usage.reserve(1), Err(UsageError::LimitExceeded));
    assert_eq!(usage.release(1), Err(UsageError::ReleaseExceedsUsage));
    assert_eq!(usage, initial);
}

#[test]
fn every_small_reservation_and_release_matches_integer_model() {
    let mut cases = 0;
    for limit in 0..=8 {
        for initial in 0..=limit {
            for amount in 0..=9 {
                let mut usage = ResourceUsage::new(limit);
                usage.reserve(initial).unwrap();
                let before = usage.clone();
                let result = usage.reserve(amount);
                if initial + amount <= limit {
                    assert_eq!(result, Ok(()));
                    assert_eq!(usage.current(), initial + amount);
                    assert_eq!(usage.peak(), initial + amount);
                } else {
                    assert_eq!(result, Err(UsageError::LimitExceeded));
                    assert_eq!(usage, before);
                }
                assert_eq!(usage.remaining() + usage.current(), limit);
                cases += 1;

                let mut usage = before.clone();
                let result = usage.release(amount);
                if amount <= initial {
                    assert_eq!(result, Ok(()));
                    assert_eq!(usage.current(), initial - amount);
                    assert_eq!(usage.peak(), initial);
                } else {
                    assert_eq!(result, Err(UsageError::ReleaseExceedsUsage));
                    assert_eq!(usage, before);
                }
                assert_eq!(usage.remaining() + usage.current(), limit);
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 900);
}
