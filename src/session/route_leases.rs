//! Bounded static compatibility routes, not authenticated peer sessions.
//! The provisional response token is retained for collision/idempotence checks.

use std::time::{Duration, Instant};

use super::provisional::Token;
use super::{CAPACITY, PROBES, Route, SessionError, index, storage, valid};

const LIFETIME: Duration = Duration::from_secs(180);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct RouteLease {
    pub(crate) token: Token,
    pub(crate) client: u32,
    pub(crate) server: u32,
    pub(crate) route: Route,
    opened_at: Instant,
}

impl RouteLease {
    fn occupied(self, now: Instant) -> bool {
        now.saturating_duration_since(self.opened_at) < LIFETIME
    }

    fn current(self, now: Instant) -> bool {
        now >= self.opened_at && self.occupied(now)
    }

    fn same_route(self, other: Self) -> bool {
        self.token == other.token
            && self.client == other.client
            && self.server == other.server
            && self.route == other.route
    }
}

pub(crate) struct RouteLeases {
    slots: Vec<Option<RouteLease>>,
    reverse: Vec<Option<usize>>,
    rehandshake: bool,
}

/// All fallible checks precede the send; commit cannot fail or allocate.
pub(crate) struct LeaseReservation<'a> {
    table: &'a mut RouteLeases,
    slot: usize,
    fresh: Option<RouteLease>,
}

impl LeaseReservation<'_> {
    pub(crate) fn commit(self) {
        if let Some(entry) = self.fresh {
            self.table.remove(self.slot);
            self.table.slots[self.slot] = Some(entry);
            self.table.reverse[index(entry.server)] = Some(self.slot);
        }
    }
}

impl RouteLeases {
    pub(crate) fn new() -> Result<Self, SessionError> {
        Ok(Self {
            slots: storage(CAPACITY)?,
            reverse: storage(CAPACITY)?,
            rehandshake: false,
        })
    }

    pub(crate) fn with_rehandshake() -> Result<Self, SessionError> {
        let mut table = Self::new()?;
        table.rehandshake = true;
        Ok(table)
    }

    fn occupied(&self, slot: usize, now: Instant) -> Option<RouteLease> {
        self.slots[slot].filter(|entry| entry.occupied(now))
    }

    fn probe(&self, client: u32, now: Instant) -> Result<usize, SessionError> {
        let mut free = None;
        for offset in 0..PROBES {
            let slot = (index(client) + offset) & (CAPACITY - 1);
            match self.occupied(slot, now) {
                Some(entry) if entry.client == client => return Ok(slot),
                None if free.is_none() => free = Some(slot),
                _ => {}
            }
        }
        free.ok_or(SessionError::Capacity)
    }

    pub(crate) fn occupied_client(&self, client: u32, now: Instant) -> Option<RouteLease> {
        let slot = self.probe(client, now).ok()?;
        self.occupied(slot, now)
            .filter(|entry| entry.client == client)
    }

    pub(crate) fn by_client(&self, client: u32, now: Instant) -> Option<RouteLease> {
        let entry = self.occupied_client(client, now)?;
        entry.current(now).then_some(entry)
    }

    pub(crate) fn occupied_server(&self, server: u32, now: Instant) -> Option<RouteLease> {
        let slot = self.reverse[index(server)]?;
        let entry = self.occupied(slot, now)?;
        (entry.server == server).then_some(entry)
    }

    pub(crate) fn by_server(&self, server: u32, now: Instant) -> Option<RouteLease> {
        let entry = self.occupied_server(server, now)?;
        entry.current(now).then_some(entry)
    }

    /// Rare handshake path only. Multiple active addresses or profiles
    /// are ambiguous; never guess which provisional source is current.
    pub(crate) fn unique_peer_route(&self, peer: u8, now: Instant) -> Option<RouteLease> {
        let mut selected: Option<RouteLease> = None;
        for entry in self.slots.iter().flatten().copied() {
            if entry.route.peer != peer || !entry.occupied(now) {
                continue;
            }
            if !entry.current(now) || selected.is_some_and(|old| old.route != entry.route) {
                return None;
            }
            if selected.is_none_or(|old| old.opened_at < entry.opened_at) {
                selected = Some(entry);
            }
        }
        selected
    }

    fn remove(&mut self, slot: usize) {
        if let Some(old) = self.slots[slot].take() {
            let reverse = &mut self.reverse[index(old.server)];
            if *reverse == Some(slot) {
                *reverse = None;
            }
        }
    }

    fn check_fresh(
        &self,
        slot: usize,
        entry: RouteLease,
        now: Instant,
    ) -> Result<(), SessionError> {
        if self.reverse[index(entry.server)]
            .is_some_and(|other| other != slot && self.occupied(other, now).is_some())
        {
            return Err(SessionError::Capacity);
        }
        // Default static mode refuses a different address. The separate
        // rehandshake experiment permits only a new independent lease;
        // it never rewrites an existing lease or changes its profile.
        if self.slots.iter().flatten().any(|old| {
            old.occupied(now)
                && old.route.peer == entry.route.peer
                && (old.route.profile != entry.route.profile
                    || (!self.rehandshake && old.route.address != entry.route.address))
        }) {
            return Err(SessionError::Ownership);
        }
        Ok(())
    }

    pub(crate) fn reserve(
        &mut self,
        token: Token,
        client: u32,
        server: u32,
        route: Route,
        now: Instant,
    ) -> Result<LeaseReservation<'_>, SessionError> {
        if client == 0 || server == 0 || route.profile >= 4 || !valid(route.address) {
            return Err(SessionError::Invalid);
        }
        let entry = RouteLease {
            token,
            client,
            server,
            route,
            opened_at: now,
        };
        let slot = self.probe(client, now)?;
        let fresh = if let Some(old) = self.occupied(slot, now) {
            if !old.current(now) {
                return Err(SessionError::Stale);
            }
            if !old.same_route(entry) {
                return Err(SessionError::Ownership);
            }
            // Repeating a response cannot refresh the original deadline.
            None
        } else {
            self.check_fresh(slot, entry, now)?;
            Some(entry)
        };
        Ok(LeaseReservation {
            table: self,
            slot,
            fresh,
        })
    }

    pub(crate) fn expire(&mut self, now: Instant) -> usize {
        let mut count = 0;
        for slot in 0..CAPACITY {
            if self.slots[slot].is_some_and(|entry| !entry.occupied(now)) {
                self.remove(slot);
                count += 1;
            }
        }
        count
    }
}

#[cfg(test)]
mod tests;
