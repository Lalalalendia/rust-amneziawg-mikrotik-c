//! Bounded fallback profile requests. Validation against key material is M02C.

use super::error::{ConfigError, ErrorKind};
use super::input::ConfigInput;
use super::number::{NumberRange, range, signed};
use super::templates::TemplateInputs;

#[derive(Clone, Copy)]
pub(super) struct StageFields {
    pub(super) headers: [&'static str; 4],
    pub(super) padding: [&'static str; 4],
    pub(super) header_protection: &'static str,
    trailers: &'static str,
    templates: [&'static str; 5],
}

pub(super) const FIELDS: [StageFields; 3] = [
    StageFields {
        headers: ["AWG_FB_H1", "AWG_FB_H2", "AWG_FB_H3", "AWG_FB_H4"],
        padding: ["AWG_FB_S1", "AWG_FB_S2", "AWG_FB_S3", "AWG_FB_S4"],
        header_protection: "AWG_FB_HP",
        trailers: "AWG_FB_RANDOM_TRAILERS",
        templates: [
            "AWG_FB_I1",
            "AWG_FB_I2",
            "AWG_FB_I3",
            "AWG_FB_I4",
            "AWG_FB_I5",
        ],
    },
    StageFields {
        headers: ["AWG_FB2_H1", "AWG_FB2_H2", "AWG_FB2_H3", "AWG_FB2_H4"],
        padding: ["AWG_FB2_S1", "AWG_FB2_S2", "AWG_FB2_S3", "AWG_FB2_S4"],
        header_protection: "AWG_FB2_HP",
        trailers: "AWG_FB2_RANDOM_TRAILERS",
        templates: [
            "AWG_FB2_I1",
            "AWG_FB2_I2",
            "AWG_FB2_I3",
            "AWG_FB2_I4",
            "AWG_FB2_I5",
        ],
    },
    StageFields {
        headers: ["AWG_FB3_H1", "AWG_FB3_H2", "AWG_FB3_H3", "AWG_FB3_H4"],
        padding: ["AWG_FB3_S1", "AWG_FB3_S2", "AWG_FB3_S3", "AWG_FB3_S4"],
        header_protection: "AWG_FB3_HP",
        trailers: "AWG_FB3_RANDOM_TRAILERS",
        templates: [
            "AWG_FB3_I1",
            "AWG_FB3_I2",
            "AWG_FB3_I3",
            "AWG_FB3_I4",
            "AWG_FB3_I5",
        ],
    },
];

#[derive(Debug, Eq, PartialEq)]
pub struct FallbackProfile<'a> {
    pub padding: [i32; 4],
    pub headers: [NumberRange; 4],
    pub header_protection_requested: bool,
    pub random_trailers: bool,
    pub templates: TemplateInputs<'a>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct FallbackChain<'a> {
    pub stages: [Option<FallbackProfile<'a>>; 3],
}

impl StageFields {
    fn any_present(self, input: &ConfigInput<'_>) -> bool {
        self.headers
            .into_iter()
            .chain(self.padding)
            .chain([self.header_protection, self.trailers])
            .chain(self.templates)
            .any(|field| input.optional(field).is_some())
    }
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

impl<'a> FallbackProfile<'a> {
    fn parse(input: &ConfigInput<'a>, fields: StageFields) -> Result<Self, ConfigError> {
        let [h1, h2, h3, h4] = fields.headers;
        let [s1, s2, s3, s4] = fields.padding;
        Ok(Self {
            padding: [
                required_integer(input, s1)?,
                required_integer(input, s2)?,
                input.integer(s3, 0)?,
                input.integer(s4, 0)?,
            ],
            headers: [
                required_range(input, h1)?,
                required_range(input, h2)?,
                required_range(input, h3)?,
                required_range(input, h4)?,
            ],
            header_protection_requested: input.integer(fields.header_protection, 0)? != 0,
            random_trailers: input.flag(fields.trailers, false)?,
            templates: TemplateInputs::from_fields(input, fields.templates),
        })
    }
}

impl<'a> FallbackChain<'a> {
    pub(super) fn validate_templates(&self) -> Result<(), ConfigError> {
        for (fields, profile) in FIELDS.into_iter().zip(&self.stages) {
            if let Some(profile) = profile {
                profile.templates.validate_fields(fields.templates)?;
            }
        }
        Ok(())
    }

    pub fn parse(input: &ConfigInput<'a>) -> Result<Self, ConfigError> {
        let mut stages = [None, None, None];
        let mut first_gap = None;
        for (slot, fields) in stages.iter_mut().zip(FIELDS) {
            let [h1, ..] = fields.headers;
            if input.optional(h1).is_none() {
                if fields.any_present(input) {
                    return Err(ConfigError::new(h1, ErrorKind::Missing));
                }
                first_gap.get_or_insert(h1);
                continue;
            }
            if let Some(missing) = first_gap {
                return Err(ConfigError::new(missing, ErrorKind::Missing));
            }
            *slot = Some(FallbackProfile::parse(input, fields)?);
        }
        Ok(Self { stages })
    }
}
