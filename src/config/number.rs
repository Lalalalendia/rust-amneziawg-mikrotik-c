use super::error::{ConfigError, ErrorKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NumberRange {
    pub low: u32,
    pub high: u32,
}

fn decimal_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn signed(field: &'static str, value: &str) -> Result<i32, ConfigError> {
    if !decimal_digits(value.strip_prefix('-').unwrap_or(value)) {
        return Err(ConfigError::new(field, ErrorKind::Invalid));
    }
    value
        .parse()
        .map_err(|_| ConfigError::new(field, ErrorKind::OutOfRange))
}

pub fn unsigned(field: &'static str, value: &str) -> Result<u32, ConfigError> {
    if !decimal_digits(value) {
        return Err(ConfigError::new(field, ErrorKind::Invalid));
    }
    value
        .parse()
        .map_err(|_| ConfigError::new(field, ErrorKind::OutOfRange))
}

pub fn boolean(field: &'static str, value: &str) -> Result<bool, ConfigError> {
    match value.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        _ => signed(field, value).map(|number| number != 0),
    }
}

pub fn range(field: &'static str, value: &str) -> Result<NumberRange, ConfigError> {
    let (low, high) = value.split_once('-').unwrap_or((value, value));
    let low = unsigned(field, low)?;
    let high = unsigned(field, high)?;
    if low > high {
        return Err(ConfigError::new(field, ErrorKind::OutOfRange));
    }
    Ok(NumberRange { low, high })
}
