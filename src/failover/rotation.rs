//! Five-second tick schedule. The caller observes one monotonic 32-bit clock
//! with intervals smaller than half its range, including across wraparound.

use crate::config::number::NumberRange;
use crate::config::recovery::RecoveryConfig;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Traffic {
    User,
    Initiation,
    Keepalive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Waiting,
    Due,
    Forced,
}

pub struct Schedule {
    deadline: Option<u32>,
    volume: Option<u64>,
    transferred: u64,
    retry: Option<u32>,
    due_since: Option<u32>,
    quiet: u32,
    force: u32,
    backoff: u32,
}

fn elapsed(now: u32, deadline: u32) -> bool {
    now.wrapping_sub(deadline) < (1 << 31)
}

fn draw(range: NumberRange, random: u64) -> Option<u32> {
    if range.low == 0 || range.high < range.low {
        return None;
    }
    let width = u64::from(range.high - range.low) + 1;
    range.low.checked_add(u32::try_from(random % width).ok()?)
}

impl Schedule {
    /// Construct a fresh schedule after startup or a confirmed port change.
    pub fn new(config: &RecoveryConfig, now: u32, mut random: impl FnMut() -> u64) -> Option<Self> {
        let mut quiet = 6;
        let mut force = 180;
        let mut backoff = 60;
        let deadline = if let Some(seconds) = config.rotation_seconds {
            if seconds.low == 0 || seconds.high < seconds.low {
                return None;
            }
            let ticks = NumberRange {
                low: seconds.low.div_ceil(5),
                high: seconds.high.div_ceil(5),
            };
            quiet = quiet.min(ticks.low);
            force = force.min(ticks.low);
            backoff = backoff.min(ticks.low);
            Some(now.wrapping_add(draw(ticks, random())?))
        } else {
            None
        };
        let volume = if let Some(mib) = config.rotation_mebibytes {
            Some(u64::from(draw(mib, random())?) << 20)
        } else {
            None
        };
        Some(Self {
            deadline,
            volume,
            transferred: 0,
            retry: None,
            due_since: None,
            quiet,
            force,
            backoff,
        })
    }

    /// Fold in byte deltas once, not cumulative counters.
    pub fn update(&mut self, now: u32, bytes: u64, soft: bool) -> Status {
        self.transferred = self.transferred.saturating_add(bytes);
        if self.retry.is_some_and(|t| !elapsed(now, t)) {
            return Status::Waiting;
        }
        self.retry = None;
        if self.deadline.is_some_and(|t| elapsed(now, t)) {
            self.due_since.get_or_insert(now);
            self.deadline = None;
        }
        if self.volume.is_some_and(|limit| self.transferred >= limit) {
            self.due_since.get_or_insert(now);
        }
        match self.due_since {
            None => Status::Waiting,
            Some(start) if soft && now.wrapping_sub(start) >= self.force => Status::Forced,
            Some(_) => Status::Due,
        }
    }

    /// Preserve a reached timer or volume threshold across a failed probe.
    pub fn failed(&mut self, now: u32) {
        if self.due_since.take().is_some() {
            let retry = now.wrapping_add(self.backoff);
            self.retry = Some(retry);
            self.deadline = Some(retry);
        }
    }

    /// A quiet window alone is insufficient. A keepalive asks for no answer.
    pub fn window(&self, now: u32, last_busy: u32, last_client: u32, traffic: Traffic) -> bool {
        if now.wrapping_sub(last_busy) <= self.quiet {
            return false;
        }
        match traffic {
            Traffic::User => true,
            Traffic::Initiation => now.wrapping_sub(last_client) <= 6,
            Traffic::Keepalive => false,
        }
    }
}
