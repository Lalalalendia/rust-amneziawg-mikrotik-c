use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use awg_proxy_rust::metrics::accounting::{ResourceUsage, UsageError};

#[test]
fn successful_scope_restores_existing_balance_and_retains_peak() {
    let mut usage = ResourceUsage::new(10);
    usage.reserve(3).unwrap();
    let result = usage
        .with_temporary_reservation(5, |active| {
            assert_eq!(active.current(), 8);
            assert_eq!(active.remaining(), 2);
            active.current()
        })
        .unwrap();
    assert_eq!(result, 8);
    assert_eq!(usage.current(), 3);
    assert_eq!(usage.peak(), 8);
    assert_eq!(usage.remaining(), 7);
}

#[test]
fn returned_error_restores_the_balance() {
    let mut usage = ResourceUsage::new(5);
    usage.reserve(1).unwrap();
    let result = usage.with_temporary_reservation(4, |active| {
        assert_eq!(active.current(), 5);
        Err::<(), _>("synthetic failure")
    });
    assert_eq!(result, Ok(Err("synthetic failure")));
    assert_eq!(usage.current(), 1);
    assert_eq!(usage.peak(), 5);
}

#[test]
fn rejection_does_not_execute_callback_or_change_accounting() {
    let called = Cell::new(false);
    let mut usage = ResourceUsage::new(u64::MAX);
    usage.reserve(u64::MAX).unwrap();
    let before = usage.clone();
    assert_eq!(
        usage.with_temporary_reservation(1, |_| called.set(true)),
        Err(UsageError::LimitExceeded)
    );
    assert!(!called.get());
    assert_eq!(usage, before);
}

struct DropProbe<'a>(&'a Cell<u32>);

impl Drop for DropProbe<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn unwinding_drops_owned_local_value_and_restores_balance() {
    let dropped = Cell::new(0);
    let mut usage = ResourceUsage::new(6);
    usage.reserve(2).unwrap();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _: Result<(), UsageError> = usage.with_temporary_reservation(4, |active| {
            let _local = DropProbe(&dropped);
            assert_eq!(active.current(), 6);
            panic!("synthetic unwind");
        });
    }));
    assert!(result.is_err());
    assert_eq!(dropped.get(), 1);
    assert_eq!(usage.current(), 2);
    assert_eq!(usage.peak(), 6);
    assert_eq!(usage.with_temporary_reservation(4, |_| 42), Ok(42));
    assert_eq!(usage.current(), 2);
}

#[test]
fn scope_boundary_cases_match_independent_integer_model() {
    let mut cases = 0;
    for limit in 0..=8 {
        for initial in 0..=limit {
            for temporary in 0..=9 {
                let mut usage = ResourceUsage::new(limit);
                usage.reserve(initial).unwrap();
                let called = Cell::new(false);
                let result = usage.with_temporary_reservation(temporary, |active| {
                    called.set(true);
                    assert_eq!(active.current(), initial + temporary);
                    assert_eq!(active.remaining(), limit - initial - temporary);
                });
                if initial + temporary <= limit {
                    assert!(result.is_ok());
                    assert!(called.get());
                    assert_eq!(usage.peak(), initial + temporary);
                } else {
                    assert_eq!(result, Err(UsageError::LimitExceeded));
                    assert!(!called.get());
                    assert_eq!(usage.peak(), initial);
                }
                assert_eq!(usage.current(), initial);
                assert_eq!(usage.remaining(), limit - initial);
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 450);
}
