//! Unified startup admission. Not a runtime-ready or CPS-validated configuration.

use std::fmt;

use super::compatibility::CompatibilityInputs;
use super::error::{ConfigError, ErrorKind};
use super::general::GeneralConfig;
use super::input::ConfigInput;
use super::performance::{AutomaticValue, DEFAULT_BUFFER_BYTES, PerformanceConfig};
use super::profile_set::{ProfileAdmission, ProfileSet};
use super::recovery::RecoveryConfig;

/// Explicit limits on initial requests, not measured operating-system allocations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestBudget {
    pub max_socket_buffer_request_bytes: u32,
    pub max_fixed_spin_us: u32,
    pub max_busy_poll_us: u32,
}

pub struct StartupAdmission<'a> {
    pub profiles: ProfileAdmission<'a>,
    pub requests: RequestBudget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StartupSummary {
    pub effective_timeout_seconds: i32,
    pub stats_enabled: bool,
    pub requested_rt_spin_conflict: bool,
    pub adaptive_spin_requested: bool,
}

/// A complete input snapshot after startup admission. Remaining CPS generation and
/// hardware resolution must succeed before any future runtime constructor.
pub struct StartupConfig<'a> {
    general: GeneralConfig,
    performance: PerformanceConfig,
    recovery: RecoveryConfig,
    profiles: ProfileSet<'a>,
    compatibility: CompatibilityInputs,
    summary: StartupSummary,
}

impl fmt::Debug for StartupConfig<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StartupConfig([redacted])")
    }
}

fn check_max(field: &'static str, value: u32, limit: u32) -> Result<(), ConfigError> {
    if value > limit {
        return Err(ConfigError::new(field, ErrorKind::OutOfRange));
    }
    Ok(())
}

fn validate_requests(config: PerformanceConfig, budget: RequestBudget) -> Result<(), ConfigError> {
    let buffer = match config.io.socket_buffer {
        AutomaticValue::Auto => DEFAULT_BUFFER_BYTES,
        AutomaticValue::Fixed(bytes) => bytes,
    };
    check_max(
        "AWG_SOCKET_BUF",
        buffer,
        budget.max_socket_buffer_request_bytes,
    )?;
    check_max(
        "AWG_BUSY_POLL",
        config.io.busy_poll_us,
        budget.max_busy_poll_us,
    )?;
    if let AutomaticValue::Fixed(us) = config.io.spin {
        check_max("AWG_SPIN", us, budget.max_fixed_spin_us)?;
    }
    Ok(())
}

fn summarize(general: &GeneralConfig, performance: PerformanceConfig) -> StartupSummary {
    let sched = performance.scheduling;
    let rt_requested = sched
        .priority_overrides
        .into_iter()
        .any(|priority| priority.unwrap_or(sched.priority) > 0);
    let spin_requested = performance.io.spin != AutomaticValue::Fixed(0);
    StartupSummary {
        effective_timeout_seconds: if general.timeout_seconds > 0 {
            general.timeout_seconds
        } else {
            180
        },
        stats_enabled: general.stats_seconds > 0,
        requested_rt_spin_conflict: rt_requested && spin_requested,
        adaptive_spin_requested: performance.io.spin == AutomaticValue::Auto,
    }
}

impl<'a> StartupConfig<'a> {
    pub fn parse(
        input: &ConfigInput<'a>,
        admission: StartupAdmission<'_>,
    ) -> Result<Self, ConfigError> {
        let general = GeneralConfig::parse(input)?;
        let performance = PerformanceConfig::parse(input)?;
        let recovery = RecoveryConfig::parse(input)?;
        validate_requests(performance, admission.requests)?;
        let profiles = ProfileSet::parse(input, general.mode, admission.profiles)?;
        let summary = summarize(&general, performance);
        Ok(Self {
            general,
            performance,
            recovery,
            profiles,
            compatibility: CompatibilityInputs::parse(input),
            summary,
        })
    }

    pub const fn general(&self) -> &GeneralConfig {
        &self.general
    }

    pub const fn performance(&self) -> &PerformanceConfig {
        &self.performance
    }

    pub const fn recovery(&self) -> &RecoveryConfig {
        &self.recovery
    }

    pub const fn profiles(&self) -> &ProfileSet<'a> {
        &self.profiles
    }

    pub const fn compatibility(&self) -> CompatibilityInputs {
        self.compatibility
    }

    pub const fn summary(&self) -> StartupSummary {
        self.summary
    }
}
