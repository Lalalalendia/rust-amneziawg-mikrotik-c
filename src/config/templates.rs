//! Capture template inputs without interpreting the CPS grammar.

use std::fmt;

use super::input::ConfigInput;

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
        Self::from_fields(input, ["AWG_I1", "AWG_I2", "AWG_I3", "AWG_I4", "AWG_I5"])
    }

    pub(super) fn from_fields(input: &ConfigInput<'a>, fields: [&str; 5]) -> Self {
        Self {
            values: fields.map(|field| input.optional(field)),
        }
    }
}
