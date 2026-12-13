//! System entropy only. No fallback to timestamps or process addresses.

use std::fmt;

use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntropyUnavailable;

impl fmt::Display for EntropyUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("system entropy unavailable")
    }
}

impl std::error::Error for EntropyUnavailable {}

fn fill_with<E>(
    output: &mut [u8],
    source: impl FnOnce(&mut [u8]) -> Result<(), E>,
) -> Result<(), EntropyUnavailable> {
    if source(output).is_err() {
        output.zeroize();
        return Err(EntropyUnavailable);
    }
    Ok(())
}

/// Fill caller-owned storage using the operating system. On failure, clear
/// the entire destination, including bytes potentially written by the source.
pub fn fill_system_random(output: &mut [u8]) -> Result<(), EntropyUnavailable> {
    fill_with(output, getrandom::getrandom)
}

/// Two independent system draws for a caller-owned bounded selection policy.
/// Failure yields no random value; composition code must not substitute a seed.
pub fn system_u64_pair() -> Option<[u64; 2]> {
    let mut bytes = [0; 16];
    fill_system_random(&mut bytes).ok()?;
    Some([
        u64::from_le_bytes(bytes[..8].try_into().ok()?),
        u64::from_le_bytes(bytes[8..].try_into().ok()?),
    ])
}

/// Owned seed with redacted diagnostics and an automatically cleared array.
pub struct SystemSeed(Zeroizing<[u8; 32]>);

impl fmt::Debug for SystemSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SystemSeed([redacted])")
    }
}

impl SystemSeed {
    /// Borrow bytes for the consuming primitive. Never log the returned slice.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Generate a seed without exposing its contents through Debug.
/// Compiler-generated copies remain outside the cleanup guarantee.
pub fn system_seed() -> Result<SystemSeed, EntropyUnavailable> {
    let mut seed = SystemSeed(Zeroizing::new([0; 32]));
    fill_system_random(&mut seed.0[..])?;
    Ok(seed)
}

#[cfg(test)]
mod tests {
    use super::{EntropyUnavailable, SystemSeed, fill_with};
    use zeroize::Zeroizing;

    #[test]
    fn seed_debug_is_redacted() {
        let seed = SystemSeed(Zeroizing::new([0x5a; 32]));
        assert_eq!(format!("{seed:?}"), "SystemSeed([redacted])");
        assert_eq!(seed.as_bytes(), &[0x5a; 32]);
    }

    #[test]
    fn partial_source_failure_clears_entire_destination() {
        let mut output = [0x55; 32];
        let result = fill_with(&mut output, |buffer| {
            buffer[..8].fill(0xaa);
            Err::<(), _>("synthetic source failure")
        });
        assert_eq!(result, Err(EntropyUnavailable));
        assert_eq!(output, [0; 32]);
    }

    #[test]
    fn successful_source_preserves_output() {
        let mut output = [0; 16];
        fill_with(&mut output, |buffer| {
            buffer.fill(0x5a);
            Ok::<(), ()>(())
        })
        .unwrap();
        assert_eq!(output, [0x5a; 16]);
    }
}
