//! Client ingress after independent authorization and structural decoding.
//! Neither a UDP source nor a visible index/counter establishes peer identity.

use std::time::Instant;

use super::{
    AdmissionChange, IngressChange, PendingToken, Route, SessionError, Sessions, Ticket,
    TransportStamp, index, valid,
};
use crate::protocol::native::{NativeHeader, NativeMessage};

/// Snapshot an exact established reverse binding. The trusted caller must
/// retain this token with its observation; recapturing it for a delayed
/// observation defeats the generation and binding-revision checks.
#[derive(Clone, Copy)]
pub struct Binding {
    ticket: Ticket,
    revision: u64,
    server: u32,
}

#[derive(Clone, Copy)]
pub enum Target {
    Initiation(Route),
    Transport {
        binding: Binding,
        source: Route,
    },
    Handshake {
        pending: PendingToken,
        source: Route,
    },
}

/// Borrowed decoded packet and the generation that admitted it. It is not
/// an authentication result. Resolve again immediately before forwarding.
pub struct Ingress<'a> {
    native: NativeMessage<'a>,
    ticket: Ticket,
    revision: u64,
    planned_at: Instant,
    pending: Option<PendingToken>,
}

impl Ingress<'_> {
    pub fn native(&self) -> &[u8] {
        self.native.as_bytes()
    }

    pub(crate) fn transport_stamp(&self) -> Option<TransportStamp> {
        matches!(self.native.header(), NativeHeader::Transport { .. }).then_some(TransportStamp {
            ticket: self.ticket,
            revision: self.revision,
            planned_at: self.planned_at,
        })
    }

    pub const fn ticket(&self) -> Ticket {
        self.ticket
    }
}

/// Exclusive control receive plan. Dropping it leaves the live routes,
/// counters and pending handshake untouched.
pub(crate) struct ControlIngress<'a> {
    owner: &'a mut Sessions,
    change: IngressChange,
}

impl ControlIngress<'_> {
    pub(crate) fn commit(self) -> Ticket {
        self.owner.publish_control_ingress(self.change).0
    }
}

impl Sessions {
    pub(crate) fn prepare_control_ingress(
        &mut self,
        header: NativeHeader,
        target: Target,
        now: Instant,
    ) -> Result<ControlIngress<'_>, SessionError> {
        let change = self.plan_control_ingress(header, target, now)?;
        Ok(ControlIngress {
            owner: self,
            change,
        })
    }

    fn plan_control_ingress(
        &self,
        header: NativeHeader,
        target: Target,
        now: Instant,
    ) -> Result<IngressChange, SessionError> {
        match (header, target) {
            (NativeHeader::Initiation { sender }, Target::Initiation(route)) => Ok(
                IngressChange::Initiation(self.plan_initiation(sender, route, now)?),
            ),
            (header, Target::Handshake { pending, source }) => {
                self.plan_pending_ingress(header, pending, source, now)
            }
            _ => Err(SessionError::Invalid),
        }
    }

    fn publish_control_ingress(&mut self, change: IngressChange) -> (Ticket, Option<PendingToken>) {
        match change {
            IngressChange::Initiation(change) => (self.publish_admission(change), None),
            IngressChange::Response(change) => {
                let peer = change.entry.route.peer;
                let ticket = self.publish_admission(change);
                self.pending[usize::from(peer)] = None;
                (ticket, None)
            }
            IngressChange::Cookie(ticket, token) => (ticket, Some(token)),
        }
    }

    pub fn capture_ingress(&self, ticket: Ticket, now: Instant) -> Option<Binding> {
        let entry = self.current_entry(ticket, now).ok()?;
        let server = entry.server?;
        if self.reverse[index(server)] != Some(ticket.slot) {
            return None;
        }
        Some(Binding {
            ticket,
            revision: entry.binding_revision,
            server,
        })
    }

    fn plan_initiation(
        &self,
        sender: u32,
        route: Route,
        now: Instant,
    ) -> Result<AdmissionChange, SessionError> {
        if sender == 0 {
            return Err(SessionError::Invalid);
        }
        if let Some(ticket) = self.lookup(sender, now) {
            let entry = self.current_entry(ticket, now)?;
            if entry.route.peer != route.peer {
                return Err(SessionError::Ownership);
            }
            // Do not turn a delayed handshake into a new established
            // binding by inheriting the old server index.
            if entry.server.is_some() {
                return Err(SessionError::Stale);
            }
        }
        self.plan_admission(sender, route, now)
    }

    fn admit_transport(
        &mut self,
        binding: Binding,
        source: Route,
        receiver: u32,
        counter: u64,
        now: Instant,
    ) -> Result<Ticket, SessionError> {
        let entry = self.current_entry(binding.ticket, now)?;
        if entry.binding_revision != binding.revision
            || entry.server != Some(binding.server)
            || self.reverse[index(binding.server)] != Some(binding.ticket.slot)
        {
            return Err(SessionError::Stale);
        }
        if receiver != binding.server
            || source.peer != entry.route.peer
            || source.profile != entry.route.profile
        {
            return Err(SessionError::Ownership);
        }
        if !valid(source.address) {
            return Err(SessionError::Invalid);
        }
        match self.observe(source.peer, receiver, source.address, counter, now) {
            Ok(_) => {}
            Err(SessionError::Counter) if source.address == entry.route.address => {
                // Out-of-order packets on the same route can still reach
                // native WireGuard. No replay or leap refreshes our state.
            }
            Err(error) => return Err(error),
        }
        let current = self.slots[binding.ticket.slot].ok_or(SessionError::Stale)?;
        Ok(Ticket {
            generation: current.generation,
            ..binding.ticket
        })
    }

    /// The caller independently approves the exact decoded message, source,
    /// peer and profile before invoking this API. A response or cookie to
    /// a server-initiated handshake requires its exact pending token.
    pub fn plan_approved_ingress<'a>(
        &mut self,
        native: NativeMessage<'a>,
        target: Target,
        now: Instant,
    ) -> Result<Ingress<'a>, SessionError> {
        let (ticket, pending) = match (native.header(), target) {
            (
                NativeHeader::Transport { receiver, counter },
                Target::Transport { binding, source },
            ) => (
                self.admit_transport(binding, source, receiver, counter, now)?,
                None,
            ),
            (header, target) => {
                let change = self.plan_control_ingress(header, target, now)?;
                self.publish_control_ingress(change)
            }
        };
        let entry = self.current_entry(ticket, now)?;
        Ok(Ingress {
            native,
            ticket,
            revision: entry.binding_revision,
            planned_at: now,
            pending,
        })
    }

    /// No new lookup by visible index at send time. Expiry, movement, rekey,
    /// reverse rebind, a different table, or backward time retires the plan.
    pub fn resolve_ingress(&self, plan: &Ingress<'_>, now: Instant) -> Option<Route> {
        let entry = self.current_entry(plan.ticket, now).ok()?;
        if now < plan.planned_at || entry.binding_revision != plan.revision {
            return None;
        }
        if let Some(token) = plan.pending {
            self.pending_current(token, now).ok()?;
        }
        Some(entry.route)
    }
}
