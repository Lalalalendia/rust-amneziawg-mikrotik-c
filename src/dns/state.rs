//! Restart hints in the reference format. Use a private, trusted directory
//! and a dedicated state filename. No address here authorizes a connection.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::endpoint::RemoteEndpoint;

const MAX_FILE: usize = 66;
const SAVE_GAP: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub struct Hints {
    pub prefer_ipv6: bool,
    pub endpoint: Option<SocketAddr>,
}

fn valid(address: SocketAddr) -> bool {
    address.port() != 0
        && !address.ip().is_unspecified()
        && !address.ip().is_multicast()
        && !matches!(address,SocketAddr::V6(v6) if v6.scope_id()!=0 || v6.flowinfo()!=0)
}

fn parse_line(raw: &[u8]) -> Option<SocketAddr> {
    let line = std::str::from_utf8(raw).ok()?.strip_suffix('\n')?;
    let (port, ip) = line.split_once(' ')?;
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let address = SocketAddr::new(ip.parse::<IpAddr>().ok()?, port.parse().ok()?);
    valid(address).then_some(address)
}

impl Hints {
    /// Corrupt state never replaces a configured endpoint.
    pub fn parse(raw: &[u8]) -> Self {
        if raw.len() > MAX_FILE {
            return Self::default();
        }
        let (family, endpoint) = match raw {
            [family] => (family, None),
            [family, b'\n', line @ ..] => {
                let Some(endpoint) = parse_line(line) else {
                    return Self::default();
                };
                (family, Some(endpoint))
            }
            _ => return Self::default(),
        };
        match family {
            b'4' | b'6' => Self {
                prefer_ipv6: *family == b'6',
                endpoint,
            },
            _ => Self::default(),
        }
    }

    /// The IP only steers selection among freshly resolved records.
    pub fn allowed_hint(self, remote: &RemoteEndpoint) -> Option<SocketAddr> {
        self.endpoint.filter(|addr| {
            valid(*addr)
                && remote
                    .ports
                    .iter()
                    .any(|r| (r.low..=r.high).contains(&addr.port()))
        })
    }

    fn write_to(self, mut output: impl Write) -> io::Result<()> {
        output.write_all(if self.prefer_ipv6 { b"6" } else { b"4" })?;
        if let Some(address) = self.endpoint {
            if !valid(address) {
                return Err(ErrorKind::InvalidInput.into());
            }
            writeln!(output, "\n{} {}", address.port(), address.ip())?;
        }
        Ok(())
    }
}

fn exists_regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(ErrorKind::InvalidInput.into()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn load(path: &Path) -> io::Result<Hints> {
    if path.as_os_str().is_empty() || !exists_regular(path)? {
        return Ok(Hints::default());
    }
    let mut file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut buffer = [0; MAX_FILE + 1];
    let mut used = 0;
    while used < buffer.len() {
        let count = file.read(&mut buffer[used..])?;
        if count == 0 {
            break;
        }
        used += count;
    }
    Ok(Hints::parse(&buffer[..used]))
}

fn create_sibling(path: &Path) -> io::Result<(PathBuf, File)> {
    let name = path
        .file_name()
        .ok_or(ErrorKind::InvalidInput)?
        .to_os_string();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    for i in 0..8 {
        let mut candidate = name.clone();
        candidate.push(format!(".{}.{i}.tmp", std::process::id()));
        let target = path.with_file_name(candidate);
        match options.open(&target) {
            Ok(file) => return Ok((target, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// A same-directory exclusive temporary file protects the previous complete
/// record against failed writes. No shared temporary is ever truncated.
pub fn save(path: &Path, record: Hints) -> io::Result<()> {
    exists_regular(path)?;
    let (temporary, mut file) = create_sibling(path)?;
    let result = record.write_to(&mut file).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = result.and_then(|()| fs::rename(&temporary, path)) {
        let _ = fs::remove_file(temporary);
        return Err(error);
    }
    #[cfg(unix)]
    {
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Persistence {
    Skipped,
    Saved,
    Failed(ErrorKind),
}

/// Reuse one owner for a run. Attempts, including failures, consume the
/// flash-write budget. The in-memory family follows every observed change.
pub struct History {
    path: PathBuf,
    live_ipv6: bool,
    disk: Hints,
    attempted_family: bool,
    last_endpoint: Option<Instant>,
}

impl History {
    pub fn open(path: &Path) -> io::Result<Self> {
        let disk = load(path)?;
        Ok(Self {
            path: path.to_owned(),
            live_ipv6: disk.prefer_ipv6,
            disk,
            attempted_family: false,
            last_endpoint: None,
        })
    }

    pub fn current(&self) -> Hints {
        Hints {
            prefer_ipv6: self.live_ipv6,
            ..self.disk
        }
    }

    fn persist(&mut self, record: Hints) -> Persistence {
        match save(&self.path, record) {
            Ok(()) => {
                self.disk = record;
                Persistence::Saved
            }
            Err(error) => Persistence::Failed(error.kind()),
        }
    }

    pub fn learn_family(&mut self, prefer_ipv6: bool) -> Persistence {
        if self.live_ipv6 == prefer_ipv6 {
            return Persistence::Skipped;
        }
        self.live_ipv6 = prefer_ipv6;
        if self.attempted_family || self.path.as_os_str().is_empty() {
            return Persistence::Skipped;
        }
        self.attempted_family = true;
        self.persist(Hints {
            prefer_ipv6,
            ..self.disk
        })
    }

    /// Call only after a response on an allowed, resolved endpoint.
    pub fn learn_endpoint(&mut self, endpoint: SocketAddr, now: Instant) -> Persistence {
        if !valid(endpoint) {
            return Persistence::Failed(ErrorKind::InvalidInput);
        }
        if self.path.as_os_str().is_empty()
            || self.disk.endpoint == Some(endpoint)
            || self
                .last_endpoint
                .is_some_and(|then| now.saturating_duration_since(then) < SAVE_GAP)
        {
            return Persistence::Skipped;
        }
        self.last_endpoint = Some(now);
        self.persist(Hints {
            endpoint: Some(endpoint),
            ..self.disk
        })
    }
}
