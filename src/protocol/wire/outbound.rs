use zeroize::Zeroize;

use super::profile::{Conversion, FrameError, MAX_FRAME, WireProfile, rewrite};
use crate::crypto::entropy::fill_system_random;
use crate::protocol::native::{MessageKind, NativeMessage};

fn draw(span: u64) -> Result<u64, FrameError> {
    if span <= 1 {
        return Ok(0);
    }
    let mut bytes = [0; 8];
    fill_system_random(&mut bytes).map_err(|_| FrameError::Entropy)?;
    Ok(u64::from_le_bytes(bytes) % span)
}

impl WireProfile {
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
        rewrite(body, kind, word, self.outgoing.as_ref());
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
}

fn randomize(bytes: &mut [u8]) -> Result<(), FrameError> {
    if !bytes.is_empty() {
        fill_system_random(bytes).map_err(|_| FrameError::Entropy)?;
    }
    Ok(())
}
