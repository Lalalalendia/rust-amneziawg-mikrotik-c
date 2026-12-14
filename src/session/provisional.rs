//! Bounded provisional initiation routes, not admitted peer sessions.
//! No native identity is known when the candidate is first observed.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::{SessionError, next_owner, valid};
use crate::protocol::native::{INITIATION_BYTES, NativeHeader, NativeMessage};

const CAPACITY: usize = 256;
const PROBES: usize = 4;
const WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Candidate {
    pub profile: u8,
    pub address: SocketAddr,
}

/// A candidate token is correlation metadata, never a session ticket.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Token {
    owner: usize,
    slot: usize,
    generation: u64,
}

/// Correlated routing metadata after a complete response send. This is
/// neither an authenticated binding nor permission to send transport.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Reply {
    pub(crate) peer: u8,
    pub(crate) server: u32,
}

struct Entry {
    token: Token,
    client: u32,
    candidate: Candidate,
    expected_peer: Option<u8>,
    opened_at: Instant,
    reply: Option<Reply>,
    native: Zeroizing<[u8; INITIATION_BYTES]>,
}

impl Entry {
    fn expired(&self, now: Instant) -> bool {
        now >= self.opened_at && now.duration_since(self.opened_at) >= WAIT
    }

    fn current(&self, now: Instant) -> bool {
        now >= self.opened_at && !self.expired(now)
    }
}

/// Preflight and publication are separated by an exclusive borrow.
/// A dropped reservation has not changed the table or its generation.
pub(crate) struct Reservation<'a> {
    table: &'a mut Provisional,
    token: Token,
    fresh: Option<Entry>,
}

impl Reservation<'_> {
    pub(crate) fn commit(self) -> Token {
        if let Some(entry) = self.fresh {
            self.table.generation = self.token.generation;
            self.table.slots[self.token.slot] = Some(entry);
        }
        self.token
    }
}

/// The caller can send the checked response while this entry is exclusively
/// borrowed. No publication occurs unless it explicitly commits.
pub(crate) struct ReplyReservation<'a> {
    entry: &'a mut Entry,
    reply: Reply,
}

impl ReplyReservation<'_> {
    pub(crate) fn commit(self) {
        self.entry.reply = Some(self.reply);
    }
}

pub(crate) struct Provisional {
    owner: usize,
    generation: u64,
    slots: Vec<Option<Entry>>,
}

fn bucket(client: u32) -> usize {
    usize::from(client.to_le_bytes()[0])
}

impl Provisional {
    pub(crate) fn new() -> Result<Self, SessionError> {
        let owner = next_owner()?;
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(CAPACITY)
            .map_err(|_| SessionError::Capacity)?;
        slots.resize_with(CAPACITY, || None);
        Ok(Self {
            owner,
            generation: 0,
            slots,
        })
    }

    /// The original C session table probes four slots and may evict. For
    /// unknown initiators use a separate fixed table and refuse eviction.
    fn probe(&self, client: u32, now: Instant) -> Result<usize, SessionError> {
        let mut free = None;
        for offset in 0..PROBES {
            let slot = (bucket(client) + offset) & (CAPACITY - 1);
            match self.slots[slot].as_ref() {
                Some(entry) if !entry.expired(now) => {
                    if entry.client == client {
                        return Ok(slot);
                    }
                }
                _ if free.is_none() => free = Some(slot),
                _ => {}
            }
        }
        free.ok_or(SessionError::Capacity)
    }

    fn existing(
        &self,
        slot: usize,
        candidate: Candidate,
        expected_peer: Option<u8>,
        native: &NativeMessage<'_>,
        now: Instant,
    ) -> Result<Option<Token>, SessionError> {
        let Some(entry) = self.slots[slot].as_ref().filter(|e| !e.expired(now)) else {
            return Ok(None);
        };
        if !entry.current(now) {
            return Err(SessionError::Stale);
        }
        if entry.candidate != candidate
            || entry.expected_peer != expected_peer
            || &entry.native[..] != native.as_bytes()
        {
            return Err(SessionError::Ownership);
        }
        // An exact retransmission keeps the original deadline.
        Ok(Some(entry.token))
    }

