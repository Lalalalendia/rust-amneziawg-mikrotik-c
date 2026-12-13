use zeroize::{Zeroize, Zeroizing};

use super::profile::{Conversion, FrameError, MAX_FRAME, WireProfile, mac_offset, rewrite};
use crate::crypto::hash::verify_blake2s128;
use crate::crypto::stream::keystream_at;
use crate::protocol::native::{
    COOKIE_BYTES, INITIATION_BYTES, MessageKind, RESPONSE_BYTES, TRANSPORT_MIN_BYTES,
};

const SHAPES: [(MessageKind, usize); 4] = [
    (MessageKind::Initiation, INITIATION_BYTES),
    (MessageKind::Response, RESPONSE_BYTES),
    (MessageKind::Cookie, COOKIE_BYTES),
    (MessageKind::Transport, TRANSPORT_MIN_BYTES),
];

#[derive(Clone, Copy)]
struct Match {
    kind: MessageKind,
    start: usize,
    length: usize,
}

fn word(bytes: &[u8]) -> Option<u32> {
    bytes.first_chunk().copied().map(u32::from_le_bytes)
}

impl WireProfile {
    fn type_mask(&self, wire: &[u8]) -> Result<u32, FrameError> {
        let Some(key) = &self.key else { return Ok(0) };
        let nonce = wire.first_chunk().ok_or(FrameError::UnknownFrame)?;
        let mut bytes = [0; 4];
        keystream_at(key, nonce, 0, &mut bytes).map_err(|_| FrameError::Stream)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn confirms(&self, wire: &[u8], candidate: Match) -> Result<bool, FrameError> {
        let Some(offset) = mac_offset(candidate.kind) else {
            return Ok(true);
        };
        let Some(key) = &self.incoming else {
            return Ok(true);
        };
        let mut scratch = Zeroizing::new([0; INITIATION_BYTES]);
        let body = &mut scratch[..candidate.length];
        let (prefix, rest) = wire.split_at(candidate.start);
        body.copy_from_slice(&rest[..candidate.length]);
        self.crypt(prefix, candidate.kind, body)?;
        Ok(verify_blake2s128(
            key,
            &body[..offset],
            &body[offset..offset + 16],
        ))
    }

    fn identify(&self, wire: &[u8]) -> Result<Match, FrameError> {
        let h4 = self.headers[3];
        if self.padding[3] == 0
            && h4.low == 4
            && h4.high == 4
            && wire.len() >= TRANSPORT_MIN_BYTES
            && word(wire) == Some(4)
        {
            return Ok(Match {
                kind: MessageKind::Transport,
                start: 0,
                length: wire.len(),
            });
        }
        let mask = self.type_mask(wire)?;
        let mut fallback = None;
        for (index, (kind, minimum)) in SHAPES.into_iter().enumerate() {
            let start = self.padding[index];
            let Some(body) = wire.get(start..) else {
                continue;
            };
            let transport = kind == MessageKind::Transport;
            if body.len() < minimum || (!transport && !self.trailers && body.len() != minimum) {
                continue;
            }
            let h = self.headers[index];
            let header = word(body).ok_or(FrameError::UnknownFrame)? ^ mask;
            if !(h.low..=h.high).contains(&header) {
                continue;
            }
            let length = if transport { body.len() } else { minimum };
            let candidate = Match {
                kind,
                start,
                length,
            };
            if !self.trailers || self.confirms(wire, candidate)? {
                return Ok(candidate);
            }
            // Reference fallback: a response takes priority over an initiation.
            // Neither is trusted as proof of a peer's identity.
            fallback = Some(candidate);
        }
        fallback.ok_or(FrameError::UnknownFrame)
    }

    /// Try the same length-preserving transport rewrite as decode. The
    /// existing classifier decides the kind, including ambiguous shapes.
    /// False or error leaves the bytes unchanged; never bypass the slow path.
    pub fn try_decode_transport_in_place(&self, wire: &mut [u8]) -> Result<bool, FrameError> {
        if self.fixed_transport_word().is_none() {
            return Ok(false);
        }
        if wire.len() > MAX_FRAME {
            return Err(FrameError::Size);
        }
        let candidate = self.identify(wire)?;
        if candidate.kind != MessageKind::Transport
            || candidate.start != 0
            || candidate.length != wire.len()
        {
            return Ok(false);
        }
        wire[..4].copy_from_slice(&MessageKind::Transport.type_word().to_le_bytes());
        Ok(true)
    }

    /// Reject unrecognized shapes. The native peer is responsible for validation.
    pub fn decode(&self, wire: &[u8], output: &mut [u8]) -> Result<Conversion, FrameError> {
        if wire.len() > MAX_FRAME {
            return Err(FrameError::Size);
        }
        let Match {
            kind,
            start,
            length,
        } = self.identify(wire)?;
        let body = output.get_mut(..length).ok_or(FrameError::Size)?;
        let (prefix, rest) = wire.split_at(start);
        body.copy_from_slice(&rest[..length]);
        if let Err(error) = self.crypt(prefix, kind, body) {
            body.zeroize();
            return Err(error);
        }
        rewrite(body, kind, kind.type_word(), self.incoming.as_ref());
        Ok(Conversion {
            kind,
            length,
            prelude_required: false,
        })
    }
}
