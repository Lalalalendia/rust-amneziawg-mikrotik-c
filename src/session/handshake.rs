//! Bound one outstanding server-initiated handshake per peer. The token is
//! correlation state, not evidence that a received message is authentic.

use std::time::{Duration, Instant};

use super::delivery::Delivery;
use super::{
    AdmissionChange, IngressChange, Pending, PendingPlan, PendingToken, Route, SessionError,
    Sessions, index,
};
use crate::protocol::native::NativeHeader;

const WAIT: Duration = Duration::from_secs(15);

fn timely(pending: Pending, now: Instant) -> bool {
    now >= pending.sent_at && now.saturating_duration_since(pending.sent_at) < WAIT
}

impl Sessions {
    pub(super) fn pending_current(
        &self,
        token: PendingToken,
        now: Instant,
    ) -> Result<Pending, SessionError> {
        let pending = self.pending[usize::from(token.peer)]
            .filter(|entry| entry.token == token && timely(*entry, now))
            .ok_or(SessionError::Stale)?;
        let entry = self.current_entry(pending.ticket, now)?;
        if token.owner != self.owner
            || entry.binding_revision != pending.revision
            || entry.route.peer != token.peer
            || self.by_peer(token.peer, now) != Some(pending.ticket)
        {
            return Err(SessionError::Stale);
        }
        Ok(pending)
    }

    fn reverse_busy(&self, server: u32, now: Instant) -> bool {
        self.reverse[index(server)].is_some_and(|slot| self.active(slot, now).is_some())
    }

    /// A provisional reply must not appropriate a live reverse slot or
    /// an outstanding native-server handshake's sender index.
    pub(crate) fn native_index_busy(&self, server: u32, now: Instant) -> bool {
        self.reverse_busy(server, now)
            || self.pending.iter().flatten().any(|entry| {
                index(entry.server) == index(server)
                    && now.saturating_duration_since(entry.sent_at) < WAIT
            })
    }

    pub(super) fn plan_pending(
        &self,
        delivery: &Delivery<'_>,
        now: Instant,
    ) -> Result<PendingPlan, SessionError> {
        let (server, ticket, revision) = delivery
            .initiation_snapshot()
            .ok_or(SessionError::Invalid)?;
        if server == 0 {
            return Err(SessionError::Invalid);
        }
        let route = self
            .resolve_delivery(delivery, now)
            .ok_or(SessionError::Stale)?;
        let slot = usize::from(route.peer);
        if let Some(old) = self.pending[slot] {
            if old.server == server
                && old.ticket == ticket
                && old.revision == revision
                && self.pending_current(old.token, now).is_ok()
            {
                return Ok(PendingPlan::Existing(old.token));
            }
        }
        if self.reverse_busy(server, now)
            || self.pending.iter().flatten().any(|entry| {
                entry.token.peer != route.peer && entry.server == server && timely(*entry, now)
            })
        {
            return Err(SessionError::Capacity);
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(SessionError::GenerationExhausted)?;
        let token = PendingToken {
            owner: self.owner,
            peer: route.peer,
            generation,
        };
        Ok(PendingPlan::Fresh(Pending {
            token,
            ticket,
            revision,
            server,
            sent_at: now,
        }))
    }

    pub(super) fn publish_pending(&mut self, plan: PendingPlan) -> PendingToken {
        match plan {
            PendingPlan::Existing(token) => token,
            PendingPlan::Fresh(pending) => {
                self.generation = pending.token.generation;
                self.pending[usize::from(pending.token.peer)] = Some(pending);
                pending.token
            }
        }
    }

    /// The caller invokes this only after a successful send to the exact
    /// resolved destination. Preparing output alone must not create state.
    /// A duplicate confirmation of the same live initiation is idempotent
    /// and never extends its original deadline.
    pub fn confirm_initiation_sent(
        &mut self,
        delivery: &Delivery<'_>,
        now: Instant,
    ) -> Result<PendingToken, SessionError> {
        let plan = self.plan_pending(delivery, now)?;
        Ok(self.publish_pending(plan))
    }

    /// Capture only in a trusted, current observation path. Never refresh
    /// a delayed packet's authorization by looking up its receiver again.
    pub fn capture_pending(&self, peer: u8, server: u32, now: Instant) -> Option<PendingToken> {
        let pending = self.pending[usize::from(peer)]?;
        if pending.server != server {
            return None;
        }
        self.pending_current(pending.token, now).ok()?;
        Some(pending.token)
    }

    fn plan_response(
        &self,
        sender: u32,
        pending: Pending,
        source: Route,
        now: Instant,
    ) -> Result<AdmissionChange, SessionError> {
        if sender == 0 {
            return Err(SessionError::Invalid);
        }
        let slot = self.probe(sender, now)?;
        if self.active(slot, now).is_some() {
            return Err(SessionError::Ownership);
        }
        // Check the reverse slot before admission. The new entry has no
        // old binding or binding-revision history, and this is one owner.
        if self.reverse_busy(pending.server, now) {
            return Err(SessionError::Capacity);
        }
        let mut change = self.plan_admission(sender, source, now)?;
        // The prechecked slot is fresh. Publish the binding with the new
        // entry, rather than performing a second fallible mutation.
        change.entry.server = Some(pending.server);
        change.entry.binding_revision = 1;
        Ok(change)
    }

    pub(super) fn plan_pending_ingress(
        &self,
        header: NativeHeader,
        token: PendingToken,
        source: Route,
        now: Instant,
    ) -> Result<IngressChange, SessionError> {
        let pending = self.pending_current(token, now)?;
        let entry = self.current_entry(pending.ticket, now)?;
        if entry.route != source {
            return Err(SessionError::Ownership);
        }
        match header {
            NativeHeader::Response { sender, receiver } if receiver == pending.server => Ok(
                IngressChange::Response(self.plan_response(sender, pending, source, now)?),
            ),
            NativeHeader::Cookie { receiver } if receiver == pending.server => {
                // A cookie is not a completed handshake and changes no
                // session or deadline. Revalidate the pending token on send.
                Ok(IngressChange::Cookie(pending.ticket, token))
            }
            NativeHeader::Response { .. } | NativeHeader::Cookie { .. } => {
                Err(SessionError::Ownership)
            }
            _ => Err(SessionError::Invalid),
        }
    }

    pub(super) fn expire_pending(&mut self, now: Instant) {
        for entry in &mut self.pending {
            if entry.is_some_and(|pending| !timely(pending, now)) {
                *entry = None;
            }
        }
    }
}
