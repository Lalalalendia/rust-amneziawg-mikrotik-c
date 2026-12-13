//! Capture template inputs without interpreting the CPS grammar.

use std::fmt;

use super::cps::validate_template;
use super::error::ConfigError;
use super::input::ConfigInput;

const PRIMARY_FIELDS: [&str; 5] = ["AWG_I1", "AWG_I2", "AWG_I3", "AWG_I4", "AWG_I5"];

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct TemplateInputs<'a> {
    pub values: [Option<&'a str>; 5],
}

impl fmt::Debug for TemplateInputs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TemplateInputs([redacted])")
    }
}

impl<'a> TemplateInputs<'a> {
    pub fn primary(input: &ConfigInput<'a>) -> Self {
        Self::from_fields(input, PRIMARY_FIELDS)
    }

    pub(super) fn validate_primary(&self) -> Result<(), ConfigError> {
        self.validate_fields(PRIMARY_FIELDS)
    }

    pub(super) fn validate_fields(&self, fields: [&'static str; 5]) -> Result<(), ConfigError> {
        for (field, value) in fields.into_iter().zip(self.values) {
            if let Some(value) = value {
                validate_template(field, value)?;
            }
        }
        Ok(())
    }

    pub(super) fn from_fields(input: &ConfigInput<'a>, fields: [&str; 5]) -> Self {
        Self {
            values: fields.map(|field| input.optional(field)),
        }
    }
}
