//! Offline rendering of validated templates into caller-owned storage.
//! Time, counter and entropy are caller inputs; this module has no I/O.

use std::fmt;

use super::cps::{CompiledTemplate, Segment};

const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &[u8] = b"0123456789";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RenderContext {
    pub timestamp: u32,
    pub counter: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenderError {
    BufferTooSmall,
    EntropyUnavailable,
    EntropyBudgetExceeded,
    InvalidTemplate,
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BufferTooSmall => "template output buffer too small",
            Self::EntropyUnavailable => "template entropy unavailable",
            Self::EntropyBudgetExceeded => "template entropy budget exhausted",
            Self::InvalidTemplate => "invalid compiled template",
        })
    }
}

impl std::error::Error for RenderError {}

fn nibble(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn write_static(hex: &str, output: &mut [u8]) -> Result<(), RenderError> {
    for (pair, byte) in hex.as_bytes().chunks_exact(2).zip(output) {
        let high = nibble(pair[0]).ok_or(RenderError::InvalidTemplate)?;
        let low = nibble(pair[1]).ok_or(RenderError::InvalidTemplate)?;
        *byte = (high << 4) | low;
    }
    Ok(())
}

fn write_symbols<E>(
    output: &mut [u8],
    alphabet: &[u8],
    fill: &mut impl FnMut(&mut [u8]) -> Result<(), E>,
) -> Result<(), RenderError> {
    let limit = 256 - 256 % alphabet.len();
    let mut written = 0;
    let mut pool = [0; 64];
    // Bound attempts even if a supplied source never produces usable bytes.
    let max_batches = output.len().div_ceil(pool.len()) * 4 + 8;
    for _ in 0..max_batches {
        fill(&mut pool).map_err(|_| RenderError::EntropyUnavailable)?;
        for byte in pool {
            let index = usize::from(byte);
            if index < limit {
                output[written] = alphabet[index % alphabet.len()];
                written += 1;
                if written == output.len() {
                    return Ok(());
                }
            }
        }
    }
    Err(RenderError::EntropyBudgetExceeded)
}

fn write_segments<E>(
    template: &CompiledTemplate<'_>,
    context: RenderContext,
    mut output: &mut [u8],
    fill: &mut impl FnMut(&mut [u8]) -> Result<(), E>,
) -> Result<(), RenderError> {
    for segment in template.segments() {
        let (destination, rest) = output.split_at_mut(segment.output_bytes());
        match *segment {
            Segment::Empty => {}
            Segment::StaticHex(hex) => write_static(hex, destination)?,
            Segment::RandomBytes(_) => {
                fill(destination).map_err(|_| RenderError::EntropyUnavailable)?;
            }
            Segment::RandomLetters(_) => write_symbols(destination, LETTERS, fill)?,
            Segment::RandomDigits(_) => write_symbols(destination, DIGITS, fill)?,
            Segment::Zeros(_) => destination.fill(0),
            Segment::Timestamp => destination.copy_from_slice(&context.timestamp.to_be_bytes()),
            Segment::Counter => destination.copy_from_slice(&context.counter.to_le_bytes()),
        }
        output = rest;
    }
    Ok(())
}

/// Reject short storage before writing. Clear the intended output region on
/// any source failure, preserve bytes beyond that region. A supplied entropy
/// source is not authenticated by this API; production integration is separate.
pub fn render_into<E>(
    template: &CompiledTemplate<'_>,
    context: RenderContext,
    output: &mut [u8],
    mut fill: impl FnMut(&mut [u8]) -> Result<(), E>,
) -> Result<usize, RenderError> {
    let length = template.shape().output_bytes;
    let destination = output
        .get_mut(..length)
        .ok_or(RenderError::BufferTooSmall)?;
    if let Err(error) = write_segments(template, context, destination, &mut fill) {
        destination.fill(0);
        return Err(error);
    }
    Ok(length)
}
