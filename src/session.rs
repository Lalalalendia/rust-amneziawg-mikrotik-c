//! Bounded, single-owner peer routing. Inputs must come from an authorized
//! control path. An index or a packet counter alone never identifies a peer.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub mod delivery;
mod handshake;
pub mod ingress;
pub mod provisional;
pub(crate) mod route_leases;

const CAPACITY: usize = 4096;
const PROBES: usize = 4;
const PENDING_CAPACITY: usize = 256;
const MAX_LEAP: u64 = 1 << 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionError {
    Invalid,
    Capacity,
    Ownership,
    Stale,
    Counter,
    GenerationExhausted,
}

/// Local ticket for a single table. Validate again immediately before use.
/// A ticket must never cross service or table lifetimes.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Ticket {
    owner: usize,
    slot: usize,
    generation: u64,
}

/// Detached transport-only routing proof. Constructed from an admitted
/// packet plan; the queue must preserve it alongside the exact packet.
#[derive(Clone, Copy)]
pub(crate) struct TransportStamp {
    ticket: Ticket,
    revision: u64,
    planned_at: Instant,
}

impl TransportStamp {
    pub(crate) const fn planned_at(self) -> Instant {
        self.planned_at
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Route {
    pub peer: u8,
    pub profile: u8,
    pub address: SocketAddr,
}

#[derive(Clone, Copy)]
struct Entry {
    client: u32,
    server: Option<u32>,
    binding_revision: u64,
    last_counter: Option<u64>,
    generation: u64,
    route: Route,
    touched: Instant,
}

/// A trusted observation must retain this token rather than reacquire it
/// from the visible receiver index of a delayed packet.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct PendingToken {
    owner: usize,
    peer: u8,
    generation: u64,
}

#[derive(Clone, Copy)]
struct Pending {
    token: PendingToken,
    ticket: Ticket,
    revision: u64,
    server: u32,
    sent_at: Instant,
}

struct AdmissionChange {
    ticket: Ticket,
    entry: Entry,
}

enum IngressChange {
    Initiation(AdmissionChange),
    Response(AdmissionChange),
    Cookie(Ticket, PendingToken),
}

struct BindingChange {
    slot: usize,
    target: usize,
    entry: Entry,
}

enum PendingPlan {
    Existing(PendingToken),
    Fresh(Pending),
}

/// Fixed capacity and bounded lookup. No allocation on admission, rekey or move.
pub struct Sessions {
    owner: usize,
    slots: Vec<Option<Entry>>,
    reverse: Vec<Option<usize>>,
    pending: Vec<Option<Pending>>,
    ttl: Duration,
    generation: u64,
}

fn index(key: u32) -> usize {
    let [a, b, _, _] = key.to_le_bytes();
    usize::from(u16::from_le_bytes([a, b])) & (CAPACITY - 1)
}

fn valid(address: SocketAddr) -> bool {
    address.port() != 0 && !address.ip().is_unspecified() && !address.ip().is_multicast()
}

fn storage<T: Copy>(capacity: usize) -> Result<Vec<Option<T>>, SessionError> {
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(capacity)
        .map_err(|_| SessionError::Capacity)?;
    entries.resize(capacity, None);
    Ok(entries)
}

// One checked allocation per table, independent of packet processing.
// Use compare_exchange for both Rust 1.85 and the current stable compiler.
fn next_owner() -> Result<usize, SessionError> {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let mut current = NEXT.load(Ordering::Relaxed);
    loop {
        let next = current
            .checked_add(1)
            .ok_or(SessionError::GenerationExhausted)?;
        match NEXT.compare_exchange(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(id) => return Ok(id),
            Err(observed) => current = observed,
        }
    }
}

impl Sessions {
    pub fn new(ttl: Duration) -> Result<Self, SessionError> {
        if ttl.is_zero() {
            return Err(SessionError::Invalid);
        }
        let owner = next_owner()?;
        Ok(Self {
            owner,
            slots: storage(CAPACITY)?,
            reverse: storage(CAPACITY)?,
            pending: storage(PENDING_CAPACITY)?,
            ttl,
            generation: 0,
        })
    }

    pub(crate) const fn owner_id(&self) -> usize {
        self.owner
    }

