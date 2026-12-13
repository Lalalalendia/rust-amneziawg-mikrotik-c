//! Pure cross-field checks. Successful validation does not start a runtime.

use super::error::{ConfigError, ErrorKind};
use super::fallback::{FIELDS, FallbackChain};
use super::number::NumberRange;
use super::profile::ProfileNumbers;

const PRIMARY_PADDING: [&str; 4] = ["AWG_S1", "AWG_S2", "AWG_S3", "AWG_S4"];
const PRIMARY_HEADERS: [&str; 4] = ["AWG_H1", "AWG_H2", "AWG_H3", "AWG_H4"];
const PADDING_LIMITS: [i32; 4] = [1352, 1408, 1436, 256];
const MIN_PROTECTED_PADDING: i32 = 12;

/// Explicit admission budget, not a measured default for any router.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JunkBudget {
    pub max_packets: u32,
    pub max_datagram_bytes: u32,
    pub max_total_bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct JunkAllocation {
    pub payload_bytes: u64,
    pub length_table_bytes: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProfileSummary {
    pub profile_count: u8,
    pub maximum_s4: u16,
    pub junk: JunkAllocation,
}

fn bounds(field: &'static str) -> ConfigError {
    ConfigError::new(field, ErrorKind::OutOfRange)
}

fn nonnegative(field: &'static str, value: i32) -> Result<u32, ConfigError> {
    u32::try_from(value).map_err(|_| bounds(field))
}

fn junk_allocation(
    primary: &ProfileNumbers,
    budget: JunkBudget,
) -> Result<JunkAllocation, ConfigError> {
    let count = nonnegative("AWG_JC", primary.junk_count)?;
    let min = nonnegative("AWG_JMIN", primary.junk_min)?;
    let max = nonnegative("AWG_JMAX", primary.junk_max)?;
    if count > 0 && min > max {
        return Err(bounds("AWG_JMIN"));
    }
    if count == 0 || max == 0 {
        return Ok(JunkAllocation::default());
    }
    if count > budget.max_packets {
        return Err(bounds("AWG_JC"));
    }
    if max > budget.max_datagram_bytes {
        return Err(bounds("AWG_JMAX"));
    }
    let payload_bytes = u64::from(count) * u64::from(max);
    // The prospective length table stores one u32 per packet.
    let length_table_bytes = u64::from(count) * 4;
    let total = payload_bytes
        .checked_add(length_table_bytes)
        .ok_or_else(|| bounds("AWG_JC"))?;
    if total > budget.max_total_bytes || usize::try_from(total).is_err() {
        return Err(bounds("AWG_JC"));
    }
    Ok(JunkAllocation {
        payload_bytes,
        length_table_bytes,
    })
}

fn validate_padding(
    padding: [i32; 4],
    fields: [&'static str; 4],
    header_protection: bool,
) -> Result<u16, ConfigError> {
    let min = if header_protection {
        MIN_PROTECTED_PADDING
    } else {
        0
    };
    for ((value, max), field) in padding.into_iter().zip(PADDING_LIMITS).zip(fields) {
        if !(min..=max).contains(&value) {
            return Err(bounds(field));
        }
    }
    u16::try_from(padding[3]).map_err(|_| bounds(fields[3]))
}

fn overlaps(left: NumberRange, right: NumberRange) -> bool {
    left.low <= right.high && right.low <= left.high
}

fn validate_headers(
    headers: [NumberRange; 4],
    fields: [&'static str; 4],
) -> Result<(), ConfigError> {
    for (index, current) in headers.into_iter().enumerate() {
        if current.low > current.high {
            return Err(bounds(fields[index]));
        }
        if headers[..index]
            .iter()
            .any(|previous| overlaps(*previous, current))
        {
            return Err(ConfigError::new(fields[index], ErrorKind::Invalid));
        }
    }
    Ok(())
}

/// Check raw parsed profiles and return their bounded layout requirements.
/// The caller supplies whether a nonzero header key exists and a junk budget.
/// CPS, key lifecycle, runtime resources and hardware scheduling are separate.
pub fn validate_profiles(
    primary: &ProfileNumbers,
    chain: &FallbackChain<'_>,
    has_header_key: bool,
    budget: JunkBudget,
) -> Result<ProfileSummary, ConfigError> {
    let junk = junk_allocation(primary, budget)?;
    let mut maximum_s4 = validate_padding(primary.padding, PRIMARY_PADDING, has_header_key)?;
    validate_headers(primary.headers, PRIMARY_HEADERS)?;
    let mut profile_count = 1;
    let mut first_gap = None;
    for (stage, fields) in chain.stages.iter().zip(FIELDS) {
        let Some(profile) = stage else {
            first_gap.get_or_insert(fields.headers[0]);
            continue;
        };
        if let Some(missing) = first_gap {
            return Err(ConfigError::new(missing, ErrorKind::Missing));
        }
        if profile.header_protection_requested && !has_header_key {
            return Err(ConfigError::new(
                fields.header_protection,
                ErrorKind::Missing,
            ));
        }
        let s4 = validate_padding(
            profile.padding,
            fields.padding,
            profile.header_protection_requested,
        )?;
        validate_headers(profile.headers, fields.headers)?;
        maximum_s4 = maximum_s4.max(s4);
        profile_count += 1;
    }
    Ok(ProfileSummary {
        profile_count,
        maximum_s4,
        junk,
    })
}
