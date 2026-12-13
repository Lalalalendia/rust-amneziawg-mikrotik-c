//! Fixed diagnostic records. Callers cannot attach arbitrary text or values.

use std::io::{self, Write};

/// Maximum record size, including the terminating newline.
pub const MAX_RECORD_BYTES: usize = 96;

/// Ordered from the most important to the most verbose.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Severity {
    Error,
    Info,
    Debug,
}

/// Stable, data-free diagnostic events. Unused event variants are contracts
/// for later integration, not evidence that a runtime operation occurred.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    RuntimeUnavailable,
    ConfigurationRejected,
    ResourceLimit,
    IoFailure,
    ShutdownStarted,
    ShutdownCompleted,
    StorageReset,
    ComponentFailed,
}

impl Event {
    pub(crate) const COUNT: usize = 8;

    pub(crate) const fn slot(self) -> usize {
        match self {
            Self::RuntimeUnavailable => 0,
            Self::ConfigurationRejected => 1,
            Self::ResourceLimit => 2,
            Self::IoFailure => 3,
            Self::ShutdownStarted => 4,
            Self::ShutdownCompleted => 5,
            Self::StorageReset => 6,
            Self::ComponentFailed => 7,
        }
    }

    pub const fn severity(self) -> Severity {
        match self {
            Self::RuntimeUnavailable
            | Self::ConfigurationRejected
            | Self::ResourceLimit
            | Self::IoFailure
            | Self::ComponentFailed => Severity::Error,
            Self::ShutdownStarted | Self::ShutdownCompleted => Severity::Info,
            Self::StorageReset => Severity::Debug,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::RuntimeUnavailable => "runtime_unavailable",
            Self::ConfigurationRejected => "configuration_rejected",
            Self::ResourceLimit => "resource_limit",
            Self::IoFailure => "io_failure",
            Self::ShutdownStarted => "shutdown_started",
            Self::ShutdownCompleted => "shutdown_completed",
            Self::StorageReset => "storage_reset",
            Self::ComponentFailed => "component_failed",
        }
    }

    const fn record(self) -> &'static [u8] {
        match self {
            // Preserve the published scaffold CLI output exactly.
            Self::RuntimeUnavailable => b"AWG runtime not implemented; refusing to start\n",
            Self::ConfigurationRejected => b"ERROR: configuration_rejected\n",
            Self::ResourceLimit => b"ERROR: resource_limit\n",
            Self::IoFailure => b"ERROR: io_failure\n",
            Self::ShutdownStarted => b"INFO: shutdown_started\n",
            Self::ShutdownCompleted => b"INFO: shutdown_completed\n",
            Self::StorageReset => b"DEBUG: storage_reset\n",
            Self::ComponentFailed => b"ERROR: component_failed\n",
        }
    }
}

/// Write one fixed record, or return false without touching the writer when
/// disabled by the verbosity ceiling. No payload, path, key, address, error
/// chain or user-controlled message can be attached to a record.
///
/// The caller owns synchronization, flushing and write deadlines. A writer
/// failure can leave a partial record; the error is propagated unchanged.
pub fn emit(output: &mut impl Write, maximum: Option<Severity>, event: Event) -> io::Result<bool> {
    if !matches!(maximum, Some(level) if event.severity() <= level) {
        return Ok(false);
    }
    output.write_all(event.record())?;
    Ok(true)
}
