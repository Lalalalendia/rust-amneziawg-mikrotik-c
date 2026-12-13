//! Typed recovery requests; this module does not run network recovery.

use super::error::{ConfigError, ErrorKind};
use super::input::ConfigInput;
use super::number::{NumberRange, boolean, unsigned};
use super::performance::HardwareFacts;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SoftRotation {
    Auto,
    Enabled,
    Disabled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryConfig {
    pub rotation_seconds: Option<NumberRange>,
    pub rotation_mebibytes: Option<NumberRange>,
    pub soft_rotation: SoftRotation,
    pub fallback_after_seconds: i32,
}

#[derive(Clone, Copy)]
enum Units {
    Seconds,
    Mebibytes,
}

fn multiplier(units: Units, suffix: &str) -> Option<u32> {
    match (units, suffix) {
        (_, "") | (Units::Seconds, "s") => Some(1),
        (Units::Seconds, "m") => Some(60),
        (Units::Seconds, "h") => Some(3600),
        (Units::Mebibytes, suffix) => match suffix.to_ascii_lowercase().as_str() {
            "m" | "mb" | "b" => Some(1),
            "g" | "gb" => Some(1024),
            _ => None,
        },
        _ => None,
    }
}

fn span_value(field: &'static str, value: &str, units: Units) -> Result<u32, ConfigError> {
    let end = value
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(value.len());
    let (digits, suffix) = value.split_at(end);
    let number = unsigned(field, digits)?;
    let factor = multiplier(units, suffix).ok_or(ConfigError::new(field, ErrorKind::Invalid))?;
    number
        .checked_mul(factor)
        .filter(|number| *number > 0)
        .ok_or(ConfigError::new(field, ErrorKind::OutOfRange))
}

fn span(
    field: &'static str,
    value: &str,
    units: Units,
) -> Result<Option<NumberRange>, ConfigError> {
    if matches!(value, "0" | "off") {
        return Ok(None);
    }
    let (low, high) = value.split_once('-').unwrap_or((value, value));
    let low = span_value(field, low, units)?;
    let high = span_value(field, high, units)?;
    if high < low {
        return Err(ConfigError::new(field, ErrorKind::OutOfRange));
    }
    Ok(Some(NumberRange { low, high }))
}

fn soft(input: &ConfigInput<'_>) -> Result<SoftRotation, ConfigError> {
    let field = "AWG_PORT_ROTATE_SOFT";
    match input.optional(field) {
        None | Some("auto") => Ok(SoftRotation::Auto),
        Some(value) => boolean(field, value).map(|enabled| {
            if enabled {
                SoftRotation::Enabled
            } else {
                SoftRotation::Disabled
            }
        }),
    }
}

impl RecoveryConfig {
    pub fn parse(input: &ConfigInput<'_>) -> Result<Self, ConfigError> {
        Ok(Self {
            rotation_seconds: span(
                "AWG_PORT_ROTATE",
                input.optional("AWG_PORT_ROTATE").unwrap_or("30m-2h"),
                Units::Seconds,
            )?,
            rotation_mebibytes: span(
                "AWG_PORT_ROTATE_MB",
                input.optional("AWG_PORT_ROTATE_MB").unwrap_or("off"),
                Units::Mebibytes,
            )?,
            soft_rotation: soft(input)?,
            fallback_after_seconds: input.integer("AWG_FB_AFTER", 20)?.max(5),
        })
    }

    pub const fn soft_rotation_default(self, hardware: HardwareFacts) -> bool {
        match self.soft_rotation {
            SoftRotation::Auto => hardware.strong(),
            SoftRotation::Enabled => true,
            SoftRotation::Disabled => false,
        }
    }
}