    fn generation(&mut self) -> Result<u64, SessionError> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(SessionError::GenerationExhausted)?;
        Ok(self.generation)
    }

    fn active(&self, slot: usize, now: Instant) -> Option<Entry> {
        self.slots[slot].filter(|e| now.saturating_duration_since(e.touched) < self.ttl)
    }

    fn current_entry(&self, ticket: Ticket, now: Instant) -> Result<Entry, SessionError> {
        self.active(ticket.slot, now)
            .filter(|entry| {
                self.owner == ticket.owner
                    && entry.generation == ticket.generation
                    && entry.touched <= now
            })
            .ok_or(SessionError::Stale)
    }

    pub(crate) fn resolve_transport(&self, stamp: TransportStamp, now: Instant) -> Option<Route> {
        let entry = self.current_entry(stamp.ticket, now).ok()?;
        let server = entry.server?;
        if now < stamp.planned_at
            || entry.binding_revision != stamp.revision
            || self.reverse[index(server)] != Some(stamp.ticket.slot)
        {
            return None;
        }
        Some(entry.route)
    }

    fn probe(&self, client: u32, now: Instant) -> Result<usize, SessionError> {
        let mut free = None;
        for offset in 0..PROBES {
            let slot = (index(client) + offset) & (CAPACITY - 1);
            match self.active(slot, now) {
                Some(e) if e.client == client => return Ok(slot),
                None if free.is_none() => free = Some(slot),
                _ => {}
            }
        }
        free.ok_or(SessionError::Capacity)
    }

    fn remove(&mut self, slot: usize) {
        let Some(old) = self.slots[slot].take() else {
            return;
        };
        if let Some(server) = old.server {
            let target = &mut self.reverse[index(server)];
            if *target == Some(slot) {
                *target = None;
            }
        }
    }

