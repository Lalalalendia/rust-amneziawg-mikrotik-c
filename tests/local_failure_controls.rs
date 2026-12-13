//! Offline failure-injection tests for generic accounting and diagnostics.

use std::cell::Cell;
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

use awg_proxy_rust::metrics::accounting::{ResourceUsage, UsageError};
use awg_proxy_rust::metrics::diagnostics::{Event, Severity, emit};

fn check_usage(usage: &ResourceUsage, current: u64, peak: u64, limit: u64) {
    assert_eq!(usage.current(), current);
    assert_eq!(usage.peak(), peak);
    assert_eq!(usage.limit(), limit);
    assert_eq!(usage.remaining(), limit - current);
}

fn check_reservation(usage: &mut ResourceUsage, amount: u64, current: &mut u64, peak: &mut u64) {
    let result = usage.reserve(amount);
    if amount <= usage.limit() - *current {
        *current += amount;
        *peak = (*peak).max(*current);
        assert_eq!(result, Ok(()));
    } else {
        assert_eq!(result, Err(UsageError::LimitExceeded));
    }
}

fn check_release(usage: &mut ResourceUsage, amount: u64, current: &mut u64) {
    let result = usage.release(amount);
    if amount <= *current {
        *current -= amount;
        assert_eq!(result, Ok(()));
    } else {
        assert_eq!(result, Err(UsageError::ReleaseExceedsUsage));
    }
}

fn check_scope(
    usage: &mut ResourceUsage,
    amount: u64,
    current: u64,
    peak: &mut u64,
    fail: bool,
) {
    let called = Cell::new(false);
    let result = usage.with_temporary_reservation(amount, |active| {
        called.set(true);
        assert_eq!(active.current(), current + amount);
        if fail { Err(()) } else { Ok(()) }
    });
    if amount <= usage.limit() - current {
        *peak = (*peak).max(current + amount);
        assert!(called.get());
        assert_eq!(result, Ok(if fail { Err(()) } else { Ok(()) }));
    } else {
        assert!(!called.get());
        assert_eq!(result, Err(UsageError::LimitExceeded));
    }
}

#[test]
fn mixed_success_and_failure_sequences_match_independent_ledger() {
    let mut cases = 0;
    for limit in 0..=15 {
        let mut usage = ResourceUsage::new(limit);
        let mut current = 0;
        let mut peak = 0;
        let mut seed: u64 = limit + 1;
        for _ in 0..256 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let amount = (seed >> 32) % 19;
            match (seed >> 40) % 4 {
                0 => check_reservation(&mut usage, amount, &mut current, &mut peak),
                1 => check_release(&mut usage, amount, &mut current),
                2 => check_scope(&mut usage, amount, current, &mut peak, false),
                _ => check_scope(&mut usage, amount, current, &mut peak, true),
            }
            check_usage(&usage, current, peak, limit);
            cases += 1;
        }
    }
    assert_eq!(cases, 4096);
}

#[test]
fn repeated_unwind_does_not_accumulate_logical_reservations() {
    let mut usage = ResourceUsage::new(32);
    usage.reserve(1).unwrap();
    for amount in 0..=31 {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let _: Result<(), UsageError> = usage.with_temporary_reservation(amount, |active| {
                assert_eq!(active.current(), amount + 1);
                panic!("synthetic local failure");
            });
        }));
        assert!(outcome.is_err());
        check_usage(&usage, 1, amount + 1, 32);
        assert_eq!(usage.with_temporary_reservation(0, |_| 1), Ok(1));
    }
    usage.release(1).unwrap();
    check_usage(&usage, 0, 32, 32);
}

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

struct CutoffWriter {
    bytes: Vec<u8>,
    cutoff: usize,
    failure: Option<io::ErrorKind>,
}

impl Write for CutoffWriter {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        let remaining = self.cutoff - self.bytes.len();
        if remaining == 0 {
            return match self.failure {
                Some(kind) => Err(kind.into()),
                None => Ok(0),
            };
        }
        let count = input.len().min(remaining).min(3);
        self.bytes.extend_from_slice(&input[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("unexpected flush"))
    }
}

#[test]
fn diagnostic_failures_at_every_byte_boundary_preserve_exact_prefix() {
    let failures = [
        Some(io::ErrorKind::BrokenPipe),
        Some(io::ErrorKind::PermissionDenied),
        None,
    ];
    let mut cases = 0;
    for event in EVENTS {
        let mut expected = Vec::new();
        assert!(emit(&mut expected, Some(Severity::Debug), event).unwrap());
        for cutoff in 0..=expected.len() {
            for failure in failures {
                let mut writer = CutoffWriter {
                    bytes: Vec::new(),
                    cutoff,
                    failure,
                };
                let result = emit(&mut writer, Some(Severity::Debug), event);
                if cutoff == expected.len() {
                    assert!(result.unwrap());
                } else {
                    assert_eq!(
                        result.unwrap_err().kind(),
                        failure.unwrap_or(io::ErrorKind::WriteZero)
                    );
                }
                assert_eq!(writer.bytes, expected[..cutoff]);
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 654);
}
