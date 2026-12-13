use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::error::{ConfigError, ErrorKind};
use super::number::{range, unsigned};

const MAX_PORT_RANGES: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Host {
    Ip(IpAddr),
    Dns(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PortRange {
    pub low: u16,
    pub high: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ListenEndpoint {
    pub address: IpAddr,
    pub port: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteEndpoint {
    pub host: Host,
    pub ports: Vec<PortRange>,
}

fn split<'a>(field: &'static str, value: &'a str) -> Result<(&'a str, &'a str, bool), ConfigError> {
    let invalid = ConfigError::new(field, ErrorKind::Invalid);
    if let Some(rest) = value.strip_prefix('[') {
        let (host, ports) = rest.split_once("]:").ok_or(invalid)?;
        return Ok((host, ports, true));
    }
    let (host, ports) = value.split_once(':').ok_or(invalid)?;
    if host.contains(['[', ']']) || ports.contains(':') {
        return Err(invalid);
    }
    Ok((host, ports, false))
}

fn port(field: &'static str, value: &str) -> Result<u16, ConfigError> {
    u16::try_from(unsigned(field, value)?)
        .map_err(|_| ConfigError::new(field, ErrorKind::OutOfRange))
}

pub(crate) fn valid_hostname(host: &str) -> bool {
    let name = host.strip_suffix('.').unwrap_or(host);
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn remote_host(host: &str, bracketed: bool) -> Result<Host, ConfigError> {
    let invalid = ConfigError::new("AWG_REMOTE", ErrorKind::Invalid);
    if bracketed {
        return host
            .parse::<Ipv6Addr>()
            .map(|address| Host::Ip(IpAddr::V6(address)))
            .map_err(|_| invalid);
    }
    if let Ok(address) = host.parse::<Ipv4Addr>() {
        return Ok(Host::Ip(IpAddr::V4(address)));
    }
    if host
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return Err(invalid);
    }
    if valid_hostname(host) {
        Ok(Host::Dns(host.to_owned()))
    } else {
        Err(invalid)
    }
}

fn remote_ports(value: &str) -> Result<Vec<PortRange>, ConfigError> {
    let mut ports = Vec::new();
    let bounds = ConfigError::new("AWG_REMOTE", ErrorKind::OutOfRange);
    for token in value.split(',') {
        if ports.len() == MAX_PORT_RANGES {
            return Err(bounds);
        }
        let numbers = range("AWG_REMOTE", token)?;
        let low = u16::try_from(numbers.low).map_err(|_| bounds)?;
        let high = u16::try_from(numbers.high).map_err(|_| bounds)?;
        if low == 0 {
            return Err(bounds);
        }
        ports.push(PortRange { low, high });
    }
    Ok(ports)
}

impl ListenEndpoint {
    pub fn parse(value: &str) -> Result<Self, ConfigError> {
        let field = "AWG_LISTEN";
        let invalid = ConfigError::new(field, ErrorKind::Invalid);
        let (host, number, bracketed) = split(field, value)?;
        let address = if bracketed {
            IpAddr::V6(host.parse().map_err(|_| invalid)?)
        } else if host.is_empty() {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(host.parse().map_err(|_| invalid)?)
        };
        Ok(Self {
            address,
            port: port(field, number)?,
        })
    }
}

impl RemoteEndpoint {
    pub fn parse(value: &str) -> Result<Self, ConfigError> {
        let (host, ports, bracketed) = split("AWG_REMOTE", value)?;
        Ok(Self {
            host: remote_host(host, bracketed)?,
            ports: remote_ports(ports)?,
        })
    }
}
