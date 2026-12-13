use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

use crate::config::endpoint::{Host, RemoteEndpoint, valid_hostname};

const MAX_RECORDS: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LookupError {
    InvalidEndpoint,
    Empty,
    TooManyRecords,
    System,
    Busy,
    Deadline,
    WorkerUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rotation {
    Keep,
    Next,
}

/// Intentionally no Debug implementation containing names or addresses.
pub struct Query {
    host: Host,
    port: u16,
    current: Option<IpAddr>,
    rotation: Rotation,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Candidates {
    pub v4: Option<SocketAddr>,
    pub v6: Option<SocketAddr>,
    pub current_present: bool,
}

#[derive(Default)]
struct Family {
    first: Option<SocketAddr>,
    hit: Option<SocketAddr>,
    after: Option<SocketAddr>,
}

impl Family {
    fn observe(&mut self, address: SocketAddr, current: Option<IpAddr>) {
        self.first.get_or_insert(address);
        if self.hit.is_some() {
            self.after.get_or_insert(address);
        } else if Some(address.ip()) == current {
            self.hit = Some(address);
        }
    }

    fn pick(&self, rotation: Rotation) -> Option<SocketAddr> {
        match rotation {
            Rotation::Keep => self.hit.or(self.first),
            Rotation::Next => self.after.or(self.first),
        }
    }
}

impl Query {
    /// Pick one port from the configured set before resolving the hostname.
    pub fn new(
        endpoint: &RemoteEndpoint,
        port: u16,
        current: Option<IpAddr>,
        rotation: Rotation,
    ) -> Result<Self, LookupError> {
        if port == 0
            || !endpoint
                .ports
                .iter()
                .any(|r| (r.low..=r.high).contains(&port))
        {
            return Err(LookupError::InvalidEndpoint);
        }
        if let Host::Dns(name) = &endpoint.host {
            if !valid_hostname(name) || name.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                return Err(LookupError::InvalidEndpoint);
            }
        }
        Ok(Self {
            host: endpoint.host.clone(),
            port,
            current,
            rotation,
        })
    }

    /// Use the resolver's original order within each family, including duplicates.
    /// Input ports are ignored. IPv6 scope and flow information are retained.
    pub fn select(
        &self,
        records: impl IntoIterator<Item = SocketAddr>,
    ) -> Result<Candidates, LookupError> {
        let mut v4 = Family::default();
        let mut v6 = Family::default();
        for (index, mut address) in records.into_iter().enumerate() {
            if index >= MAX_RECORDS {
                return Err(LookupError::TooManyRecords);
            }
            address.set_port(self.port);
            let family = if address.is_ipv4() { &mut v4 } else { &mut v6 };
            family.observe(address, self.current);
        }
        if v4.first.is_none() && v6.first.is_none() {
            return Err(LookupError::Empty);
        }
        Ok(Candidates {
            v4: v4.pick(self.rotation),
            v6: v6.pick(self.rotation),
            current_present: v4.hit.is_some() || v6.hit.is_some(),
        })
    }

    pub(super) fn literal(&self) -> Option<SocketAddr> {
        match self.host {
            Host::Ip(ip) => Some(SocketAddr::new(ip, self.port)),
            Host::Dns(_) => None,
        }
    }

    pub(super) fn system_lookup(self) -> Result<Candidates, LookupError> {
        let Host::Dns(name) = &self.host else {
            return Err(LookupError::InvalidEndpoint);
        };
        let records = (name.as_str(), self.port)
            .to_socket_addrs()
            .map_err(|_| LookupError::System)?;
        self.select(records)
    }
}
