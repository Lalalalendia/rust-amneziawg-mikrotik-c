//! Bounded reader for caller-opened regular files. No path opening here.

use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use super::error::{ConfigError, ErrorKind};
use super::keys::{MAX_PEER_LIST_BYTES, PeerFileContents};

const FIELD: &str = "AWG_CLIENT_PUBS_FILE";

/// The caller binds the path label to the opened descriptor. The label is not
/// proof of filesystem identity; opening and trust policy belong to the caller.
pub struct LoadedPeerFile<'a> {
    path: &'a str,
    text: String,
}

impl fmt::Debug for LoadedPeerFile<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LoadedPeerFile([redacted])")
    }
}

impl LoadedPeerFile<'_> {
    pub fn contents(&self) -> PeerFileContents<'_> {
        PeerFileContents {
            path: self.path,
            text: &self.text,
        }
    }
}

/// Read from offset zero, rejecting nonregular files, oversized content and
/// invalid UTF-8. At most 64 KiB + one sentinel byte is read into the buffer.
/// The caller retains the file, with its cursor advanced by the read.
pub fn read_peer_file<'a>(
    path: &'a str,
    file: &mut File,
) -> Result<LoadedPeerFile<'a>, ConfigError> {
    let io = ConfigError::new(FIELD, ErrorKind::Io);
    let bounds = ConfigError::new(FIELD, ErrorKind::OutOfRange);
    let invalid = ConfigError::new(FIELD, ErrorKind::Invalid);
    let metadata = file.metadata().map_err(|_| io)?;
    if !metadata.is_file() {
        return Err(invalid);
    }
    let size = usize::try_from(metadata.len()).map_err(|_| bounds)?;
    if size > MAX_PEER_LIST_BYTES {
        return Err(bounds);
    }

    file.seek(SeekFrom::Start(0)).map_err(|_| io)?;
    let limit = MAX_PEER_LIST_BYTES + 1;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(limit).map_err(|_| bounds)?;
    let limit_u64 = u64::try_from(limit).map_err(|_| bounds)?;
    file.take(limit_u64)
        .read_to_end(&mut buffer)
        .map_err(|_| io)?;
    if buffer.len() > MAX_PEER_LIST_BYTES {
        return Err(bounds);
    }
    let text = String::from_utf8(buffer).map_err(|_| invalid)?;
    Ok(LoadedPeerFile { path, text })
}
