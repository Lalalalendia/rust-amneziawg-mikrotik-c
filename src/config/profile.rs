use super::error::ConfigError;
use super::input::ConfigInput;
use super::number::{NumberRange, range, signed};

/// Raw numeric profile, not a validated or operational protocol configuration.
/// Cross-field validation, key material and CPS are subsequent packages.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileNumbers {
    pub junk_count: i32,
    pub junk_min: i32,
    pub junk_max: i32,
    pub padding: [i32; 4],
    pub headers: [NumberRange; 4],
    pub random_trailers: bool,
    pub disable_cookies: bool,
}

fn required_integer(input: &ConfigInput<'_>, field: &'static str) -> Result<i32, ConfigError> {
    signed(field, input.required(field)?)
}

fn required_range(
    input: &ConfigInput<'_>,
    field: &'static str,
) -> Result<NumberRange, ConfigError> {
    range(field, input.required(field)?)
}

impl ProfileNumbers {
    pub fn parse(input: &ConfigInput<'_>) -> Result<Self, ConfigError> {
        Ok(Self {
            junk_count: required_integer(input, "AWG_JC")?,
            junk_min: required_integer(input, "AWG_JMIN")?,
            junk_max: required_integer(input, "AWG_JMAX")?,
            padding: [
                required_integer(input, "AWG_S1")?,
                required_integer(input, "AWG_S2")?,
                input.integer("AWG_S3", 0)?,
                input.integer("AWG_S4", 0)?,
            ],
            headers: [
                required_range(input, "AWG_H1")?,
                required_range(input, "AWG_H2")?,
                required_range(input, "AWG_H3")?,
                required_range(input, "AWG_H4")?,
            ],
            random_trailers: input.flag("AWG_RANDOM_TRAILERS", false)?,
            disable_cookies: input.flag("AWG_DISABLE_COOKIES", false)?,
        })
    }
}
