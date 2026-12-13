//! Explicit transactional profile replacement for an admitted normal-mode chain.

use std::mem;
use std::sync::Arc;

use super::{Discarded, FixedAdapter, FixedPair, RemoteEpoch, ReplaceError, StartError, select};
use crate::config::general::Mode;
use crate::config::profile_set::ProfileSet;
use crate::protocol::wire::WireProfile;
use crate::transport::Endpoint;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileSwitchError {
    UnsupportedStage,
    Replace(ReplaceError),
}

impl ProfileSwitchError {
    pub(in crate::runtime) fn into_replace(self) -> ReplaceError {
        match self {
            Self::UnsupportedStage => {
                ReplaceError::Accounting(super::ComponentError::InvalidTransition)
            }
            Self::Replace(error) => error,
        }
    }
}

impl From<ReplaceError> for ProfileSwitchError {
    fn from(error: ReplaceError) -> Self {
        Self::Replace(error)
    }
}

/// Keep only the admitted, inactive codecs. The active codec remains in Live.
/// Allocate this bounded bank only for the explicit multi-profile constructor.
pub(super) struct ProfileBank {
    active: usize,
    count: u8,
    inactive: [Option<WireProfile>; 4],
}

impl ProfileBank {
    fn prepare(profiles: &ProfileSet<'_>) -> Result<Self, StartError> {
        let count = profiles.summary().profile_count;
        if !(2..=4).contains(&count) {
            return Err(StartError::UnsupportedProfile);
        }
        let mut inactive = [None, None, None, None];
        for (index, stage) in profiles.fallback().stages.iter().enumerate() {
            if let Some(stage) = stage {
                if stage.templates.values.iter().any(Option::is_some) {
                    return Err(StartError::UnsupportedProfile);
                }
                inactive[index + 1] = Some(
                    WireProfile::new(profiles, Mode::Normal, index + 1)
                        .map_err(|_| StartError::UnsupportedProfile)?,
                );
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

    pub(super) fn take(&mut self, stage: usize) -> Result<WireProfile, ProfileSwitchError> {
        self.inactive
            .get_mut(stage)
            .and_then(Option::take)
            .ok_or(ProfileSwitchError::UnsupportedStage)
    }

    pub(super) fn commit(&mut self, stage: usize, old: WireProfile) {
        self.inactive[self.active] = Some(old);
        self.active = stage;
    }
}

impl FixedAdapter {
    /// Explicit opt-in; the old single-profile bind contract is unchanged.
    /// Pre-admit every codec before acquiring sockets. Junk and CPS preludes,
    /// reverse/server fallback and missing public inputs are not supported.
    pub fn bind_fallback(pair: FixedPair, profiles: &ProfileSet<'_>) -> Result<Self, StartError> {
        let primary = select(profiles, Mode::Normal)?;
        let bank = ProfileBank::prepare(profiles)?;
        Self::bind_selected(pair, primary, Mode::Normal, Some(Box::new(bank)))
    }

    pub fn active_profile(&self) -> Option<usize> {
        let live = self.live.as_ref()?;
        Some(live.alternatives.as_ref().map_or(0, |bank| bank.active))
    }

    pub(in crate::runtime) fn profile_count(&self) -> Option<u8> {
        let live = self.live.as_ref()?;
        Some(live.alternatives.as_ref().map_or(1, |bank| bank.count))
    }

    /// The caller authorizes the target and endpoint independently. Opening
    /// the replacement socket must succeed before publishing the new codec.
    /// A bind error or busy spare reservation preserves both old directions.
    /// Success clears queued converted frames and invalidates the old epoch.
    /// The listener and its native receive queue stay open. Socket creation
    /// does not prove that the remote supports the selected profile.
    pub fn switch_profile(
        &mut self,
        observed: &RemoteEpoch,
        stage: usize,
        next: Endpoint,
    ) -> Result<Discarded, ProfileSwitchError> {
        self.check_remote(observed)?;
        let live = self.live.as_mut().ok_or(ReplaceError::Stopped)?;
        let bank = live
            .alternatives
            .as_mut()
            .ok_or(ProfileSwitchError::UnsupportedStage)?;
        let candidate = bank.take(stage)?;
        if let Err(error) = self.sockets.reserve(1) {
            bank.inactive[stage] = Some(candidate);
            return Err(ReplaceError::Accounting(error).into());
        }
        let result = live.udp.replace_remote(next);
        if result.is_err() {
            bank.inactive[stage] = Some(candidate);
        } else {
            let previous = mem::replace(&mut live.profile, candidate);
            bank.commit(stage, previous);
            live.remote = RemoteEpoch(Arc::new(()));
        }
        self.sockets.release(1).map_err(ReplaceError::Accounting)?;
        let (outbound, inbound) = result.map_err(|e| ReplaceError::Transport(e.kind()))?;
        Ok(Discarded { outbound, inbound })
    }
}
