//! Explicit transactional profile replacement for an admitted normal-mode chain.

use std::mem;
use std::sync::Arc;

use super::bank::ProfileBank;
use super::{Discarded, FixedAdapter, FixedPair, RemoteEpoch, ReplaceError, StartError, select};
use crate::config::general::Mode;
use crate::config::profile_set::ProfileSet;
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

impl FixedAdapter {
    /// Explicit opt-in; the old single-profile bind contract is unchanged.
    /// Pre-admit every codec before acquiring sockets. Junk and CPS preludes,
    /// reverse/server fallback and missing public inputs are not supported.
    pub fn bind_fallback(pair: FixedPair, profiles: &ProfileSet<'_>) -> Result<Self, StartError> {
        let primary = select(profiles, Mode::Normal)?;
        let bank = ProfileBank::prepare(profiles).map_err(|_| StartError::UnsupportedProfile)?;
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
        let candidate = bank
            .take(stage)
            .ok_or(ProfileSwitchError::UnsupportedStage)?;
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
