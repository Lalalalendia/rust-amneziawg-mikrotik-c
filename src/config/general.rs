use std::net::IpAddr;

use super::endpoint::{ListenEndpoint, RemoteEndpoint};
use super::error::{ConfigError, ErrorKind};
use super::input::ConfigInput;
use super::number::signed;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Normal,
    Reverse,
    Server,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourcePort {
    Random,
    CopyClient,
    Fixed(u16),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LogLevel {
    None,
    Error,
    Info,
    Debug,
}

/// General startup values; no DNS resolution, files or sockets are accessed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GeneralConfig {
    pub listen: ListenEndpoint,
    pub remote: RemoteEndpoint,
    pub mode: Mode,
    pub source_port: SourcePort,
    pub timeout_seconds: i32,
    pub dns_refresh_seconds: i32,
    pub family_delay_ms: i32,
    pub state_file: String,
    pub log_level: LogLevel,
    pub stats_seconds: i32,
    pub dns_server: Option<IpAddr>,
}

fn mode(value: &str) -> Result<Mode, ConfigError> {
    match value {
        "normal" => Ok(Mode::Normal),
        "reverse" => Ok(Mode::Reverse),
        "server" => Ok(Mode::Server),
        _ => Err(ConfigError::new("AWG_MODE", ErrorKind::Invalid)),
    }
}

fn source_port(value: &str) -> Result<SourcePort, ConfigError> {
    match value {
        "random" | "-1" => Ok(SourcePort::Random),
        "auto" => Ok(SourcePort::CopyClient),
        _ => {
            let number = signed("AWG_SRC_PORT", value)?;
            let number = u16::try_from(number)
                .map_err(|_| ConfigError::new("AWG_SRC_PORT", ErrorKind::OutOfRange))?;
            if number == 0 {
                Ok(SourcePort::CopyClient)
            } else {
                Ok(SourcePort::Fixed(number))
            }
        }
    }
}

fn log_level(value: &str) -> Result<LogLevel, ConfigError> {
    match value {
        "none" => Ok(LogLevel::None),
        "error" => Ok(LogLevel::Error),
        "info" => Ok(LogLevel::Info),
        "debug" => Ok(LogLevel::Debug),
        _ => Err(ConfigError::new("AWG_LOG_LEVEL", ErrorKind::Invalid)),
    }
}

fn resolver(value: Option<&str>) -> Result<Option<IpAddr>, ConfigError> {
    value
        .map(|value| {
            value
                .parse()
                .map_err(|_| ConfigError::new("AWG_DNS", ErrorKind::Invalid))
        })
        .transpose()
}

impl GeneralConfig {
    pub fn parse(input: &ConfigInput<'_>) -> Result<Self, ConfigError> {
        Ok(Self {
            listen: ListenEndpoint::parse(input.required("AWG_LISTEN")?)?,
            remote: RemoteEndpoint::parse(input.required("AWG_REMOTE")?)?,
            mode: mode(input.optional("AWG_MODE").unwrap_or("normal"))?,
            source_port: source_port(input.optional("AWG_SRC_PORT").unwrap_or("random"))?,
            timeout_seconds: input.integer("AWG_TIMEOUT", 60)?,
            dns_refresh_seconds: input.integer("AWG_DNS_REFRESH", 60)?.max(0),
            family_delay_ms: input.integer("AWG_HE_DELAY", 250)?.clamp(0, 5000),
            state_file: input
                .raw("AWG_STATE_FILE")
                .unwrap_or("/etc/awg-proxy.state")
                .to_owned(),
            log_level: log_level(input.optional("AWG_LOG_LEVEL").unwrap_or("info"))?,
            stats_seconds: input.integer("AWG_STATS", 0)?,
            dns_server: resolver(input.optional("AWG_DNS"))?,
        })
    }
}
