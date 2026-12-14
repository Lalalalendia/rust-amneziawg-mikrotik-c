//! Private, single-owner datagram FIFO. One read and at most one write per poll.

use std::io::{self, ErrorKind};
use std::time::{Duration, Instant};

use zeroize::Zeroize;

const MAX_SLOTS: usize = 4096;
const MAX_PAYLOAD: usize = 65_507;
const MAX_SLAB: usize = 16 * 1024 * 1024;

/// Limits for each direction. The extra byte per slot detects a truncated read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub slots: usize,
    pub max_payload: usize,
    pub max_age: Duration,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Receive {
    Idle,
    Backpressure,
    Queued(usize),
    Oversized,
    Failed(ErrorKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transmit {
    Idle,
    Deferred(ErrorKind),
    Sent(usize),
    Expired(usize),
    ShortWrite(usize),
    Failed(ErrorKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Progress {
    pub receive: Receive,
    pub transmit: Transmit,
    pub pending: usize,
    pub pending_bytes: usize,
}

#[derive(Clone, Copy)]
struct Entry<M> {
    length: usize,
    arrival: Instant,
    tag: M,
}

pub(crate) struct Queue<M: Copy = ()> {
    slab: Vec<u8>,
    entries: Vec<Entry<M>>,
    vacant: M,
    stride: usize,
    max_age: Duration,
    head: usize,
    count: usize,
    bytes: usize,
}

fn filled<T: Clone>(size: usize, value: T) -> io::Result<Vec<T>> {
    let mut storage = Vec::new();
    storage
        .try_reserve_exact(size)
        .map_err(|_| ErrorKind::OutOfMemory)?;
    storage.resize(size, value);
    Ok(storage)
}

impl Queue {
    pub(super) fn new(limits: Limits) -> io::Result<Self> {
        Self::with_tag(limits, ())
    }

    pub(super) fn poll(
        &mut self,
        now: Instant,
        read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
        send: impl FnOnce(&[u8]) -> io::Result<usize>,
    ) -> Progress {
        self.poll_tagged(
            now,
            |slot| read(slot).map(|size| (size, ())),
            |packet, ()| send(packet),
        )
    }
}

impl<M: Copy> Queue<M> {
    /// Allocate payload and route metadata once. A vacant tag is never sent;
    /// each successful admission replaces it with the datagram's own tag.
    pub(crate) fn with_tag(limits: Limits, vacant: M) -> io::Result<Self> {
        if !(1..=MAX_SLOTS).contains(&limits.slots)
            || !(1..=MAX_PAYLOAD).contains(&limits.max_payload)
            || limits.max_age.is_zero()
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let stride = limits.max_payload + 1;
        let size = stride
            .checked_mul(limits.slots)
            .filter(|n| *n <= MAX_SLAB)
            .ok_or(ErrorKind::InvalidInput)?;
        let entry = Entry {
            length: 0,
            arrival: Instant::now(),
            tag: vacant,
        };
        Ok(Self {
            slab: filled(size, 0)?,
            entries: filled(limits.slots, entry)?,
            vacant,
            stride,
            max_age: limits.max_age,
            head: 0,
            count: 0,
            bytes: 0,
        })
    }

    /// Reuse storage after a remote change. The kernel queues are separate.
    pub(crate) fn discard(&mut self) -> usize {
        let discarded = self.count;
        if discarded != 0 {
            self.slab.as_mut_slice().zeroize();
            for entry in &mut self.entries {
                entry.length = 0;
                entry.tag = self.vacant;
            }
            self.head = 0;
            self.count = 0;
            self.bytes = 0;
        }
        discarded
    }

    pub(crate) fn receive(
        &mut self,
        now: Instant,
        read: impl FnOnce(&mut [u8]) -> io::Result<(usize, M)>,
    ) -> Receive {
        if self.count == self.entries.len() {
            return Receive::Backpressure;
        }
        let tail = (self.head + self.count) % self.entries.len();
        let start = tail * self.stride;
        let slot = &mut self.slab[start..start + self.stride];
        match read(slot) {
            Ok((length, tag)) if length < self.stride => {
                self.entries[tail] = Entry {
                    length,
                    arrival: now,
                    tag,
                };
                self.count += 1;
                self.bytes += length;
                Receive::Queued(length)
            }
            Ok(_) => {
                slot.zeroize();
                Receive::Oversized
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => Receive::Idle,
            Err(error) => {
                slot.zeroize();
                Receive::Failed(error.kind())
            }
        }
    }

    pub(crate) fn transmit(
        &mut self,
        now: Instant,
        send: impl FnOnce(&[u8], M) -> io::Result<usize>,
    ) -> Transmit {
        if self.count == 0 {
            return Transmit::Idle;
        }
        let Entry {
            length,
            arrival,
            tag,
        } = self.entries[self.head];
        let start = self.head * self.stride;
        let packet = &mut self.slab[start..start + length];
        let outcome = if now.saturating_duration_since(arrival) >= self.max_age {
            Transmit::Expired(length)
        } else {
            match send(packet, tag) {
                Ok(n) if n == length => Transmit::Sent(n),
                Ok(n) => Transmit::ShortWrite(n),
                Err(error) => match error.kind() {
                    ErrorKind::WouldBlock | ErrorKind::Interrupted | ErrorKind::TimedOut => {
                        return Transmit::Deferred(error.kind());
                    }
                    kind => Transmit::Failed(kind),
                },
            }
        };
        packet.zeroize();
        self.entries[self.head].length = 0;
        self.entries[self.head].tag = self.vacant;
        self.head = (self.head + 1) % self.entries.len();
        self.count -= 1;
        self.bytes -= length;
        outcome
    }

    pub(crate) const fn pending(&self) -> (usize, usize) {
        (self.count, self.bytes)
    }

    /// The retry callback receives the original bytes and immutable tag.
    /// The caller must revalidate that tag before every actual send.
    /// A stale route can return PermissionDenied to retire only its packet.
    pub(super) fn poll_tagged(
        &mut self,
        now: Instant,
        read: impl FnOnce(&mut [u8]) -> io::Result<(usize, M)>,
        send: impl FnOnce(&[u8], M) -> io::Result<usize>,
    ) -> Progress {
        Progress {
            receive: self.receive(now, read),
            transmit: self.transmit(now, send),
            pending: self.count,
            pending_bytes: self.bytes,
        }
    }
}

impl<M: Copy> Drop for Queue<M> {
    fn drop(&mut self) {
        self.slab.zeroize();
    }
}

#[cfg(test)]
mod tests;