    fn plan_admission(
        &self,
        client: u32,
        route: Route,
        now: Instant,
    ) -> Result<AdmissionChange, SessionError> {
        if route.profile >= 4 || !valid(route.address) {
            return Err(SessionError::Invalid);
        }
        let slot = self.probe(client, now)?;
        let old = self.active(slot, now);
        if old.is_some_and(|entry| entry.route.peer != route.peer) {
            return Err(SessionError::Ownership);
        }
        if self
            .slots
            .iter()
            .flatten()
            .any(|e| e.route.peer == route.peer && e.touched > now)
        {
            return Err(SessionError::Stale);
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(SessionError::GenerationExhausted)?;
        let retained = old.filter(|entry| entry.route.address == route.address);
        Ok(AdmissionChange {
            ticket: Ticket {
                owner: self.owner,
                slot,
                generation,
            },
            entry: Entry {
                client,
                route,
                generation,
                touched: now,
                server: retained.and_then(|entry| entry.server),
                binding_revision: retained.map_or(0, |entry| entry.binding_revision),
                last_counter: retained.and_then(|entry| entry.last_counter),
            },
        })
    }

    fn publish_admission(&mut self, change: AdmissionChange) -> Ticket {
        let AdmissionChange { ticket, entry } = change;
        self.generation = ticket.generation;
        for i in 0..CAPACITY {
            if self.slots[i].is_some_and(|old| {
                old.route.peer == entry.route.peer && old.route.address != entry.route.address
            }) {
                self.remove(i);
            }
        }
        self.remove(ticket.slot);
        self.slots[ticket.slot] = Some(entry);
        if let Some(server) = entry.server {
            self.reverse[index(server)] = Some(ticket.slot);
        }
        ticket
    }

    /// Register a confirmed handshake. A live index cannot change owners.
    /// A peer moving to a new address retires only that peer's older bindings.
    pub fn admit(
        &mut self,
        client: u32,
        route: Route,
        now: Instant,
    ) -> Result<Ticket, SessionError> {
        let change = self.plan_admission(client, route, now)?;
        Ok(self.publish_admission(change))
    }

    pub fn lookup(&self, client: u32, now: Instant) -> Option<Ticket> {
        let slot = self.probe(client, now).ok()?;
        let entry = self.active(slot, now)?;
        Some(Ticket {
            owner: self.owner,
            slot,
            generation: entry.generation,
        })
    }

    pub fn resolve(&self, ticket: Ticket, now: Instant) -> Option<Route> {
        self.active(ticket.slot, now)
            .filter(|e| self.owner == ticket.owner && e.generation == ticket.generation)
            .map(|e| e.route)
    }

    pub fn by_peer(&self, peer: u8, now: Instant) -> Option<Ticket> {
        (0..CAPACITY)
            .filter_map(|slot| self.active(slot, now).map(|entry| (slot, entry)))
            .filter(|(_, e)| e.route.peer == peer)
            .max_by_key(|(_, e)| e.generation)
            .map(|(slot, e)| Ticket {
                owner: self.owner,
                slot,
                generation: e.generation,
            })
    }

    fn plan_binding(
        &self,
        ticket: Ticket,
        server: u32,
        now: Instant,
    ) -> Result<BindingChange, SessionError> {
        if server == 0 {
            return Err(SessionError::Invalid);
        }
        let mut current = self.current_entry(ticket, now)?;
        let target = index(server);
        if self.reverse[target]
            .is_some_and(|slot| slot != ticket.slot && self.active(slot, now).is_some())
        {
            return Err(SessionError::Capacity);
        }
        if current.server != Some(server) {
            // A -> B -> A cannot resurrect a previously queued route.
            current.binding_revision = current
                .binding_revision
                .checked_add(1)
                .ok_or(SessionError::GenerationExhausted)?;
            current.server = Some(server);
            current.last_counter = None;
        }
        Ok(BindingChange {
            slot: ticket.slot,
            target,
            entry: current,
        })
    }

    fn publish_binding(&mut self, change: BindingChange) {
        self.remove(change.slot);
        self.slots[change.slot] = Some(change.entry);
        self.reverse[change.target] = Some(change.slot);
    }

    pub fn bind_server(
        &mut self,
        ticket: Ticket,
        server: u32,
        now: Instant,
    ) -> Result<(), SessionError> {
        let change = self.plan_binding(ticket, server, now)?;
        self.publish_binding(change);
        Ok(())
    }

    /// Follow an independently confirmed migration. The counter prevents
    /// duplicates, excessive jumps and wraparound. It is not authentication.
    pub fn observe(
        &mut self,
        peer: u8,
        server: u32,
        from: SocketAddr,
        counter: u64,
        now: Instant,
    ) -> Result<bool, SessionError> {
        if !valid(from) || server == 0 {
            return Err(SessionError::Invalid);
        }
        let slot = self.reverse[index(server)].ok_or(SessionError::Stale)?;
        let mut entry = self
            .active(slot, now)
            .filter(|e| e.server == Some(server) && e.touched <= now)
            .ok_or(SessionError::Stale)?;
        if entry.route.peer != peer {
            return Err(SessionError::Ownership);
        }
        if let Some(last) = entry.last_counter {
            if counter <= last || counter - last > MAX_LEAP + 1 {
                return Err(SessionError::Counter);
            }
        }
        let moved = entry.route.address != from;
        if moved {
            self.migrate(slot, &mut entry, from, now)?;
        }
        entry.last_counter = Some(counter);
        entry.touched = now;
        self.slots[slot] = Some(entry);
        Ok(moved)
    }

    fn migrate(
        &mut self,
        slot: usize,
        entry: &mut Entry,
        from: SocketAddr,
        now: Instant,
    ) -> Result<(), SessionError> {
        let peer = entry.route.peer;
        let newest = self.by_peer(peer, now).ok_or(SessionError::Stale)?;
        if newest.generation != entry.generation {
            return Err(SessionError::Stale);
        }
        entry.generation = self.generation()?;
        entry.route.address = from;
        // A previous rekey cannot authorize a subsequent move back.
        for i in 0..CAPACITY {
            if i != slot && self.slots[i].is_some_and(|e| e.route.peer == peer) {
                self.remove(i);
            }
        }
        Ok(())
    }

    /// Lookup always enforces the deadline, even between sweeps.
    pub fn expire(&mut self, now: Instant) -> usize {
        let mut removed = 0;
        for slot in 0..CAPACITY {
            if self.slots[slot].is_some() && self.active(slot, now).is_none() {
                self.remove(slot);
                removed += 1;
            }
        }
        self.expire_pending(now);
        removed
    }
}
