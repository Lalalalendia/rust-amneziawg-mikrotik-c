use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    Missing,
    Invalid,
    OutOfRange,
    Io,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConfigError {
    pub field: &'static str,
    pub kind: ErrorKind,
}

impl ConfigError {
    pub const fn new(field: &'static str, kind: ErrorKind) -> Self {
        Self { field, kind }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self.kind {
            ErrorKind::Missing => "required value is missing",
            ErrorKind::Invalid => "invalid value",
            ErrorKind::OutOfRange => "value outside supported range",
            ErrorKind::Io => "configuration input could not be read",
        };
        write!(f, "{}: {}", self.field, reason)
    }
}

impl std::error::Error for ConfigError {}
