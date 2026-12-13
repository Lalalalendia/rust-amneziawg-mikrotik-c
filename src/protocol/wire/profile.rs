use zeroize::Zeroizing;

use crate::config::general::Mode;
use crate::config::number::NumberRange;
use crate::config::profile_set::ProfileSet;
use crate::crypto::hash::{blake2s128_mac, blake2s256_parts};
use crate::crypto::stream::apply_at;
use crate::protocol::native::MessageKind;

pub(super) const MAX_FRAME: usize = 1500;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameError {
    Profile,
    InvalidNative,
    UnknownFrame,
    Size,
    CookiesDisabled,
    Entropy,
    Stream,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Conversion {
    pub kind: MessageKind,
    pub length: usize,
    /// The caller must handle the configured prelude separately before sending.
    pub prelude_required: bool,
}

type Material = Zeroizing<[u8; 32]>;

pub struct WireProfile {
    pub(super) headers: [NumberRange; 4],
    pub(super) padding: [usize; 4],
    pub(super) key: Option<Material>,
    pub(super) outgoing: Option<Material>,
    pub(super) incoming: Option<Material>,
    pub(super) trailers: bool,
    pub(super) disable_cookies: bool,
    pub(super) prelude: bool,
}

fn derive(public: &[u8; 32]) -> Option<Material> {
    (*public != [0; 32]).then(|| Zeroizing::new(blake2s256_parts(&[b"mac1----", public])))
}

impl WireProfile {
    /// Index 0 is primary. Indices 1–3 refer to admitted fallback stages.
    /// No implicit selection of a client from a multi-peer server list.
    pub fn new(profiles: &ProfileSet<'_>, mode: Mode, index: usize) -> Result<Self, FrameError> {
        let keys = profiles.keys();
        let primary = profiles.primary();
        let (headers, raw, hp, trailers, templates) = if index == 0 {
            (
                primary.headers,
                primary.padding,
                keys.header_protection.is_some(),
                primary.random_trailers,
                profiles.templates(),
            )
        } else {
            let stage = profiles
                .fallback()
                .stages
                .get(index - 1)
                .and_then(Option::as_ref)
                .ok_or(FrameError::Profile)?;
            (
                stage.headers,
                stage.padding,
                stage.header_protection_requested,
                stage.random_trailers,
                &stage.templates,
            )
        };
        let mut padding = [0; 4];
        for (out, n) in padding.iter_mut().zip(raw) {
            *out = usize::try_from(n).map_err(|_| FrameError::Profile)?;
        }
        let key = if hp {
            let value = keys.header_protection.as_ref().ok_or(FrameError::Profile)?;
            Some(Zeroizing::new(*value.as_bytes()))
        } else {
            None
        };
        let server = derive(keys.server.as_bytes());
        let client = keys.client.as_ref().and_then(|k| derive(k.as_bytes()));
        let (outgoing, incoming) = if mode == Mode::Normal {
            (server, client)
        } else {
            (client, server)
        };
        Ok(Self {
            headers,
            padding,
            key,
            outgoing,
            incoming,
            trailers,
            disable_cookies: primary.disable_cookies,
            prelude: primary.junk_count > 0 || templates.values.iter().any(Option::is_some),
        })
    }

    /// Conservative subset: a transport frame changes only its type word.
    pub(super) fn fixed_transport_word(&self) -> Option<u32> {
        let header = self.headers[3];
        (self.padding[3] == 0
            && self.key.is_none()
            && !self.trailers
            && header.low == header.high)
            .then_some(header.low)
    }

    pub(super) fn crypt(
        &self,
        prefix: &[u8],
        kind: MessageKind,
        body: &mut [u8],
    ) -> Result<(), FrameError> {
        if let Some(key) = &self.key {
            let nonce = prefix.first_chunk::<12>().ok_or(FrameError::Size)?;
            let target = if kind == MessageKind::Transport {
                body.get_mut(..16).ok_or(FrameError::Size)?
            } else {
                body
            };
            apply_at(key, nonce, 0, target).map_err(|_| FrameError::Stream)?;
        }
        Ok(())
    }
}

pub(super) fn mac_offset(kind: MessageKind) -> Option<usize> {
    match kind {
        MessageKind::Initiation => Some(116),
        MessageKind::Response => Some(60),
        _ => None,
    }
}

/// All callers have already validated the native shape for this kind.
pub(super) fn rewrite(body: &mut [u8], kind: MessageKind, word: u32, key: Option<&Material>) {
    body[..4].copy_from_slice(&word.to_le_bytes());
    if let (Some(offset), Some(key)) = (mac_offset(kind), key) {
        let tag = blake2s128_mac(key, &body[..offset]);
        body[offset..offset + 16].copy_from_slice(&tag);
    }
}
