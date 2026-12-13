//! Test-only acceptance model for bounded payload ownership and submission.
use std::collections::VecDeque;
use std::io::{self, ErrorKind};
use std::net::UdpSocket;
use std::sync::mpsc::sync_channel;
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::Duration;

const MAX_QUEUED: usize = 2;
const MAX_BATCH: usize = 32;
const MAX_PACKET: usize = 1200;
const BYTE_LIMIT: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_INTERRUPTS: usize = 3;

struct Payload {
    bytes: Box<[u8]>,
    packet_size: usize,
}

impl Payload {
    fn new(count: usize, packet_size: usize, first: u64) -> Self {
        let mut bytes = vec![0x5a; count * packet_size].into_boxed_slice();
        for (i, packet) in bytes.chunks_exact_mut(packet_size).enumerate() {
            packet[..8].copy_from_slice(&(first + i as u64).to_le_bytes());
        }
        Self { bytes, packet_size }
    }

    fn count(&self) -> usize {
        self.bytes.len() / self.packet_size
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Admit {
    Accepted,
    Invalid,
    Full,
    ByteLimit,
    Stopped,
}

struct Inner {
    pending: VecDeque<Payload>,
    charged: usize,
    active: bool,
    stopped: bool,
}

struct Queue {
    inner: Mutex<Inner>,
    changed: Condvar,
}

enum Take<'a> {
    Work(Lease<'a>),
    Idle,
    Stopped,
}

struct Lease<'a> {
    queue: &'a Queue,
    payload: Option<Payload>,
}

impl Lease<'_> {
    fn payload(&self) -> &Payload {
        self.payload.as_ref().unwrap()
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let payload = self.payload.take().unwrap();
        let size = payload.bytes.len();
        // Release the owned allocation before returning its budget.
        drop(payload);
        let mut inner = self.queue.inner.lock().unwrap();
        inner.charged -= size;
        inner.active = false;
        self.queue.changed.notify_all();
    }
}

impl Queue {
    fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                pending: VecDeque::with_capacity(MAX_QUEUED),
                charged: 0,
                active: false,
                stopped: false,
            }),
            changed: Condvar::new(),
        }
    }

    fn admit(&self, count: usize, packet_size: usize, first: u64) -> Admit {
        if !(1..=MAX_BATCH).contains(&count)
            || !(8..=MAX_PACKET).contains(&packet_size)
            || first.checked_add(count as u64 - 1).is_none()
        {
            return Admit::Invalid;
        }
        let size = count * packet_size;
        let mut inner = self.inner.lock().unwrap();
        if inner.stopped {
            return Admit::Stopped;
        }
        if inner.pending.len() == MAX_QUEUED {
            return Admit::Full;
        }
        if size > BYTE_LIMIT - inner.charged {
            return Admit::ByteLimit;
        }
        let payload = Payload::new(count, packet_size, first);
        inner.pending.push_back(payload);
        inner.charged += size;
        self.changed.notify_one();
        Admit::Accepted
    }

    fn take(&self) -> Take<'_> {
        let inner = self.inner.lock().unwrap();
        let (mut inner, _) = self
            .changed
            .wait_timeout_while(inner, TIMEOUT, |state| {
                !state.stopped && (state.pending.is_empty() || state.active)
            })
            .unwrap();
        if inner.stopped {
            return Take::Stopped;
        }
        if inner.active {
            return Take::Idle;
        }
        match inner.pending.pop_front() {
            Some(payload) => {
                inner.active = true;
                Take::Work(Lease {
                    queue: self,
                    payload: Some(payload),
                })
            }
            None => Take::Idle,
        }
    }

    fn stop(&self) -> usize {
        let mut inner = self.inner.lock().unwrap();
        inner.stopped = true;
        let mut discarded = 0;
        while let Some(payload) = inner.pending.pop_front() {
            let size = payload.bytes.len();
            discarded += payload.count();
            drop(payload);
            inner.charged -= size;
        }
        self.changed.notify_all();
        discarded
    }

    fn stopped(&self) -> bool {
        self.inner.lock().unwrap().stopped
    }

    fn usage(&self) -> (usize, usize, bool) {
        let inner = self.inner.lock().unwrap();
        (inner.charged, inner.pending.len(), inner.active)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum End {
    Complete,
    Backpressure,
    Interrupted,
    Fatal,
    NoProgress,
    InvalidCount,
    Cancelled,
}

#[derive(Debug, PartialEq, Eq)]
struct Report {
    accepted: usize,
    unresolved: usize,
    end: End,
}

// Models a batch syscall reporting the number of whole datagrams accepted.
// Invalid backend counts make the suffix unresolved, not proven undelivered.
fn submit(
    queue: &Queue,
    payload: &Payload,
    mut send: impl FnMut(&[u8], usize) -> io::Result<usize>,
) -> Report {
    let count = payload.count();
    let mut accepted = 0;
    let mut interrupts = 0;
    let end = loop {
        if accepted == count {
            break End::Complete;
        }
        if queue.stopped() {
            break End::Cancelled;
        }
        let suffix = &payload.bytes[accepted * payload.packet_size..];
        match send(suffix, payload.packet_size) {
            Ok(0) => break End::NoProgress,
            Ok(n) if n <= count - accepted => {
                accepted += n;
                interrupts = 0;
            }
            Ok(_) => break End::InvalidCount,
            Err(error) if error.kind() == ErrorKind::WouldBlock => break End::Backpressure,
            Err(error) if error.kind() == ErrorKind::Interrupted => {
                interrupts += 1;
                if interrupts == MAX_INTERRUPTS {
                    break End::Interrupted;
                }
            }
            Err(_) => break End::Fatal,
        }
    };
    Report {
        accepted,
        unresolved: count - accepted,
        end,
    }
}

fn selected(queue: &Queue) -> Lease<'_> {
    match queue.take() {
        Take::Work(lease) => lease,
        _ => panic!("expected selected work"),
    }
}