    pub(crate) fn reserve(
        &mut self,
        candidate: Candidate,
        native: &NativeMessage<'_>,
        now: Instant,
    ) -> Result<Reservation<'_>, SessionError> {
        self.reserve_inner(candidate, None, native, now)
    }

    /// A separate native-initiated owner knows the intended recipient,
    /// not an authenticated external sender.
    pub(crate) fn reserve_known(
        &mut self,
        candidate: Candidate,
        peer: u8,
        native: &NativeMessage<'_>,
        now: Instant,
    ) -> Result<Reservation<'_>, SessionError> {
        self.reserve_inner(candidate, Some(peer), native, now)
    }

    fn reserve_inner(
        &mut self,
        candidate: Candidate,
        expected_peer: Option<u8>,
        native: &NativeMessage<'_>,
        now: Instant,
    ) -> Result<Reservation<'_>, SessionError> {
        let NativeHeader::Initiation { sender } = native.header() else {
            return Err(SessionError::Invalid);
        };
        if sender == 0 || candidate.profile >= 4 || !valid(candidate.address) {
            return Err(SessionError::Invalid);
        }
        let slot = self.probe(sender, now)?;
        let previous = self.existing(slot, candidate, expected_peer, native, now)?;
        let (token, fresh) = if let Some(token) = previous {
            (token, None)
        } else {
            let generation = self
                .generation
                .checked_add(1)
                .ok_or(SessionError::GenerationExhausted)?;
            let token = Token {
                owner: self.owner,
                slot,
                generation,
            };
            let entry = Entry {
                token,
                client: sender,
                candidate,
                expected_peer,
                opened_at: now,
                reply: None,
                native: Zeroizing::new(
                    native
                        .as_bytes()
                        .try_into()
                        .map_err(|_| SessionError::Invalid)?,
                ),
            };
            (token, Some(entry))
        };
        Ok(Reservation {
            table: self,
            token,
            fresh,
        })
    }

    pub(crate) fn capture(&self, client: u32, now: Instant) -> Option<Token> {
        if client == 0 {
            return None;
        }
        let entry = self.slots[self.probe(client, now).ok()?].as_ref()?;
        (entry.client == client && entry.current(now)).then_some(entry.token)
    }

    pub(crate) fn resolve(&self, token: Token, client: u32, now: Instant) -> Option<Candidate> {
        Some(self.entry(token, client, now)?.candidate)
    }

    /// A native-initiated entry is usable only before its first completed
    /// response. Retain the occupied record until its original deadline.
    pub(crate) fn unanswered_known(
        &self,
        token: Token,
        server: u32,
        now: Instant,
    ) -> Option<(Candidate, u8)> {
        let entry = self.entry(token, server, now)?;
        if entry.reply.is_some() {
            return None;
        }
        Some((entry.candidate, entry.expected_peer?))
    }

    fn entry(&self, token: Token, client: u32, now: Instant) -> Option<&Entry> {
        if token.owner != self.owner {
            return None;
        }
        let entry = self.slots.get(token.slot)?.as_ref()?;
        (entry.token == token && entry.client == client && entry.current(now)).then_some(entry)
    }

    /// Bounded reference lookup for the static compatibility experiment.
    /// A native receiver index is not evidence of packet authentication.
    pub(crate) fn capture_server(&self, server: u32, now: Instant) -> Option<(Token, u32)> {
        if server == 0 {
            return None;
        }
        let mut matches = self.slots.iter().flatten().filter(|entry| {
            entry.current(now) && entry.reply.is_some_and(|reply| reply.server == server)
        });
        let entry = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some((entry.token, entry.client))
    }

    pub(crate) fn sent_reply(&self, token: Token, client: u32, now: Instant) -> Option<Reply> {
        self.entry(token, client, now)?.reply
    }

    pub(crate) fn check_reply(
        &self,
        token: Token,
        client: u32,
        reply: Reply,
        now: Instant,
    ) -> Result<(), SessionError> {
        let entry = self.entry(token, client, now).ok_or(SessionError::Stale)?;
        if reply.server == 0 {
            return Err(SessionError::Invalid);
        }
        if entry.reply.is_some_and(|old| old != reply) {
            return Err(SessionError::Ownership);
        }
        if self.slots.iter().flatten().any(|other| {
            other.token != token
                && !other.expired(now)
                && other.reply.is_some_and(|old| old.server == reply.server)
        }) {
            return Err(SessionError::Ownership);
        }
        Ok(())
    }

    pub(crate) fn reserve_reply(
        &mut self,
        token: Token,
        client: u32,
        reply: Reply,
        now: Instant,
    ) -> Result<ReplyReservation<'_>, SessionError> {
        self.check_reply(token, client, reply, now)?;
        let entry = self.slots[token.slot].as_mut().ok_or(SessionError::Stale)?;
        Ok(ReplyReservation { entry, reply })
    }

    pub(crate) fn expire(&mut self, now: Instant) -> usize {
        let mut count = 0;
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|entry| entry.expired(now)) {
                *slot = None;
                count += 1;
            }
        }
        count
    }
}

#[cfg(test)]
mod tests;
