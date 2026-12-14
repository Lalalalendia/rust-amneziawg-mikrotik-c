//! Route a caller-approved native-server message to one current session.
//! Visible indices, MAC1 and counters are not proof of peer authentication.

use std::time::Instant;

use super::{
    BindingChange, PendingPlan, PendingToken, Route, SessionError, Sessions, Ticket, TransportStamp,
};
use crate::protocol::native::{NativeHeader, NativeMessage};

/// The trusted control path identifies the exact binding for a reply or
/// payload, or the intended peer for a server-initiated handshake. Never
/// construct this authorization merely from an untrusted UDP header.
#[derive(Clone, Copy)]
pub enum Target {
    Session(Ticket),
    Initiate(u8),
}

/// Holds the admitted message without copying it. Resolve the route again
/// immediately before conversion/send. A queued packet must retain its own
/// message and generation; never look up a fresh ticket for a stale packet.
pub struct Delivery<'a> {
    native: NativeMessage<'a>,
    ticket: Ticket,
    binding_revision: u64,
    planned_at: Instant,
}

impl Delivery<'_> {
    pub fn native(&self) -> &[u8] {
        self.native.as_bytes()
    }

    pub(crate) fn transport_stamp(&self) -> Option<TransportStamp> {
        matches!(self.native.header(), NativeHeader::Transport { .. }).then_some(TransportStamp {
            ticket: self.ticket,
            revision: self.binding_revision,
            planned_at: self.planned_at,
        })
    }

    pub(super) fn initiation_snapshot(&self) -> Option<(u32, Ticket, u64)> {
        let NativeHeader::Initiation { sender } = self.native.header() else {
            return None;
        };
        Some((sender, self.ticket, self.binding_revision))
    }
}

enum ControlChange {
    None,
    Binding(BindingChange),
    Pending(PendingPlan),
}

/// Prepared under an exclusive borrow of the table. Dropping this guard
/// publishes nothing. Only a complete, successful datagram send may commit.
/// No fallible state transition remains after preflight.
pub(crate) struct ControlDelivery<'a> {
    owner: &'a mut Sessions,
    route: Route,
    change: ControlChange,
}

impl ControlDelivery<'_> {
    pub(crate) const fn route(&self) -> Route {
        self.route
    }

    pub(crate) fn commit(self) -> Option<PendingToken> {
        match self.change {
            ControlChange::None => None,
            ControlChange::Binding(change) => {
                self.owner.publish_binding(change);
                None
            }
            ControlChange::Pending(plan) => Some(self.owner.publish_pending(plan)),
        }
    }
}

impl Sessions {
    pub(crate) fn prepare_control_delivery(
        &mut self,
        native: NativeMessage<'_>,
        target: Target,
        now: Instant,
    ) -> Result<ControlDelivery<'_>, SessionError> {
        let header = native.header();
        let ticket = self.delivery_ticket(header, target, now)?;
        let entry = self.current_entry(ticket, now)?;
        let change = match header {
            NativeHeader::Initiation { .. } => {
                let delivery = Delivery {
                    native,
                    ticket,
                    binding_revision: entry.binding_revision,
                    planned_at: now,
                };
                ControlChange::Pending(self.plan_pending(&delivery, now)?)
            }
            NativeHeader::Response { sender, .. } => {
                if entry.server.is_some_and(|server| server != sender) {
                    return Err(SessionError::Ownership);
                }
                ControlChange::Binding(self.plan_binding(ticket, sender, now)?)
            }
            NativeHeader::Cookie { .. } => ControlChange::None,
            NativeHeader::Transport { .. } => return Err(SessionError::Invalid),
        };
        Ok(ControlDelivery {
            owner: self,
            route: entry.route,
            change,
        })
    }

    fn delivery_ticket(
        &self,
        header: NativeHeader,
        target: Target,
        now: Instant,
    ) -> Result<Ticket, SessionError> {
        match (header, target) {
            (NativeHeader::Initiation { .. }, Target::Initiate(peer)) => {
                self.by_peer(peer, now).ok_or(SessionError::Stale)
            }
            (
                NativeHeader::Response { receiver, .. }
                | NativeHeader::Cookie { receiver }
                | NativeHeader::Transport { receiver, .. },
                Target::Session(ticket),
            ) => {
                let entry = self.current_entry(ticket, now)?;
                if entry.client != receiver {
                    return Err(SessionError::Ownership);
                }
                Ok(ticket)
            }
            _ => Err(SessionError::Invalid),
        }
    }

    /// Read-only route preview for the single-owner conversion path.
    /// No reverse binding is committed before the conversion succeeds.
    pub(crate) fn preview_delivery(
        &self,
        native: &NativeMessage<'_>,
        target: Target,
        now: Instant,
    ) -> Result<Route, SessionError> {
        let ticket = self.delivery_ticket(native.header(), target, now)?;
        let entry = self.current_entry(ticket, now)?;
        Ok(entry.route)
    }

    /// The caller independently approves the source and exact target. No
    /// unknown-client fallback, broadcast or address-based peer guessing.
    /// A native response may establish its initial reverse binding. An
    /// already bound response must use the same sender index; a new binding
    /// requires a separately admitted session generation.
    pub fn plan_approved_delivery<'a>(
        &mut self,
        native: NativeMessage<'a>,
        target: Target,
        now: Instant,
    ) -> Result<Delivery<'a>, SessionError> {
        let header = native.header();
        let ticket = self.delivery_ticket(header, target, now)?;
        let entry = self.current_entry(ticket, now)?;
        match header {
            NativeHeader::Response { sender, .. } => {
                if entry.server.is_some_and(|server| server != sender) {
                    return Err(SessionError::Ownership);
                }
                self.bind_server(ticket, sender, now)?;
            }
            NativeHeader::Transport { .. } if entry.server.is_none() => {
                return Err(SessionError::Stale);
            }
            _ => {}
        }
        let entry = self.current_entry(ticket, now)?;
        Ok(Delivery {
            native,
            ticket,
            binding_revision: entry.binding_revision,
            planned_at: now,
        })
    }

    /// Reject expired, retired, moved, re-bound and foreign-table plans.
    /// A server-initiated handshake must still target the newest live
    /// binding for that peer. No table mutation or fallback on failure.
    pub fn resolve_delivery(&self, plan: &Delivery<'_>, now: Instant) -> Option<Route> {
        let entry = self.current_entry(plan.ticket, now).ok()?;
        if now < plan.planned_at || entry.binding_revision != plan.binding_revision {
            return None;
        }
        if matches!(plan.native.header(), NativeHeader::Initiation { .. })
            && self.by_peer(entry.route.peer, now) != Some(plan.ticket)
        {
            return None;
        }
        Some(entry.route)
    }
}
