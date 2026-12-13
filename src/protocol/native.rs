//! Borrowed model of native WireGuard message framing.
//! Structural admission is not cryptographic authentication.

use std::fmt;

use crate::buffer::PacketWindow;

pub const INITIATION_BYTES: usize = 148;
pub const RESPONSE_BYTES: usize = 92;
pub const COOKIE_BYTES: usize = 64;
pub const TRANSPORT_MIN_BYTES: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessageKind {
    Initiation,
    Response,
    Cookie,
    Transport,
}

impl MessageKind {
    pub const fn type_word(self) -> u32 {
        match self {
            Self::Initiation => 1,
            Self::Response => 2,
            Self::Cookie => 3,
            Self::Transport => 4,
        }
    }

    fn from_word(word: u32) -> Result<Self, MessageError> {
        match word {
            1 => Ok(Self::Initiation),
            2 => Ok(Self::Response),
            3 => Ok(Self::Cookie),
            4 => Ok(Self::Transport),
            _ => Err(MessageError::UnknownType),
        }
    }

    fn check_length(self, length: usize) -> Result<(), MessageError> {
        let valid = match self {
            Self::Initiation => length == INITIATION_BYTES,
            Self::Response => length == RESPONSE_BYTES,
            Self::Cookie => length == COOKIE_BYTES,
            Self::Transport => length >= TRANSPORT_MIN_BYTES,
        };
        if valid {
            Ok(())
        } else {
            Err(MessageError::WrongLength)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessageError {
    Oversized,
    Truncated,
    UnknownType,
    WrongLength,
}

impl fmt::Display for MessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Oversized => "message exceeds caller limit",
            Self::Truncated => "message header is truncated",
            Self::UnknownType => "unknown native message type",
            Self::WrongLength => "invalid native message length",
        })
    }
}

impl std::error::Error for MessageError {}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum NativeHeader {
    Initiation { sender: u32 },
    Response { sender: u32, receiver: u32 },
    Cookie { receiver: u32 },
    Transport { receiver: u32, counter: u64 },
}

impl NativeHeader {
    pub const fn kind(self) -> MessageKind {
        match self {
            Self::Initiation { .. } => MessageKind::Initiation,
            Self::Response { .. } => MessageKind::Response,
            Self::Cookie { .. } => MessageKind::Cookie,
            Self::Transport { .. } => MessageKind::Transport,
        }
    }
}

impl fmt::Debug for NativeHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeHeader")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

fn read_array<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], MessageError> {
    bytes
        .get(offset..)
        .and_then(|tail| tail.first_chunk::<N>())
        .copied()
        .ok_or(MessageError::Truncated)
}

fn read_header(kind: MessageKind, bytes: &[u8]) -> Result<NativeHeader, MessageError> {
    let index = u32::from_le_bytes(read_array(bytes, 4)?);
    let header = match kind {
        MessageKind::Initiation => NativeHeader::Initiation { sender: index },
        MessageKind::Response => NativeHeader::Response {
            sender: index,
            receiver: u32::from_le_bytes(read_array(bytes, 8)?),
        },
        MessageKind::Cookie => NativeHeader::Cookie { receiver: index },
        MessageKind::Transport => NativeHeader::Transport {
            receiver: index,
            counter: u64::from_le_bytes(read_array(bytes, 8)?),
        },
    };
    Ok(header)
}

/// An immutable structurally admitted view. The input is borrowed, not copied.
/// Indices and counters are untrusted metadata until the native peer verifies
/// the message. This type must never be treated as proof of authentication.
pub struct NativeMessage<'a> {
    bytes: &'a [u8],
    header: NativeHeader,
}

impl fmt::Debug for NativeMessage<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeMessage")
            .field("kind", &self.kind())
            .field("length", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl<'a> NativeMessage<'a> {
    /// Apply a caller-supplied datagram bound before inspecting the header.
    /// No forwarding decision, key access, mutation or allocation is involved.
    pub fn parse(bytes: &'a [u8], max_bytes: usize) -> Result<Self, MessageError> {
        if bytes.len() > max_bytes {
            return Err(MessageError::Oversized);
        }
        let kind = MessageKind::from_word(u32::from_le_bytes(read_array(bytes, 0)?))?;
        kind.check_length(bytes.len())?;
        let header = read_header(kind, bytes)?;
        Ok(Self { bytes, header })
    }

    /// Classify only the active range, using the window's existing limit.
    pub fn parse_window(window: &'a PacketWindow<'_>) -> Result<Self, MessageError> {
        Self::parse(window.as_bytes(), window.max_bytes())
    }

    pub const fn kind(&self) -> MessageKind {
        self.header.kind()
    }

    pub const fn header(&self) -> NativeHeader {
        self.header
    }

    pub const fn as_bytes(&self) -> &'a [u8] {
        self.bytes
    }
}
