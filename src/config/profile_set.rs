//! An immutable aggregate of checked numeric profiles and completed peer inputs.

use std::fmt;

use super::error::ConfigError;
use super::fallback::FallbackChain;
use super::general::Mode;
use super::input::ConfigInput;
use super::keys::{KeyInputs, PeerFileContents};
use super::profile::ProfileNumbers;
use super::templates::TemplateInputs;
use super::validation::{JunkBudget, ProfileSummary, validate_profiles};

/// Caller-provided limits and file content; no implicit filesystem access.
pub struct ProfileAdmission<'a> {
    pub junk: JunkBudget,
    pub peer_file: Option<PeerFileContents<'a>>,
}

/// Numeric profiles, peer inputs and CPS syntax/size have been checked.
/// Fields are private so checked state cannot be mutated through this interface.
pub struct ProfileSet<'a> {
    keys: KeyInputs<'a>,
    primary: ProfileNumbers,
    fallback: FallbackChain<'a>,
    templates: TemplateInputs<'a>,
    summary: ProfileSummary,
}

impl fmt::Debug for ProfileSet<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProfileSet([redacted])")
    }
}

impl<'a> ProfileSet<'a> {
    pub fn parse(
        input: &ConfigInput<'a>,
        mode: Mode,
        admission: ProfileAdmission<'_>,
    ) -> Result<Self, ConfigError> {
        let mut keys = KeyInputs::parse(input, mode)?;
        keys.complete_peers(admission.peer_file)?;
        let primary = ProfileNumbers::parse(input)?;
        let fallback = FallbackChain::parse(input)?;
        let summary = validate_profiles(
            &primary,
            &fallback,
            keys.header_protection.is_some(),
            admission.junk,
        )?;
        let templates = TemplateInputs::primary(input);
        templates.validate_primary()?;
        fallback.validate_templates()?;
        Ok(Self {
            keys,
            primary,
            fallback,
            templates,
            summary,
        })
    }

    pub const fn keys(&self) -> &KeyInputs<'a> {
        &self.keys
    }

    pub const fn primary(&self) -> &ProfileNumbers {
        &self.primary
    }

    pub const fn fallback(&self) -> &FallbackChain<'a> {
        &self.fallback
    }

    pub const fn templates(&self) -> &TemplateInputs<'a> {
        &self.templates
    }

    pub const fn summary(&self) -> ProfileSummary {
        self.summary
    }
}