fn assert_report(report: Report, accepted: usize, unresolved: usize, end: End) {
    assert_eq!(
        report,
        Report {
            accepted,
            unresolved,
            end,
        }
    );
}

#[test]
fn byte_limit_includes_selected_payload_until_release() {
    let queue = Queue::new();
    assert_eq!(queue.admit(3, 1000, 0), Admit::Accepted);
    let lease = selected(&queue);
    assert_eq!(queue.usage(), (3000, 0, true));
    assert_eq!(queue.admit(2, 600, 3), Admit::ByteLimit);
    assert_eq!(queue.admit(1, 1000, 3), Admit::Accepted);
    assert_eq!(queue.usage(), (4000, 1, true));
    drop(lease);
    assert_eq!(queue.usage(), (1000, 1, false));
    assert_eq!(queue.admit(3, 1000, 4), Admit::Accepted);
    assert_eq!(queue.admit(1, 8, 7), Admit::Full);
    assert_eq!(queue.stop(), 4);
    assert_eq!(queue.usage(), (0, 0, false));
}

#[test]
fn invalid_sizes_and_overflow_do_not_charge_budget() {
    let queue = Queue::new();
    for (count, size, first) in [
        (0, 8, 0),
        (33, 8, 0),
        (1, 7, 0),
        (1, 1201, 0),
        (2, 8, u64::MAX),
    ] {
        assert_eq!(queue.admit(count, size, first), Admit::Invalid);
    }
    assert_eq!(queue.admit(32, 1200, 0), Admit::ByteLimit);
    assert_eq!(queue.usage(), (0, 0, false));
}

fn first_sequence(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes[..8].try_into().unwrap())
}

