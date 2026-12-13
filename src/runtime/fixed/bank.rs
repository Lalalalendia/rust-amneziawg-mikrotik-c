//! Bounded storage for independently admitted inactive codecs.

use crate::config::general::Mode;
use crate::config::profile_set::ProfileSet;
use crate::protocol::wire::{FrameError, WireProfile};

/// Keep only the admitted, inactive codecs. The active codec remains in Live.
/// Allocate this bounded bank only for the explicit multi-profile constructor.
pub(super) struct ProfileBank {
    pub(super) active: usize,
    pub(super) count: u8,
    pub(super) inactive: [Option<WireProfile>; 4],
}

impl ProfileBank {
    pub(super) fn prepare(profiles: &ProfileSet<'_>) -> Result<Self, FrameError> {
        let count = profiles.summary().profile_count;
        if !(2..=4).contains(&count) {
            return Err(FrameError::Profile);
        }
        let mut inactive = [None, None, None, None];
        for (index, stage) in profiles.fallback().stages.iter().enumerate() {
            if let Some(stage) = stage {
                if stage.templates.values.iter().any(Option::is_some) {
                    return Err(FrameError::Profile);
                }
                inactive[index + 1] = Some(WireProfile::new(profiles, Mode::Normal, index + 1)?);
            }
        }
        Ok(Self {
            active: 0,
            count,
            inactive,
        })
    }

    pub(super) fn candidate(&self, stage: usize) -> Option<&WireProfile> {
        self.inactive.get(stage)?.as_ref()
    }

    pub(super) fn take(&mut self, stage: usize) -> Option<WireProfile> {
        self.inactive.get_mut(stage).and_then(Option::take)
    }

    pub(super) fn commit(&mut self, stage: usize, old: WireProfile) {
        self.inactive[self.active] = Some(old);
        self.active = stage;
    }
}
