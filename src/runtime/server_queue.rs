//! Bounded transport-only server queue. The owner is responsible for
//! scheduling actual socket sends; no handshake state is deferred here.

use std::io::{self, ErrorKind};
use std::time::Instant;

use super::server::{Prepared, ServerCore};
use crate::session::ingress::Ingress;
use crate::session::{Route, TransportStamp};
use crate::transport::{Limits, Queue, Receive, Transmit};

#[derive(Clone, Copy)]
enum Direction {
    Native,
    Client,
}

#[derive(Clone, Copy)]
struct Tag {
    direction: Direction,
    stamp: TransportStamp,
}

/// The native-side endpoint remains fixed by the socket owner. The route
/// accompanies it for isolation/diagnostics, not native destination selection.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Destination {
    Native(Route),
    Client(Route),
}

/// One preallocated FIFO. A future socket owner should keep separate queues
/// for the two directions to avoid cross-direction head-of-line blocking.
pub struct PayloadQueue {
    queue: Queue<Option<Tag>>,
}

impl PayloadQueue {
    pub fn new(limits: Limits) -> io::Result<Self> {
        if limits.max_payload > 1500 {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            queue: Queue::with_tag(limits, None)?,
        })
    }

    fn enqueue(
        &mut self,
        core: &ServerCore,
        stamp: TransportStamp,
        direction: Direction,
        bytes: &[u8],
        now: Instant,
    ) -> Receive {
        if core.resolve_transport(stamp, now).is_none() {
            return Receive::Failed(ErrorKind::PermissionDenied);
        }
        // Retain original approval time even when enqueue itself was delayed.
        let tag = Some(Tag { direction, stamp });
        self.queue.receive(stamp.planned_at(), |slot| {
            if bytes.len() >= slot.len() {
                return Ok((slot.len(), tag));
            }
            slot[..bytes.len()].copy_from_slice(bytes);
            Ok((bytes.len(), tag))
        })
    }

    pub fn enqueue_ingress(
        &mut self,
        core: &ServerCore,
        plan: &Ingress<'_>,
        now: Instant,
    ) -> Receive {
        let Some(stamp) = plan.transport_stamp() else {
            return Receive::Failed(ErrorKind::InvalidInput);
        };
        self.enqueue(core, stamp, Direction::Native, plan.native(), now)
    }

    pub fn enqueue_delivery(
        &mut self,
        core: &ServerCore,
        plan: &Prepared<'_, '_>,
        now: Instant,
    ) -> Receive {
        let Some((stamp, wire)) = plan.transport_payload() else {
            return Receive::Failed(ErrorKind::InvalidInput);
        };
        self.enqueue(core, stamp, Direction::Client, wire, now)
    }

    /// Revalidate the precise original binding before each attempt. A stale
    /// head is removed without invoking send or reacquiring a fresh ticket.
    /// The callback cannot change session state through this shared borrow.
    pub fn transmit(
        &mut self,
        core: &ServerCore,
        now: Instant,
        send: impl FnOnce(Destination, &[u8]) -> io::Result<usize>,
    ) -> Transmit {
        self.queue.transmit(now, |bytes, tag| {
            let tag = tag.ok_or(ErrorKind::PermissionDenied)?;
            let route = core
                .resolve_transport(tag.stamp, now)
                .ok_or(ErrorKind::PermissionDenied)?;
            let destination = match tag.direction {
                Direction::Native => Destination::Native(route),
                Direction::Client => Destination::Client(route),
            };
            send(destination, bytes)
        })
    }

    pub const fn pending(&self) -> (usize, usize) {
        self.queue.pending()
    }

    pub fn discard(&mut self) -> usize {
        self.queue.discard()
    }
}
