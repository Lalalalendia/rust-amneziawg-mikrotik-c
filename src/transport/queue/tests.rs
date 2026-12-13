use super::{Limits, Queue, Receive, Transmit};
use std::io::{self, ErrorKind};
use std::time::{Duration, Instant};

fn queue() -> Queue {
    Queue::new(Limits {
        slots: 2,
        max_payload: 4,
        max_age: Duration::from_secs(1),
    })
    .unwrap()
}

fn deferred(_: &[u8]) -> io::Result<usize> {
    Err(ErrorKind::WouldBlock.into())
}

fn fill(data: &[u8]) -> impl FnOnce(&mut [u8]) -> io::Result<usize> + '_ {
    move |slot| {
        assert!(slot.iter().all(|byte| *byte == 0));
        slot[..data.len()].copy_from_slice(data);
        Ok(data.len())
    }
}

#[test]
fn full_queue_stops_reading_and_retries_only_the_head() {
    let mut q = queue();
    let now = Instant::now();
    for _ in 0..500 {
        let first = q.poll(now, fill(b"abcd"), deferred);
        assert_eq!(first.transmit, Transmit::Deferred(ErrorKind::WouldBlock));
        assert_eq!(first.pending_bytes, 4);
        let full = q.poll(now, fill(b"ef"), |data| {
            assert_eq!(data, b"abcd");
            Err(ErrorKind::Interrupted.into())
        });
        assert_eq!((full.pending, full.pending_bytes), (2, 6));
        let sent = q.poll(
            now,
            |_| panic!("full queue read"),
            |data| {
                assert_eq!(data, b"abcd");
                Ok(data.len())
            },
        );
        assert_eq!(sent.receive, Receive::Backpressure);
        assert_eq!(sent.transmit, Transmit::Sent(4));
        let rest = q.poll(
            now,
            |_| Err(ErrorKind::WouldBlock.into()),
            |data| {
                assert_eq!(data, b"ef");
                Ok(data.len())
            },
        );
        assert_eq!((rest.pending, rest.pending_bytes), (0, 0));
    }
}

#[test]
fn expiry_is_inclusive_and_never_resubmits_a_partial_datagram() {
    let mut q = queue();
    let now = Instant::now();
    q.poll(now, fill(b"one"), deferred);
    let expired = q.poll(now + Duration::from_secs(1), fill(b"two"), |_| {
        panic!("expired send")
    });
    assert_eq!(expired.transmit, Transmit::Expired(3));
    let short = q.poll(now + Duration::from_secs(1), fill(b""), |packet| {
        assert_eq!(packet, b"two");
        Ok(1)
    });
    assert_eq!(short.transmit, Transmit::ShortWrite(1));
    assert_eq!((short.pending, short.pending_bytes), (1, 0));
    let empty = q.poll(
        now + Duration::from_secs(1),
        |_| Err(ErrorKind::WouldBlock.into()),
        |packet| {
            assert!(packet.is_empty());
            Ok(0)
        },
    );
    assert_eq!(empty.transmit, Transmit::Sent(0));
    assert_eq!(empty.pending, 0);
}

#[test]
fn errors_discard_only_the_affected_datagram_and_clear_storage() {
    let mut q = queue();
    let now = Instant::now();
    q.poll(now, fill(b"old"), deferred);
    let result = q.poll(now, fill(b"large"), |_| {
        Err(ErrorKind::ConnectionRefused.into())
    });
    assert_eq!(result.receive, Receive::Oversized);
    assert_eq!(
        result.transmit,
        Transmit::Failed(ErrorKind::ConnectionRefused)
    );
    assert_eq!(result.pending, 0);
    let failed = q.poll(
        now,
        |slot| {
            slot.fill(99);
            Err(ErrorKind::PermissionDenied.into())
        },
        |_| panic!("failed read"),
    );
    assert_eq!(failed.receive, Receive::Failed(ErrorKind::PermissionDenied));
    assert!(q.slab.iter().all(|byte| *byte == 0));
}

