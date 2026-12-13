//! Recognize legacy parameters that the native WireGuard adapter cannot enforce.

use super::input::ConfigInput;
use super::number::range;

pub const ACCEPTED_NOT_EMULATED: [&str; 5] = [
    "AWG_REKEY_AFTER",
    "AWG_REKEY_TIMEOUT",
    "AWG_KEEPALIVE_TIMEOUT",
    "AWG_MAX_HANDSHAKE_ATTEMPTS",
    "AWG_CONTENT_PADDING",
];

/// Presence only, not configuration values. These do not modify WireGuard behavior.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompatibilityInputs {
    pub not_emulated: [bool; 5],
    pub reject_after_present: bool,
    pub reject_after_invalid: bool,
    pub reject_after_below_reference_warning: bool,
}

impl CompatibilityInputs {
    pub fn parse(input: &ConfigInput<'_>) -> Self {
        let reject_after = input.optional("AWG_REJECT_AFTER");
        let parsed = reject_after.and_then(|value| range("AWG_REJECT_AFTER", value).ok());
        Self {
            not_emulated: ACCEPTED_NOT_EMULATED.map(|field| input.optional(field).is_some()),
            reject_after_present: reject_after.is_some(),
            reject_after_invalid: reject_after.is_some() && parsed.is_none(),
            reject_after_below_reference_warning: parsed.is_some_and(|range| range.low < 150),
        }
    }
}
