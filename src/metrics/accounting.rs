//! Local, fixed-size accounting without dynamic labels or shared global state.
//! This is an accounting model, not an allocator or synchronization primitive.

use std::fmt;

use super::diagnostics::Event;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CounterValue {
    pub value: u64,
    pub overflowed: bool,
}

/// Owned counters for the closed set of diagnostic event kinds. Counting is
/// independent of log filtering and writer success. The caller records events.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EventCounts {
    counts: [CounterValue; Event::COUNT],
}

impl EventCounts {
    pub fn record(&mut self, event: Event) {
        self.add(event, 1);
    }

    /// Saturate on overflow instead of silently wrapping. The overflow flag
    /// stays set even when a later addition is zero.
    pub fn add(&mut self, event: Event, amount: u64) {
        let count = &mut self.counts[event.slot()];
        match count.value.checked_add(amount) {
            Some(value) => count.value = value,
            None => {
                count.value = u64::MAX;
                count.overflowed = true;
            }
        }
    }

    pub const fn get(&self, event: Event) -> CounterValue {
        self.counts[event.slot()]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageError {
    LimitExceeded,
    ReleaseExceedsUsage,
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LimitExceeded => "resource accounting limit exceeded",
            Self::ReleaseExceedsUsage => "release exceeds recorded usage",
        })
    }
}

impl std::error::Error for UsageError {}

/// Account for a caller-defined resource unit with a fixed limit.
/// A successful reservation changes only this ledger, not real resources.
/// The owner must reconcile failed external operations separately.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceUsage {
    limit: u64,
    current: u64,
    peak: u64,
}

impl ResourceUsage {
    pub const fn new(limit: u64) -> Self {
        Self {
            limit,
            current: 0,
            peak: 0,
        }
    }

    pub const fn limit(&self) -> u64 {
        self.limit
    }

    pub const fn current(&self) -> u64 {
        self.current
    }

    pub const fn peak(&self) -> u64 {
        self.peak
    }

    pub const fn remaining(&self) -> u64 {
        self.limit - self.current
    }

    /// Reject overflow or an excessive reservation before changing any field.
    pub fn reserve(&mut self, units: u64) -> Result<(), UsageError> {
        let next = self
            .current
            .checked_add(units)
            .filter(|value| *value <= self.limit)
            .ok_or(UsageError::LimitExceeded)?;
        self.current = next;
        self.peak = self.peak.max(next);
        Ok(())
    }

    /// Temporarily reserve logical units for one synchronous operation.
    ///
    /// The operation may inspect but cannot mutate this ledger. The balance
    /// is restored on return (including a returned error) or during panic
    /// unwinding. The historical peak is retained. The operation must not
    /// return or otherwise retain a resource charged to this temporary scope.
    ///
    /// This does not acquire or release external resources, nor recover from
    /// process abort. Only the logical reservation is automatically restored.
    pub fn with_temporary_reservation<T>(
        &mut self,
        units: u64,
        operation: impl FnOnce(&Self) -> T,
    ) -> Result<T, UsageError> {
        let prior = self.current;
        self.reserve(units)?;
        let scope = TemporaryReservation { usage: self, prior };
        Ok(operation(&*scope.usage))
    }

    /// Release recorded units without reducing the historical peak.
    pub fn release(&mut self, units: u64) -> Result<(), UsageError> {
        let next = self
            .current
            .checked_sub(units)
            .ok_or(UsageError::ReleaseExceedsUsage)?;
        self.current = next;
        Ok(())
    }
}

/// Private and never exposed to the callback. Its exclusive borrow prevents
/// changes to the balance other than this reservation for the entire scope.
struct TemporaryReservation<'a> {
    usage: &'a mut ResourceUsage,
    prior: u64,
}

impl Drop for TemporaryReservation<'_> {
    fn drop(&mut self) {
        self.usage.current = self.prior;
    }
}