#[test]
fn partial_progress_and_interrupt_never_resubmit_accepted_prefix() {
    let queue = Queue::new();
    assert_eq!(queue.admit(4, 128, 10), Admit::Accepted);
    let lease = selected(&queue);
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver.set_read_timeout(Some(TIMEOUT)).unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender.connect(receiver.local_addr().unwrap()).unwrap();
    sender.set_nonblocking(true).unwrap();
    let mut calls = 0;
    let report = submit(&queue, lease.payload(), |suffix, size| {
        calls += 1;
        let expected = if calls == 1 { 10 } else { 12 };
        assert_eq!(first_sequence(suffix), expected);
        if calls == 2 {
            return Err(ErrorKind::Interrupted.into());
        }
        for packet in suffix.chunks_exact(size).take(2) {
            assert_eq!(sender.send(packet).unwrap(), size);
        }
        Ok(2)
    });
    assert_report(report, 4, 0, End::Complete);
    assert_eq!(calls, 3);
    for sequence in 10..14 {
        let mut packet = [0; 129];
        let length = receiver.recv(&mut packet).unwrap();
        assert_eq!(length, 128);
        assert_eq!(first_sequence(&packet), sequence);
        assert!(packet[8..length].iter().all(|&b| b == 0x5a));
    }
    receiver.set_nonblocking(true).unwrap();
    assert_eq!(
        receiver.recv(&mut [0; 129]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    drop(lease);
    assert_eq!(queue.usage(), (0, 0, false));
}

#[test]
fn backpressure_accounts_for_remaining_suffix_without_spin() {
    let queue = Queue::new();
    assert_eq!(queue.admit(4, 128, 20), Admit::Accepted);
    let lease = selected(&queue);
    let mut calls = 0;
    let report = submit(&queue, lease.payload(), |suffix, _| {
        calls += 1;
        match calls {
            1 => Ok(1),
            2 => {
                assert_eq!(first_sequence(suffix), 21);
                Err(ErrorKind::WouldBlock.into())
            }
            _ => panic!("unexpected retry"),
        }
    });
    assert_report(report, 1, 3, End::Backpressure);
    assert_eq!(calls, 2);
    drop(lease);
    assert_eq!(queue.usage(), (0, 0, false));
}

#[test]
fn malformed_and_nonprogressing_backend_results_are_bounded() {
    let queue = Queue::new();
    assert_eq!(queue.admit(3, 128, 0), Admit::Accepted);
    let lease = selected(&queue);
    let payload = lease.payload();
    assert_report(submit(&queue, payload, |_, _| Ok(0)), 0, 3, End::NoProgress);
    assert_report(
        submit(&queue, payload, |_, _| Ok(4)),
        0,
        3,
        End::InvalidCount,
    );
    let mut attempts = 0;
    let report = submit(&queue, payload, |_, _| {
        attempts += 1;
        Err(ErrorKind::Interrupted.into())
    });
    assert_report(report, 0, 3, End::Interrupted);
    assert_eq!(attempts, MAX_INTERRUPTS);
    assert_report(
        submit(&queue, payload, |_, _| Err(ErrorKind::BrokenPipe.into())),
        0,
        3,
        End::Fatal,
    );
}

#[test]
fn stop_drains_queue_cancels_suffix_and_releases_budget() {
    let queue = Queue::new();
    assert_eq!(queue.admit(4, 128, 0), Admit::Accepted);
    assert_eq!(queue.admit(2, 128, 4), Admit::Accepted);
    let (selected_tx, selected_rx) = sync_channel(1);
    let (resume_tx, resume_rx) = sync_channel(1);
    let (done_tx, done_rx) = sync_channel(1);
    thread::scope(|scope| {
        let queue_ref = &queue;
        let worker = scope.spawn(move || {
            let lease = selected(queue_ref);
            let report = submit(queue_ref, lease.payload(), |suffix, _| {
                assert_eq!(first_sequence(suffix), 0);
                selected_tx.send(()).unwrap();
                resume_rx.recv_timeout(TIMEOUT).unwrap();
                Ok(1)
            });
            drop(lease);
            done_tx.send(report).unwrap();
            assert!(matches!(queue_ref.take(), Take::Stopped));
        });
        selected_rx.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(queue.usage(), (768, 1, true));
        assert_eq!(queue.stop(), 2);
        assert_eq!(queue.usage(), (512, 0, true));
        assert_eq!(queue.admit(1, 128, 6), Admit::Stopped);
        resume_tx.send(()).unwrap();
        assert_report(
            done_rx.recv_timeout(TIMEOUT).unwrap(),
            1,
            3,
            End::Cancelled,
        );
        worker.join().unwrap();
    });
    assert_eq!(queue.usage(), (0, 0, false));
    assert_eq!(queue.stop(), 0);
}

#[test]
fn stop_wakes_idle_consumer() {
    let queue = Queue::new();
    let (ready_tx, ready_rx) = sync_channel(1);
    let (done_tx, done_rx) = sync_channel(1);
    thread::scope(|scope| {
        let queue_ref = &queue;
        let worker = scope.spawn(move || {
            ready_tx.send(()).unwrap();
            assert!(matches!(queue_ref.take(), Take::Stopped));
            done_tx.send(()).unwrap();
        });
        ready_rx.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(queue.stop(), 0);
        done_rx.recv_timeout(TIMEOUT).unwrap();
        worker.join().unwrap();
    });
    assert_eq!(queue.usage(), (0, 0, false));
}
