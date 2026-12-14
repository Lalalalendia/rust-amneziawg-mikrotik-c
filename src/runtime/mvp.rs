//! Explicit, bounded process entry points. Not production startup.

pub mod server;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use super::fixed::driver::{RunReport, run_fixed, stop_channel};
use super::fixed::{FixedAdapter, FixedPair};
use crate::config::endpoint::Host;
use crate::config::general::{GeneralConfig, Mode};
use crate::config::input::ConfigInput;
use crate::config::profile_set::{ProfileAdmission, ProfileSet};
use crate::config::validation::JunkBudget;
use crate::transport::{Endpoint, Limits};

const ALLOWED: &[&str] = &[
    "AWG_MODE",
    "AWG_LISTEN",
    "AWG_REMOTE",
    "AWG_SERVER_PUB",
    "AWG_CLIENT_PUB",
    "AWG_JC",
    "AWG_JMIN",
    "AWG_JMAX",
    "AWG_S1",
    "AWG_S2",
    "AWG_S3",
    "AWG_S4",
    "AWG_H1",
    "AWG_H2",
    "AWG_H3",
    "AWG_H4",
];

type Failure = &'static str;

fn snapshot(server: bool) -> Result<BTreeMap<String, String>, Failure> {
    let mut values = BTreeMap::new();
    for (name, value) in std::env::vars_os() {
        if !name.as_encoded_bytes().starts_with(b"AWG_") {
            continue;
        }
        let name = name.into_string().map_err(|_| "invalid environment name")?;
        let peer_list = server && name == "AWG_CLIENT_PUBS";
        if !(ALLOWED.contains(&name.as_str()) || peer_list) {
            return Err("unsupported AWG environment field");
        }
        let value = value
            .into_string()
            .map_err(|_| "invalid environment value")?;
        let limit = if peer_list { 65_536 } else { 1024 };
        if value.len() > limit {
            return Err("environment value too large");
        }
        values.insert(name, value);
    }
    Ok(values)
}

fn literal(address: SocketAddr, ephemeral: bool) -> bool {
    (ephemeral || address.port() != 0)
        && !address.ip().is_unspecified()
        && !address.ip().is_multicast()
}

struct Arguments {
    local_peer: SocketAddr,
    remote_bind: SocketAddr,
    duration: Duration,
}

fn arguments(mut args: impl Iterator<Item = OsString>) -> Result<Arguments, Failure> {
    let mut next = || {
        args.next()
            .and_then(|value| value.into_string().ok())
            .ok_or("expected fixed peer, remote bind, duration")
    };
    let local_peer = next()?.parse().map_err(|_| "invalid fixed peer")?;
    let remote_bind = next()?.parse().map_err(|_| "invalid remote bind")?;
    let seconds: u64 = next()?.parse().map_err(|_| "invalid duration")?;
    if args.next().is_some() || !(1..=3600).contains(&seconds) {
        return Err("invalid duration or unexpected argument");
    }
    Ok(Arguments {
        local_peer,
        remote_bind,
        duration: Duration::from_secs(seconds),
    })
}

fn pair(config: &GeneralConfig, args: &Arguments) -> Result<FixedPair, Failure> {
    if config.mode == Mode::Server {
        return Err("server mode is not enabled");
    }
    let Host::Ip(remote_ip) = config.remote.host else {
        return Err("numeric remote address required");
    };
    let [port] = config.remote.ports.as_slice() else {
        return Err("exactly one remote port required");
    };
    if port.low != port.high {
        return Err("remote port ranges are not enabled");
    }
    let listen = SocketAddr::new(config.listen.address, config.listen.port);
    let remote = SocketAddr::new(remote_ip, port.low);
    if !literal(listen, false)
        || !literal(args.local_peer, false)
        || !literal(args.remote_bind, true)
        || !literal(remote, false)
        || listen.is_ipv4() != args.local_peer.is_ipv4()
        || args.remote_bind.is_ipv4() != remote.is_ipv4()
        || listen == args.local_peer
        || args.remote_bind == remote
    {
        return Err("invalid fixed endpoint pair");
    }
    Ok(FixedPair {
        listener: Endpoint {
            bind: listen,
            peer: args.local_peer,
        },
        remote: Endpoint {
            bind: args.remote_bind,
            peer: remote,
        },
        limits: Limits {
            slots: 64,
            max_payload: 1500,
            max_age: Duration::from_secs(1),
        },
        udp_window: 1500,
    })
}

fn profiles<'a>(input: &ConfigInput<'a>, mode: Mode) -> Result<ProfileSet<'a>, Failure> {
    ProfileSet::parse(
        input,
        mode,
        ProfileAdmission {
            junk: JunkBudget {
                max_packets: 0,
                max_datagram_bytes: 0,
                max_total_bytes: 0,
            },
            peer_file: None,
        },
    )
    .map_err(|_| "invalid or unsupported profile")
}

fn run(args: Arguments) -> Result<RunReport, Failure> {
    let values = snapshot(false)?;
    let input = ConfigInput::new(&values);
    let config = GeneralConfig::parse(&input).map_err(|_| "invalid general configuration")?;
    let pair = pair(&config, &args)?;
    let profiles = profiles(&input, config.mode)?;
    let adapter = FixedAdapter::bind(pair, &profiles, config.mode)
        .map_err(|_| "fixed adapter could not start")?;
    // Retain the sender until the monotonic deadline; there is no
    // detached worker or pretend signal handler.
    let (_handle, signal) = stop_channel();
    let report = run_fixed(adapter, Instant::now() + args.duration, signal)
        .map_err(|_| "fixed adapter stopped with error")?;
    if report.remaining_sockets != 0 {
        return Err("fixed adapter cleanup incomplete");
    }
    Ok(report)
}

/// Execute the explicit prototype subcommand. Never echo user input.
/// This reports forwarded datagrams, not authenticated VPN readiness.
pub fn command(args: impl Iterator<Item = OsString>) -> ExitCode {
    match arguments(args).and_then(run) {
        Ok(report) => {
            let result = writeln!(
                io::stdout().lock(),
                "fixed MVP stopped: outbound={} inbound={} remaining_sockets={}",
                report.counts.outbound_sent,
                report.counts.inbound_sent,
                report.remaining_sockets,
            );
            if result.is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(reason) => {
            let _ = writeln!(io::stderr().lock(), "fixed MVP refused: {reason}");
            ExitCode::FAILURE
        }
    }
}