#[test]
fn discard_clears_payload_and_accounting_without_losing_storage() {
    let mut q = queue();
    let now = Instant::now();
    for _ in 0..64 {
        q.poll(now, fill(b"abcd"), deferred);
        q.poll(now, fill(b"ef"), deferred);
        assert_eq!(q.discard(), 2);
        assert_eq!(q.discard(), 0);
        assert_eq!((q.bytes, q.count, q.head), (0, 0, 0));
        assert_eq!(q.slab.len(), 10);
        assert!(q.slab.iter().all(|byte| *byte == 0));
        let sent = q.poll(now, fill(b"new"), |data| {
            assert_eq!(data, b"new");
            Ok(data.len())
        });
        assert_eq!(sent.transmit, Transmit::Sent(3));
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Tag {
    peer: u8,
    generation: u64,
}

const VACANT: Tag = Tag {
    peer: 0,
    generation: 0,
};

fn tagged_queue() -> Queue<Tag> {
    Queue::with_tag(
        Limits {
            slots: 2,
            max_payload: 4,
            max_age: Duration::from_secs(1),
        },
        VACANT,
    )
    .unwrap()
}

fn tagged(data: &[u8], tag: Tag) -> impl FnOnce(&mut [u8]) -> io::Result<(usize, Tag)> + '_ {
    move |slot| fill(data)(slot).map(|size| (size, tag))
}

fn blocked(_: &[u8], _: Tag) -> io::Result<usize> {
    Err(ErrorKind::WouldBlock.into())
}

#[test]
fn retry_retains_exact_bytes_and_route_metadata_across_queue_wraparound() {
    let now = Instant::now();
    let mut q = tagged_queue();
    let first = Tag {
        peer: 1,
        generation: 10,
    };
    let second = Tag {
        peer: 2,
        generation: 20,
    };
    for _ in 0..500 {
        q.poll_tagged(now, tagged(b"abcd", first), blocked);
        let full = q.poll_tagged(now, tagged(b"ef", second), |bytes, tag| {
            assert_eq!((bytes, tag), (b"abcd".as_slice(), first));
            Err(ErrorKind::Interrupted.into())
        });
        assert_eq!((full.pending, full.pending_bytes), (2, 6));
        let sent = q.poll_tagged(
            now,
            |_| panic!("full queue must not read"),
            |bytes, tag| {
                assert_eq!((bytes, tag), (b"abcd".as_slice(), first));
                Ok(bytes.len())
            },
        );
        assert_eq!(sent.receive, Receive::Backpressure);
        assert_eq!(sent.transmit, Transmit::Sent(4));
        let next = q.poll_tagged(
            now,
            |_| Err(ErrorKind::WouldBlock.into()),
            |bytes, tag| {
                assert_eq!((bytes, tag), (b"ef".as_slice(), second));
                Ok(bytes.len())
            },
        );
        assert_eq!((next.pending, next.pending_bytes), (0, 0));
        assert!(q.entries.iter().all(|entry| entry.tag == VACANT));
    }
}

#[test]
fn stale_route_is_retired_without_sending_or_relabeling_the_next_client() {
    let now = Instant::now();
    let mut q = tagged_queue();
    let old = Tag {
        peer: 1,
        generation: 10,
    };
    let other = Tag {
        peer: 2,
        generation: 20,
    };
    q.poll_tagged(now, tagged(b"old", old), blocked);
    let mut sent = 0;
    let rejected = q.poll_tagged(now, tagged(b"new", other), |_, tag| {
        assert_eq!(tag, old);
        // Model the routing owner's revalidation after the first peer moves.
        let current = Tag {
            peer: 1,
            generation: 11,
        };
        if tag != current {
            return Err(ErrorKind::PermissionDenied.into());
        }
        sent += 1;
        Ok(3)
    });
    assert_eq!(
        rejected.transmit,
        Transmit::Failed(ErrorKind::PermissionDenied)
    );
    assert_eq!(sent, 0);
    assert_eq!((rejected.pending, rejected.pending_bytes), (1, 3));
    let delivered = q.poll_tagged(
        now,
        |_| Err(ErrorKind::WouldBlock.into()),
        |bytes, tag| {
            assert_eq!((bytes, tag), (b"new".as_slice(), other));
            sent += 1;
            Ok(bytes.len())
        },
    );
    assert_eq!(sent, 1);
    assert_eq!(delivered.transmit, Transmit::Sent(3));
    assert!(q.entries.iter().all(|entry| entry.tag == VACANT));
}

#[test]
fn expiry_and_discard_clear_metadata_and_payload_without_reallocation() {
    let now = Instant::now();
    let mut q = tagged_queue();
    let tag = Tag {
        peer: 1,
        generation: 1,
    };
    let slab = q.slab.as_ptr();
    let entries = q.entries.as_ptr();
    for _ in 0..64 {
        q.poll_tagged(now, tagged(b"old", tag), blocked);
        let expired = q.poll_tagged(
            now + Duration::from_secs(1),
            tagged(b"new", tag),
            |_, _| panic!("expired route must not reach send"),
        );
        assert_eq!(expired.transmit, Transmit::Expired(3));
        assert_eq!(expired.pending, 1);
        assert_eq!(q.discard(), 1);
        assert!(q.entries.iter().all(|entry| entry.tag == VACANT));
        assert!(q.slab.iter().all(|byte| *byte == 0));
        assert_eq!(q.slab.as_ptr(), slab);
        assert_eq!(q.entries.as_ptr(), entries);
    }
}
