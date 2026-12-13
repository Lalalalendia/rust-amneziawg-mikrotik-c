//! Deterministic recovery decisions driven by observations, without socket I/O.

pub mod rotation;
pub mod watchdog;

use crate::config::endpoint::PortRange;

/// Draw across the ordered ranges. Overlaps carry their original weight.
/// A repeated avoided port permits one redraw, never an unbounded retry.
pub fn pick_port(ports: &[PortRange], avoid: u16, mut draw: impl FnMut() -> u64) -> Option<u16> {
    if ports.is_empty() || ports.len() > 32 {
        return None;
    }
    let mut total = 0u64;
    for range in ports {
        if range.low == 0 || range.high < range.low {
            return None;
        }
        total += u64::from(range.high - range.low) + 1;
    }
    let mut choose = || {
        let mut offset = draw() % total;
        for range in ports {
            let width = u64::from(range.high - range.low) + 1;
            if offset < width {
                return range.low.checked_add(u16::try_from(offset).ok()?);
            }
            offset -= width;
        }
        None
    };
    let port = choose()?;
    if total > 1 && port == avoid {
        choose()
    } else {
        Some(port)
    }
}
