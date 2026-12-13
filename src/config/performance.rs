//! Requested settings and a pure subset of reference hardware defaults.
//! No scheduler, socket or CPU affinity operations are performed here.

use super::error::{ConfigError, ErrorKind};
use super::general::Mode;
use super::input::ConfigInput;
use super::number::{signed, unsigned};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutomaticValue {
    Auto,
    Fixed(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sender {
    Auto,
    Disabled,
    Enabled,
    Core(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scheduling {
    pub client_to_server_core: Option<u32>,
    pub server_to_client_core: Option<u32>,
    pub auto_cpu: bool,
    pub sender_c2s: Sender,
    pub sender_s2c: Sender,
    pub priority: i32,
    pub priority_overrides: [Option<i32>; 3],
    pub rps_mask: Option<u32>,
    pub manually_selected: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PacketIo {
    pub socket_buffer: AutomaticValue,
    pub batch_wait: AutomaticValue,
    pub spin: AutomaticValue,
    pub busy_poll_us: u32,
    pub tx_min: u32,
    pub tx_slots: i32,
    pub no_gro: bool,
    pub no_gso: bool,
    pub no_df: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PerformanceConfig {
    pub scheduling: Scheduling,
    pub io: PacketIo,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HardwareFacts {
    pub wide: bool,
    pub available_cpus: u32,
}

impl HardwareFacts {
    pub const fn strong(self) -> bool {
        self.wide && self.available_cpus >= 4
    }
}

/// Initial buffer request, not the kernel's effective buffer size.
pub const DEFAULT_BUFFER_BYTES: u32 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IoDefaults {
    pub receive_buffer_ceiling: u32,
    pub receive_buffer_adaptive: bool,
    pub batch_wait_us: u32,
}

fn core(input: &ConfigInput<'_>, field: &'static str) -> Result<Option<u32>, ConfigError> {
    let value = input.integer(field, -1)?;
    if value == -1 {
        return Ok(None);
    }
    u32::try_from(value)
        .map(Some)
        .map_err(|_| ConfigError::new(field, ErrorKind::OutOfRange))
}

fn sender(input: &ConfigInput<'_>, field: &'static str) -> Result<Sender, ConfigError> {
    match input.optional(field) {
        None => Ok(Sender::Auto),
        Some("off" | "no") => Ok(Sender::Disabled),
        Some("on" | "auto") => Ok(Sender::Enabled),
        Some(value) => {
            let value = unsigned(field, value)?;
            if value > i32::MAX.unsigned_abs() {
                return Err(ConfigError::new(field, ErrorKind::OutOfRange));
            }
            Ok(Sender::Core(value))
        }
    }
}

fn override_priority(
    input: &ConfigInput<'_>,
    field: &'static str,
) -> Result<Option<i32>, ConfigError> {
    input
        .optional(field)
        .map(|value| signed(field, value).map(|number| number.clamp(0, 50)))
        .transpose()
}

fn rps(input: &ConfigInput<'_>) -> Result<Option<u32>, ConfigError> {
    let field = "AWG_RPS";
    let Some(value) = input.optional(field) else {
        return Ok(None);
    };
    if value.len() > 8 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ConfigError::new(field, ErrorKind::Invalid));
    }
    u32::from_str_radix(value, 16)
        .map(Some)
        .map_err(|_| ConfigError::new(field, ErrorKind::OutOfRange))
}

fn nonnegative(field: &'static str, number: i32) -> Result<u32, ConfigError> {
    u32::try_from(number).map_err(|_| ConfigError::new(field, ErrorKind::OutOfRange))
}

fn socket_buffer(input: &ConfigInput<'_>) -> Result<AutomaticValue, ConfigError> {
    let field = "AWG_SOCKET_BUF";
    let Some(value) = input.optional(field) else {
        return Ok(AutomaticValue::Auto);
    };
    let number = signed(field, value)?;
    if number <= 0 {
        return Err(ConfigError::new(field, ErrorKind::OutOfRange));
    }
    nonnegative(field, number).map(AutomaticValue::Fixed)
}

fn spin(input: &ConfigInput<'_>) -> Result<AutomaticValue, ConfigError> {
    let field = "AWG_SPIN";
    match input.optional(field) {
        None => Ok(AutomaticValue::Fixed(0)),
        Some(value) if value.eq_ignore_ascii_case("auto") => Ok(AutomaticValue::Auto),
        Some(value) => nonnegative(field, signed(field, value)?).map(AutomaticValue::Fixed),
    }
}

fn batch_wait(input: &ConfigInput<'_>) -> Result<AutomaticValue, ConfigError> {
    let field = "AWG_BATCH_WAIT";
    match input.optional(field) {
        None => Ok(AutomaticValue::Auto),
        Some(value) => {
            let value = signed(field, value)?.clamp(0, 2000);
            nonnegative(field, value).map(AutomaticValue::Fixed)
        }
    }
}

impl Scheduling {
    pub fn parse(input: &ConfigInput<'_>) -> Result<Self, ConfigError> {
        let sender_c2s = sender(input, "AWG_TX_C2S")?;
        let sender_s2c = sender(input, "AWG_TX_S2C")?;
        let manually_selected = ["AWG_CPU_C2S", "AWG_CPU_S2C", "AWG_RT", "AWG_RPS"]
            .iter()
            .any(|field| input.optional(field).is_some())
            || matches!(sender_c2s, Sender::Core(_))
            || matches!(sender_s2c, Sender::Core(_));
        Ok(Self {
            client_to_server_core: core(input, "AWG_CPU_C2S")?,
            server_to_client_core: core(input, "AWG_CPU_S2C")?,
            auto_cpu: input.flag("AWG_AUTO_CPU", true)?,
            sender_c2s,
            sender_s2c,
            priority: input.integer("AWG_RT", 0)?.clamp(0, 50),
            priority_overrides: [
                override_priority(input, "AWG_RT_C2S")?,
                override_priority(input, "AWG_RT_S2C")?,
                override_priority(input, "AWG_RT_TX")?,
            ],
            rps_mask: rps(input)?,
            manually_selected,
        })
    }
}

impl PacketIo {
    pub fn parse(input: &ConfigInput<'_>) -> Result<Self, ConfigError> {
        Ok(Self {
            socket_buffer: socket_buffer(input)?,
            batch_wait: batch_wait(input)?,
            spin: spin(input)?,
            busy_poll_us: nonnegative("AWG_BUSY_POLL", input.integer("AWG_BUSY_POLL", 0)?)?,
            tx_min: nonnegative("AWG_TX_MIN", input.integer("AWG_TX_MIN", 8)?)?,
            tx_slots: input.integer("AWG_TX_SLOTS", 4)?.clamp(2, 8),
            no_gro: input.integer("AWG_NO_GRO", 0)? != 0,
            no_gso: input.integer("AWG_NO_GSO", 0)? != 0,
            no_df: input.integer("AWG_NO_DF", 0)? != 0,
        })
    }
}

impl PerformanceConfig {
    pub fn parse(input: &ConfigInput<'_>) -> Result<Self, ConfigError> {
        Ok(Self {
            scheduling: Scheduling::parse(input)?,
            io: PacketIo::parse(input)?,
        })
    }

    /// Resolve only the initial receive-buffer and batching defaults.
    /// Full affinity, privilege, real-time and spin arbitration is deferred.
    pub fn io_defaults(self, hardware: HardwareFacts, mode: Mode) -> IoDefaults {
        let strong = hardware.strong();
        let receive_buffer_ceiling = match self.io.socket_buffer {
            AutomaticValue::Auto => DEFAULT_BUFFER_BYTES,
            AutomaticValue::Fixed(bytes) => bytes,
        };
        let adaptive = self.io.socket_buffer == AutomaticValue::Auto && !strong;
        let batch_wait_us = match self.io.batch_wait {
            AutomaticValue::Fixed(us) => us,
            AutomaticValue::Auto
                if strong
                    && self.scheduling.auto_cpu
                    && mode == Mode::Normal
                    && self.io.spin == AutomaticValue::Fixed(0) =>
            {
                300
            }
            AutomaticValue::Auto => 0,
        };
        IoDefaults {
            receive_buffer_ceiling,
            receive_buffer_adaptive: adaptive,
            batch_wait_us,
        }
    }
}
