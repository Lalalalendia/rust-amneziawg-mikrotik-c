use std::collections::BTreeMap;

use super::error::{ConfigError, ErrorKind};
use super::number::{boolean, signed};

/// An explicit snapshot, not global process environment access.
#[derive(Clone, Copy)]
pub struct ConfigInput<'a> {
    values: &'a BTreeMap<String, String>,
}

impl<'a> ConfigInput<'a> {
    pub const fn new(values: &'a BTreeMap<String, String>) -> Self {
        Self { values }
    }

    pub fn raw(&self, field: &str) -> Option<&'a str> {
        self.values.get(field).map(String::as_str)
    }

    pub fn optional(&self, field: &str) -> Option<&'a str> {
        self.raw(field).filter(|value| !value.is_empty())
    }

    pub fn required(&self, field: &'static str) -> Result<&'a str, ConfigError> {
        self.optional(field)
            .ok_or(ConfigError::new(field, ErrorKind::Missing))
    }

    pub fn integer(&self, field: &'static str, default: i32) -> Result<i32, ConfigError> {
        self.optional(field)
            .map_or(Ok(default), |value| signed(field, value))
    }

    pub fn flag(&self, field: &'static str, default: bool) -> Result<bool, ConfigError> {
        self.optional(field)
            .map_or(Ok(default), |value| boolean(field, value))
    }
}
