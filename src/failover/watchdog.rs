use crate::config::general::Mode;

/// A sample covers one five-second interval. The caller must report activity
/// for the current connection only. Never replay a stale interval after restart.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Activity {
    pub client_sent: bool,
    pub initiation: bool,
    pub remote_replied: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Hold,
    SwitchProfile(u8),
    RetryPort { reset_family: bool },
    Reconnect,
    Stopped,
}

pub struct Watchdog {
    stages: u8,
    current: u8,
    threshold: u32,
    multiple_ports: bool,
    fallback_ticks: u32,
    active_silence: u32,
    silence: u32,
    hops: u32,
    unanswered: bool,
    stopped: bool,
}

impl Watchdog {
    pub fn new(
        mode: Mode,
        profiles: u8,
        timeout_seconds: u32,
        fallback_seconds: u32,
        multiple_ports: bool,
    ) -> Option<Self> {
        if !(1..=4).contains(&profiles) {
            return None;
        }
        let timeout = if timeout_seconds == 0 {
            180
        } else {
            timeout_seconds
        };
        let fallback = if fallback_seconds == 0 {
            20
        } else {
            fallback_seconds
        };
        Some(Self {
            stages: if mode == Mode::Normal { profiles } else { 1 },
            current: 0,
            threshold: (timeout / 5).max(1),
            multiple_ports,
            fallback_ticks: (fallback / 5).max(1),
            active_silence: 0,
            silence: 0,
            hops: 0,
            unanswered: false,
            stopped: false,
        })
    }

    pub const fn current_profile(&self) -> u8 {
        self.current
    }

    pub fn stop(&mut self) {
        self.stopped = true;
    }

    fn clear_silence(&mut self) {
        self.silence = 0;
        self.unanswered = false;
    }

    /// A DNS handoff starts a new observation history without recording a reply.
    pub(crate) fn reset_remote(&mut self) {
        self.clear_silence();
        self.active_silence = 0;
        self.hops = 0;
    }

    /// Evaluate an interval without committing a proposed profile change.
    /// The caller retains the proposal until a socket/codec handoff succeeds
    /// or a reply cancels it. Existing standalone tick semantics are unchanged.
    pub(crate) fn propose(&mut self, sample: Activity) -> Decision {
        let active = self.current;
        let decision = self.tick(sample);
        self.current = active;
        decision
    }

    pub(crate) fn confirm_profile(&mut self, stage: u8) -> bool {
        if stage >= self.stages || self.stopped {
            return false;
        }
        self.current = stage;
        self.reset_remote();
        true
    }

    /// Switch at most once per sample. A profile switch starts a new silence
    /// interval, so it cannot also trigger a second reconnect on the same tick.
    pub fn tick(&mut self, sample: Activity) -> Decision {
        if self.stopped {
            return Decision::Stopped;
        }
        if sample.remote_replied {
            self.reset_remote();
            return Decision::Hold;
        }
        if self.stages > 1 && (sample.client_sent || sample.initiation) {
            self.active_silence += 1;
            if self.active_silence >= self.fallback_ticks {
                self.current = (self.current + 1) % self.stages;
                self.active_silence = 0;
                self.clear_silence();
                self.hops = 0;
                return Decision::SwitchProfile(self.current);
            }
        }
        self.silence = (self.silence + 1).min(self.threshold);
        self.unanswered |= sample.initiation;
        if !self.unanswered {
            return Decision::Hold;
        }
        if self.multiple_ports && self.silence >= 3 {
            self.clear_silence();
            self.hops += 1;
            let reset_family = self.hops >= self.threshold.div_ceil(3);
            if reset_family {
                self.hops = 0;
            }
            return Decision::RetryPort { reset_family };
        }
        if self.silence >= self.threshold {
            self.clear_silence();
            return Decision::Reconnect;
        }
        Decision::Hold
    }
}

/// A failed or busy lookup is inconclusive. Only a second successful absence
/// can retire the current IP. Any successful hit breaks the sequence.
#[derive(Default)]
pub struct DnsChange {
    missed: bool,
}

impl DnsChange {
    pub fn refresh(&mut self, current_present: Option<bool>) -> bool {
        let Some(present) = current_present else {
            return false;
        };
        let changed = !present && self.missed;
        self.missed = !present && !changed;
        changed
    }
}
