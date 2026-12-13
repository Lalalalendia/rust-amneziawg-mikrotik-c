//! Generic, unauthenticated ChaCha20. Not a complete encryption protocol.

use std::fmt;

use chacha20::{
    ChaCha20,
    cipher::{KeyIvInit, StreamCipher, StreamCipherSeek},
};

const BLOCK_BYTES: u64 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StreamExhausted;

impl fmt::Display for StreamExhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("stream capacity exceeded")
    }
}

impl std::error::Error for StreamExhausted {}

fn prepare(
    key: &[u8; 32],
    nonce: &[u8; 12],
    counter: u32,
    length: usize,
) -> Result<ChaCha20, StreamExhausted> {
    // Match the library's conservative bound: reserve the last counter
    // value rather than allowing the internal 32-bit block counter to wrap.
    let remaining = u64::from(u32::MAX - counter) * BLOCK_BYTES;
    let length = u64::try_from(length).map_err(|_| StreamExhausted)?;
    if length > remaining {
        return Err(StreamExhausted);
    }
    let mut stream = ChaCha20::new(key.into(), nonce.into());
    stream
        .try_seek(u64::from(counter) * BLOCK_BYTES)
        .map_err(|_| StreamExhausted)?;
    Ok(stream)
}

/// Apply a generic stream at a checked block offset. This provides no
/// authentication and is not suitable as a standalone encryption scheme.
/// The caller must enforce unique key/nonce/offset use.
pub fn apply_at(
    key: &[u8; 32],
    nonce: &[u8; 12],
    counter: u32,
    output: &mut [u8],
) -> Result<(), StreamExhausted> {
    let mut stream = prepare(key, nonce, counter, output.len())?;
    stream
        .try_apply_keystream(output)
        .map_err(|_| StreamExhausted)
}

/// Write generic keystream into caller-owned storage. Capacity failures are
/// detected before changing the destination. No heap buffer is created here.
pub fn keystream_at(
    key: &[u8; 32],
    nonce: &[u8; 12],
    counter: u32,
    output: &mut [u8],
) -> Result<(), StreamExhausted> {
    let mut stream = prepare(key, nonce, counter, output.len())?;
    output.fill(0);
    stream
        .try_apply_keystream(output)
        .map_err(|_| StreamExhausted)
}
