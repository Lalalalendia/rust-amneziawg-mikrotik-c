use zeroize::{Zeroize, Zeroizing};

use super::profile::{Conversion, FrameError, MAX_FRAME, Material, WireProfile, rewrite};
use crate::config::number::NumberRange;
use crate::crypto::entropy::{EntropyUnavailable, fill_system_random};
use crate::protocol::native::{MessageKind, NativeMessage};

const COMBINED_PAD_MAX: usize = 64;
const DRAW_BYTES: usize = 8;

fn draw_and_pad(
    range: NumberRange,
    padding: &mut [u8],
    source: impl FnOnce(&mut [u8]) -> Result<(), EntropyUnavailable>,
) -> Result<u32, FrameError> {
    let mut scratch = Zeroizing::new([0; DRAW_BYTES + COMBINED_PAD_MAX]);
    let bytes = scratch
        .get_mut(..DRAW_BYTES + padding.len())
        .ok_or(FrameError::Size)?;
    // No caller-owned bytes are changed until the entire request succeeds.
    source(bytes).map_err(|_| FrameError::Entropy)?;
    let (sample, pad) = bytes.split_at(DRAW_BYTES);
    let sample = u64::from_le_bytes(sample.try_into().map_err(|_| FrameError::Size)?);
    let span = u64::from(range.high) - u64::from(range.low) + 1;
    let word = range.low + u32::try_from(sample % span).map_err(|_| FrameError::Profile)?;
    padding.copy_from_slice(pad);
    Ok(word)
}

fn draw(span: u64) -> Result<u64, FrameError> {
    if span <= 1 {
        return Ok(0);
    }
    let mut bytes = [0; 8];
    fill_system_random(&mut bytes).map_err(|_| FrameError::Entropy)?;
    Ok(u64::from_le_bytes(bytes) % span)
}

impl WireProfile {
    /// Try a length-preserving transport rewrite in the caller's owned slot.
    /// On false or error the bytes are unchanged; use encode for other frames.
    /// Structural admission is not authentication.
    pub fn try_encode_transport_in_place(&self, native: &mut [u8]) -> Result<bool, FrameError> {
        let Some(word) = self.fixed_transport_word() else {
            return Ok(false);
        };
        let message =
            NativeMessage::parse(native, MAX_FRAME).map_err(|_| FrameError::InvalidNative)?;
        if message.kind() != MessageKind::Transport {
            return Ok(false);
        }
        native[..4].copy_from_slice(&word.to_le_bytes());
        Ok(true)
    }

    /// Convert one admitted native message into caller-owned storage. Limit
    /// output.len() to the path budget. Random tails never exceed the window.
    pub fn encode(
        &self,
        native: &[u8],
        output: &mut [u8],
        udp_window: usize,
    ) -> Result<Conversion, FrameError> {
        let message =
            NativeMessage::parse(native, MAX_FRAME).map_err(|_| FrameError::InvalidNative)?;
        self.encode_admitted(&message, output, udp_window, self.outgoing.as_ref())
    }

    pub(super) fn encode_admitted(
        &self,
        message: &NativeMessage<'_>,
        output: &mut [u8],
        udp_window: usize,
        mac_key: Option<&Material>,
    ) -> Result<Conversion, FrameError> {
        let native = message.as_bytes();
        let kind = message.kind();
        if kind == MessageKind::Cookie && self.disable_cookies {
            return Err(FrameError::CookiesDisabled);
        }
        let index = usize::try_from(kind.type_word() - 1).map_err(|_| FrameError::Profile)?;
        let prefix = self.padding[index];
        let base = prefix + native.len();
        let capacity = MAX_FRAME.min(output.len());
        if base > capacity {
            return Err(FrameError::Size);
        }
        let range = self.headers[index];
        let span = u64::from(range.high) - u64::from(range.low) + 1;
        if kind == MessageKind::Transport && span > 1 && (1..=COMBINED_PAD_MAX).contains(&prefix) {
            return self.encode_combined_transport(
                native,
                &mut output[..base],
                prefix,
                range,
                mac_key,
            );
        }
        let word = range.low + u32::try_from(draw(span)?).map_err(|_| FrameError::Profile)?;
        let tail = if self.trailers && kind != MessageKind::Transport {
            let room = udp_window.min(capacity).saturating_sub(base);
            usize::try_from(draw(u64::try_from(room).map_err(|_| FrameError::Size)?)?)
                .map_err(|_| FrameError::Size)?
        } else {
            0
        };
        let length = base + tail;
        let packet = &mut output[..length];
        let (padding, rest) = packet.split_at_mut(prefix);
        let (body, trailer) = rest.split_at_mut(native.len());
        if randomize(padding)
            .and_then(|()| randomize(trailer))
            .is_err()
        {
            packet.zeroize();
            return Err(FrameError::Entropy);
        }
        body.copy_from_slice(native);
        rewrite(body, kind, word, mac_key);
        if let Err(error) = self.crypt(padding, kind, body) {
            packet.zeroize();
            return Err(error);
        }
        Ok(Conversion {
            kind,
            length,
            prelude_required: kind == MessageKind::Initiation && self.prelude,
        })
    }

    fn encode_combined_transport(
        &self,
        native: &[u8],
        packet: &mut [u8],
        prefix: usize,
        range: NumberRange,
        mac_key: Option<&Material>,
    ) -> Result<Conversion, FrameError> {
        let kind = MessageKind::Transport;
        let (padding, body) = packet.split_at_mut(prefix);
        let word = draw_and_pad(range, padding, fill_system_random)?;
        body.copy_from_slice(native);
        rewrite(body, kind, word, mac_key);
        if let Err(error) = self.crypt(padding, kind, body) {
            packet.zeroize();
            return Err(error);
        }
        Ok(Conversion {
            kind,
            length: packet.len(),
            prelude_required: false,
        })
    }
}

fn randomize(bytes: &mut [u8]) -> Result<(), FrameError> {
    if !bytes.is_empty() {
        fill_system_random(bytes).map_err(|_| FrameError::Entropy)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
