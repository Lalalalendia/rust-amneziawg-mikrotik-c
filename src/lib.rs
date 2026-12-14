#![forbid(unsafe_code)]

//! Bounded transport and protocol components, with an explicit fixed-peer MVP.

pub mod buffer;
pub mod config;
pub mod crypto;
pub mod dns;
pub mod failover;
pub mod metrics;
pub mod protocol;
pub mod runtime;
pub mod session;
pub mod transport;

/// Emit the existing fail-closed startup diagnostic through a supplied writer.
pub fn write_startup_refusal(output: &mut impl std::io::Write) -> std::io::Result<()> {
    metrics::diagnostics::emit(
        output,
        Some(metrics::diagnostics::Severity::Error),
        metrics::diagnostics::Event::RuntimeUnavailable,
    )
    .map(|_| ())
}

/// Immutable C implementation revision used for parity comparisons.
pub const REFERENCE_REVISION: &str = "299ed4f8fea83c85a96f3096c50a36eda74a0e95";

/// Whether default production service startup is ready (the opt-in MVP is separate).
pub const fn runtime_available() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foundation_is_not_a_working_runtime() {
        assert!(!runtime_available());
    }

    #[test]
    fn reference_is_a_full_hex_commit_id() {
        assert_eq!(REFERENCE_REVISION.len(), 40);
        assert!(REFERENCE_REVISION.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
