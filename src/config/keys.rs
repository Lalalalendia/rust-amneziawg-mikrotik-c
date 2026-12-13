//! Startup key and peer-list inputs. No filesystem access or cryptography.

use std::fmt;

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};

use zeroize::{Zeroize, Zeroizing};

use super::error::{ConfigError, ErrorKind};
use super::general::Mode;
use super::input::ConfigInput;

pub const MAX_SERVER_PEERS: usize = 256;
pub(super) const MAX_PEER_LIST_BYTES: usize = 65_536;

#[derive(Eq, PartialEq)]
pub struct Key32([u8; 32]);

impl fmt::Debug for Key32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key32([redacted])")
    }
}

impl Drop for Key32 {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl Key32 {
    /// Borrow key material for later processing. Never log the returned bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

fn base64_key(field: &'static str, value: &str) -> Result<Key32, ConfigError> {
    let invalid = ConfigError::new(field, ErrorKind::Invalid);
    let mut scratch = Zeroizing::new([0u8; 33]);
    let length = match value.len() {
        43 => STANDARD_NO_PAD.decode_slice(value, &mut scratch[..]),
        44 => STANDARD.decode_slice(value, &mut scratch[..]),
        _ => return Err(invalid),
    }
    .map_err(|_| invalid)?;
    scratch[..length]
        .try_into()
        .map(Key32)
        .map_err(|_| invalid)
}

fn hex_key(field: &'static str, value: &str) -> Result<Key32, ConfigError> {
    let invalid = ConfigError::new(field, ErrorKind::Invalid);
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid);
    }
    let mut key = Key32([0; 32]);
    for (slot, pair) in key.0.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        let pair = std::str::from_utf8(pair).map_err(|_| invalid)?;
        *slot = u8::from_str_radix(pair, 16).map_err(|_| invalid)?;
    }
    Ok(key)
}

fn header_key(input: &ConfigInput<'_>) -> Result<Option<Key32>, ConfigError> {
    let field = "AWG_HEADER_PROTECTION_KEY";
    let Some(value) = input.optional(field) else {
        return Ok(None);
    };
    let key = if value.len() == 64 {
        hex_key(field, value)?
    } else {
        base64_key(field, value)?
    };
    Ok((key.0 != [0; 32]).then_some(key))
}

/// Bound work and storage while parsing a supplied peer list. File IO is separate.
pub fn parse_peer_list(field: &'static str, value: &str) -> Result<Vec<Key32>, ConfigError> {
    let bounds = ConfigError::new(field, ErrorKind::OutOfRange);
    if value.len() > MAX_PEER_LIST_BYTES {
        return Err(bounds);
    }
    let mut peers = Vec::new();
    for token in value.split([',', ';', ' ', '\t', '\r', '\n']) {
        if token.is_empty() {
            continue;
        }
        let key = base64_key(field, token)?;
        if !peers.contains(&key) {
            if peers.len() == MAX_SERVER_PEERS {
                return Err(bounds);
            }
            peers.push(key);
        }
    }
    Ok(peers)
}

/// Raw startup key inputs. A file path is retained, never opened by this parser.
/// Owned key arrays are cleared on drop; Debug is redacted. Caller-owned
/// input text and compiler-generated copies are outside this cleanup guarantee.
#[derive(Eq, PartialEq)]
pub struct KeyInputs<'a> {
    pub server: Key32,
    pub client: Option<Key32>,
    pub direct_peers: Vec<Key32>,
    pub direct_peers_file: Option<&'a str>,
    pub header_protection: Option<Key32>,
}

impl fmt::Debug for KeyInputs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyInputs([redacted])")
    }
}

impl<'a> KeyInputs<'a> {
    pub fn parse(input: &ConfigInput<'a>, mode: Mode) -> Result<Self, ConfigError> {
        let server = base64_key("AWG_SERVER_PUB", input.required("AWG_SERVER_PUB")?)?;
        let client = input
            .optional("AWG_CLIENT_PUB")
            .map(|value| base64_key("AWG_CLIENT_PUB", value))
            .transpose()?;
        let (direct_peers, direct_peers_file) = if mode == Mode::Server {
            let peers = input
                .optional("AWG_CLIENT_PUBS")
                .map(|value| parse_peer_list("AWG_CLIENT_PUBS", value))
                .transpose()?
                .unwrap_or_default();
            (peers, input.optional("AWG_CLIENT_PUBS_FILE"))
        } else {
            (Vec::new(), None)
        };
        if client.is_none() && direct_peers.is_empty() && direct_peers_file.is_none() {
            return Err(ConfigError::new("AWG_CLIENT_PUB", ErrorKind::Missing));
        }
        Ok(Self {
            server,
            client,
            direct_peers,
            direct_peers_file,
            header_protection: header_key(input)?,
        })
    }
}

/// Content supplied by a caller that has already performed bounded file IO.
/// The parser never opens a path. No Debug implementation exposes this input.
pub struct PeerFileContents<'a> {
    pub path: &'a str,
    pub text: &'a str,
}

impl KeyInputs<'_> {
    pub(super) fn complete_peers(
        &mut self,
        supplied: Option<PeerFileContents<'_>>,
    ) -> Result<(), ConfigError> {
        let field = "AWG_CLIENT_PUBS_FILE";
        match (self.direct_peers_file, supplied) {
            (None, None) => {}
            (Some(expected), Some(file)) if expected == file.path => {
                let peers = parse_peer_list(field, file.text)?;
                for peer in peers {
                    if !self.direct_peers.contains(&peer) {
                        if self.direct_peers.len() == MAX_SERVER_PEERS {
                            return Err(ConfigError::new(field, ErrorKind::OutOfRange));
                        }
                        self.direct_peers.push(peer);
                    }
                }
            }
            (Some(_), None) => {
                return Err(ConfigError::new(field, ErrorKind::Missing));
            }
            _ => return Err(ConfigError::new(field, ErrorKind::Invalid)),
        }
        if self.client.is_none() && self.direct_peers.is_empty() {
            return Err(ConfigError::new("AWG_CLIENT_PUB", ErrorKind::Missing));
        }
        Ok(())
    }
}
