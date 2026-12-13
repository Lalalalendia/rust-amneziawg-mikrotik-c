//! Bounded active windows over caller-owned initialized byte storage.
//! No allocator, networking, protocol decisions or ownership of storage.

use std::fmt;

use zeroize::Zeroize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BufferError {
    InvalidLayout,
    LimitExceeded,
    InsufficientSpace,
    InvalidTrim,
}

impl fmt::Display for BufferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLayout => "invalid buffer window",
            Self::LimitExceeded => "active window exceeds caller limit",
            Self::InsufficientSpace => "insufficient backing storage",
            Self::InvalidTrim => "trim exceeds active window",
        })
    }
}

impl std::error::Error for BufferError {}

/// An active byte range within borrowed, initialized storage. Private offsets
/// maintain the invariant start <= end <= storage.len() and len <= max_bytes.
/// Physical headroom and tailroom are distinct from the caller's size budget.
pub struct PacketWindow<'a> {
    storage: &'a mut [u8],
    start: usize,
    end: usize,
    max_bytes: usize,
}

impl fmt::Debug for PacketWindow<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PacketWindow")
            .field("length", &self.len())
            .field("headroom", &self.headroom())
            .field("tailroom", &self.tailroom())
            .field("max_bytes", &self.max_bytes)
            .finish_non_exhaustive()
    }
}

impl<'a> PacketWindow<'a> {
    /// Borrow an existing initialized range without copying it.
    pub fn new(
        storage: &'a mut [u8],
        start: usize,
        length: usize,
        max_bytes: usize,
    ) -> Result<Self, BufferError> {
        let end = start
            .checked_add(length)
            .filter(|end| *end <= storage.len())
            .ok_or(BufferError::InvalidLayout)?;
        if length > max_bytes {
            return Err(BufferError::LimitExceeded);
        }
        Ok(Self {
            storage,
            start,
            end,
            max_bytes,
        })
    }

    pub const fn len(&self) -> usize {
        self.end - self.start
    }

    pub const fn is_empty(&self) -> bool {
        self.start == self.end
    }

    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Physical space before the active range, not necessarily usable budget.
    pub const fn headroom(&self) -> usize {
        self.start
    }

    /// Physical space after the active range, not necessarily usable budget.
    pub const fn tailroom(&self) -> usize {
        self.storage.len() - self.end
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.storage[self.start..self.end]
    }

    pub fn as_mut_bytes(&mut self) -> &mut [u8] {
        &mut self.storage[self.start..self.end]
    }

    fn check_growth(&self, count: usize) -> Result<(), BufferError> {
        if count > self.max_bytes - self.len() {
            Err(BufferError::LimitExceeded)
        } else {
            Ok(())
        }
    }

    /// Copy only the supplied prefix. No existing active byte is moved.
    /// On failure, neither the backing bytes nor the active range changes.
    pub fn prepend(&mut self, prefix: &[u8]) -> Result<(), BufferError> {
        self.check_growth(prefix.len())?;
        let start = self
            .start
            .checked_sub(prefix.len())
            .ok_or(BufferError::InsufficientSpace)?;
        self.storage[start..self.start].copy_from_slice(prefix);
        self.start = start;
        Ok(())
    }

    /// Copy only the supplied suffix. No existing active byte is moved.
    pub fn append(&mut self, suffix: &[u8]) -> Result<(), BufferError> {
        self.check_growth(suffix.len())?;
        let end = self
            .end
            .checked_add(suffix.len())
            .filter(|end| *end <= self.storage.len())
            .ok_or(BufferError::InsufficientSpace)?;
        self.storage[self.end..end].copy_from_slice(suffix);
        self.end = end;
        Ok(())
    }

    /// Clear all backing storage, including removed and inactive bytes, then
    /// start a new empty window. Preserve the existing active-size budget.
    ///
    /// An invalid offset is rejected before clearing or changing the range.
    /// This clears the borrowed storage, not external copies or OS buffers.
    pub fn reset_for_reuse(&mut self, start: usize) -> Result<(), BufferError> {
        if start > self.storage.len() {
            return Err(BufferError::InvalidLayout);
        }
        self.storage.zeroize();
        self.start = start;
        self.end = start;
        Ok(())
    }

    /// Remove bytes from the active view without moving or erasing storage.
    pub fn trim_front(&mut self, count: usize) -> Result<(), BufferError> {
        if count > self.len() {
            return Err(BufferError::InvalidTrim);
        }
        self.start += count;
        Ok(())
    }

    /// Remove bytes from the active view without moving or erasing storage.
    pub fn trim_back(&mut self, count: usize) -> Result<(), BufferError> {
        if count > self.len() {
            return Err(BufferError::InvalidTrim);
        }
        self.end -= count;
        Ok(())
    }
}
