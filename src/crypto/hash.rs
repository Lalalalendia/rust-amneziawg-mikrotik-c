//! Fixed-output BLAKE2s wrappers over the reviewed library API.

use blake2::{
    Blake2s256, Blake2sMac, Digest,
    digest::{KeyInit, Mac, consts::U16},
};

/// Unkeyed BLAKE2s with a 32-byte digest.
pub fn blake2s256(data: &[u8]) -> [u8; 32] {
    blake2s256_parts(&[data])
}

/// Hash the concatenation of borrowed slices without constructing a buffer.
pub fn blake2s256_parts(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Blake2s256::new();
    for part in parts {
        Digest::update(&mut hasher, part);
    }
    hasher.finalize().into()
}

/// Keyed BLAKE2s with native 16-byte output, not a truncated 32-byte digest.
/// Fixed-size key input satisfies the library constructor's key-size invariant.
pub fn blake2s128_mac(key: &[u8; 32], data: &[u8]) -> [u8; 16] {
    let mut mac = <Blake2sMac<U16> as KeyInit>::new(key.into());
    Mac::update(&mut mac, data);
    mac.finalize().into_bytes().into()
}

/// Check a fixed-width tag using the MAC implementation's verification path.
pub fn verify_blake2s128(key: &[u8; 32], data: &[u8], tag: &[u8]) -> bool {
    let mut mac = <Blake2sMac<U16> as KeyInit>::new(key.into());
    Mac::update(&mut mac, data);
    mac.verify_slice(tag).is_ok()
}
