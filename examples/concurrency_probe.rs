//! Offline loopback comparison; not a VPN backend or production implementation.
use std::net::{SocketAddr, UdpSocket};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const LIMIT: usize = 1200;
const TIMEOUT: Duration = Duration::from_secs(2);

struct Endpoint {
    socket: UdpSocket,
    generation: u64,
}

fn listener() -> UdpSocket {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver.set_read_timeout(Some(TIMEOUT)).unwrap();
    receiver
}

fn connect_endpoint(generation: u64, address: SocketAddr) -> Endpoint {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.connect(address).unwrap();
    socket.set_nonblocking(true).unwrap();
    Endpoint { socket, generation }
}

fn endpoint(generation: u64) -> (Endpoint, UdpSocket) {
    let receiver = listener();
    let sender = connect_endpoint(generation, receiver.local_addr().unwrap());
    (sender, receiver)
}

#[derive(Clone, Copy)]
struct Batch {
    first: u64,
    count: usize,
    bytes: usize,
}

impl Batch {
    fn send(self, endpoint: &Endpoint) -> u64 {
        let mut data = [0x5a; LIMIT];
        for i in 0..self.count {
            data[..8].copy_from_slice(&(self.first + i as u64).to_le_bytes());
            assert_eq!(
                endpoint.socket.send(&data[..self.bytes]).unwrap(),
                self.bytes
            );
        }
        endpoint.generation
    }

    fn verify(self, receiver: &UdpSocket) {
        let mut data = [0; LIMIT + 1];
        for i in 0..self.count {
            let size = receiver.recv(&mut data).unwrap();
            assert_eq!(size, self.bytes);
            assert_eq!(&data[..8], &(self.first + i as u64).to_le_bytes());
            assert!(data[8..size].iter().all(|&b| b == 0x5a));
        }
    }
}

enum Command {
    Batch(Batch),
    Replace(Endpoint),
}

struct Owner {
    commands: SyncSender<Command>,
    replies: Receiver<u64>,
    worker: JoinHandle<()>,
}

impl Owner {
    fn new(mut current: Endpoint) -> Self {
        let (commands, inbox) = sync_channel(2);
        let (reply, replies) = sync_channel(1);
        let worker = thread::spawn(move || {
            while let Ok(command) = inbox.recv() {
                let generation = match command {
                    Command::Batch(batch) => batch.send(&current),
                    Command::Replace(next) => {
                        current = next;
                        current.generation
                    }
                };
                if reply.send(generation).is_err() {
                    break;
                }
            }
        });
        Self {
            commands,
            replies,
            worker,
        }
    }

    fn request(&self, command: Command) -> u64 {
        self.commands.send(command).unwrap();
        self.replies.recv_timeout(TIMEOUT).unwrap()
    }

    fn finish(self) {
        drop(self.commands);
        drop(self.replies);
        self.worker.join().unwrap();
    }
}

enum SharedModel {
    Locked(RwLock<Endpoint>),
    Snapshot(RwLock<Arc<Endpoint>>),
}

impl SharedModel {
    fn new(name: &str, endpoint: Endpoint) -> Self {
        match name {
            "lock" => Self::Locked(RwLock::new(endpoint)),
            "arc" => Self::Snapshot(RwLock::new(Arc::new(endpoint))),
            _ => panic!("unknown shared candidate"),
        }
    }

    fn send(&self, batch: Batch) -> u64 {
        match self {
            Self::Locked(current) => batch.send(&current.read().unwrap()),
            Self::Snapshot(current) => {
                let snapshot = Arc::clone(&current.read().unwrap());
                batch.send(&snapshot)
            }
        }
    }

    fn replace(&self, next: Endpoint) {
        match self {
            Self::Locked(current) => *current.write().unwrap() = next,
            Self::Snapshot(current) => *current.write().unwrap() = Arc::new(next),
        }
    }
}

enum Model {
    Shared(SharedModel),
    Owned(Owner),
}

impl Model {
    fn new(name: &str, endpoint: Endpoint) -> Self {
        match name {
            "lock" | "arc" => Self::Shared(SharedModel::new(name, endpoint)),
            "owner" => Self::Owned(Owner::new(endpoint)),
            _ => panic!("unknown candidate"),
        }
    }

    fn send(&self, batch: Batch) -> u64 {
        match self {
            Self::Shared(current) => current.send(batch),
            Self::Owned(owner) => owner.request(Command::Batch(batch)),
        }
    }

    fn replace(&self, next: Endpoint) {
        match self {
            Self::Shared(current) => current.replace(next),
            Self::Owned(owner) => {
                let generation = next.generation;
                assert_eq!(owner.request(Command::Replace(next)), generation);
            }
        }
    }

    fn finish(self) {
        if let Self::Owned(owner) = self {
            owner.finish();
        }
    }
}

fn batch(first: u64, count: usize, bytes: usize) -> Batch {
    assert!((1..=32).contains(&count));
    assert!((8..=LIMIT).contains(&bytes));
    Batch {
        first,
        count,
        bytes,
    }
}

fn verify_replacement(name: &str) {
    let (old, old_rx) = endpoint(1);
    let model = Model::new(name, old);
    let first = batch(0, 3, 128);
    assert_eq!(model.send(first), 1);
    first.verify(&old_rx);
    let (next, new_rx) = endpoint(2);
    model.replace(next);
    let second = batch(3, 3, 128);
    assert_eq!(model.send(second), 2);
    second.verify(&new_rx);
    model.finish();
}

fn measure(name: &str, count: usize, bytes: usize) {
    const SAMPLES: usize = 1024;
    let (initial, receiver) = endpoint(1);
    let model = Model::new(name, initial);
    for i in 0..32 {
        let b = batch(i * count as u64, count, bytes);
        assert_eq!(model.send(b), 1);
        b.verify(&receiver);
    }
    let mut latencies = [0u128; SAMPLES];
    let begin = Instant::now();
    for (i, latency) in latencies.iter_mut().enumerate() {
        let b = batch(i as u64 * count as u64, count, bytes);
        let start = Instant::now();
        assert_eq!(model.send(b), 1);
        b.verify(&receiver);
        *latency = start.elapsed().as_nanos();
    }
    let elapsed = begin.elapsed().as_nanos();
    latencies.sort_unstable();
    println!(
        "{name},{count},{bytes},{},{elapsed},{},{}",
        SAMPLES * count,
        latencies[SAMPLES / 2],
        latencies[(SAMPLES * 99).div_ceil(100) - 1]
    );
    model.finish();
}

fn expect_empty(receiver: &UdpSocket) {
    let mut buffer = [0; LIMIT + 1];
    receiver.set_nonblocking(true).unwrap();
    let error = receiver.recv(&mut buffer).unwrap_err();
    receiver.set_nonblocking(false).unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
}

struct ChurnSamples {
    delivery: Vec<u128>,
    publication: Vec<u128>,
    old: usize,
}

fn churn(name: &str, count: usize, bytes: usize, rounds: usize) -> ChurnSamples {
    assert!((1..=512).contains(&rounds));
    let receivers = [listener(), listener()];
    let addresses = [
        receivers[0].local_addr().unwrap(),
        receivers[1].local_addr().unwrap(),
    ];
    let model = SharedModel::new(name, connect_endpoint(0, addresses[0]));
    let mut result = ChurnSamples {
        delivery: Vec::with_capacity(rounds),
        publication: Vec::with_capacity(rounds),
        old: 0,
    };
    thread::scope(|scope| {
        let (ready_tx, ready_rx) = sync_channel(1);
        let (go_tx, go_rx) = sync_channel(1);
        let (done_tx, done_rx) = sync_channel(1);
        let controller_model = &model;
        let controller = scope.spawn(move || {
            for generation in 1..=rounds as u64 {
                // Socket creation is outside the publication timer.
                let next = connect_endpoint(generation, addresses[(generation % 2) as usize]);
                ready_tx.send(()).unwrap();
                go_rx.recv_timeout(TIMEOUT).unwrap();
                let start = Instant::now();
                controller_model.replace(next);
                done_tx.send(start.elapsed().as_nanos()).unwrap();
            }
        });
        for i in 0..rounds {
            let b = batch((i * count) as u64, count, bytes);
            ready_rx.recv_timeout(TIMEOUT).unwrap();
            go_tx.send(()).unwrap();
            let start = Instant::now();
            let generation = model.send(b);
            assert!(generation == i as u64 || generation == i as u64 + 1);
            b.verify(&receivers[(generation % 2) as usize]);
            result.delivery.push(start.elapsed().as_nanos());
            result.old += usize::from(generation == i as u64);
            result
                .publication
                .push(done_rx.recv_timeout(TIMEOUT).unwrap());
        }
        controller.join().unwrap();
    });
    for receiver in &receivers {
        expect_empty(receiver);
    }
    result
}

fn percentile(samples: &mut [u128], percent: usize) -> u128 {
    samples.sort_unstable();
    samples[(samples.len() * percent).div_ceil(100) - 1]
}

fn measure_churn(name: &str, count: usize, bytes: usize) {
    const ROUNDS: usize = 512;
    let mut samples = churn(name, count, bytes, ROUNDS);
    let send_p50 = percentile(&mut samples.delivery, 50);
    let send_p99 = percentile(&mut samples.delivery, 99);
    let publish_p50 = percentile(&mut samples.publication, 50);
    let publish_p99 = percentile(&mut samples.publication, 99);
    println!(
        "{name},{count},{bytes},{ROUNDS},{},{},{},{send_p50},{send_p99},{publish_p50},{publish_p99}",
        ROUNDS * count,
        samples.old,
        ROUNDS - samples.old
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "churn") {
        assert_eq!(args.len(), 4, "churn candidate batch_size payload_bytes");
        measure_churn(&args[1], args[2].parse().unwrap(), args[3].parse().unwrap());
        return;
    }
    assert_eq!(args.len(), 3, "candidate batch_size payload_bytes");
    let count = args[1].parse().unwrap();
    let bytes = args[2].parse().unwrap();
    verify_replacement(&args[0]);
    measure(&args[0], count, bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Barrier, TryLockError};

    #[test]
    fn all_models_deliver_before_and_after_replacement() {
        for name in ["lock", "arc", "owner"] {
            verify_replacement(name);
        }
    }

    #[test]
    fn lock_keeps_writer_out_until_selected_batch_finishes() {
        let (old, receiver) = endpoint(1);
        let shared = RwLock::new(old);
        let selected = Barrier::new(2);
        let release = Barrier::new(2);
        let b = batch(7, 3, 128);
        thread::scope(|scope| {
            let sender = scope.spawn(|| {
                let guard = shared.read().unwrap();
                selected.wait();
                release.wait();
                assert_eq!(b.send(&guard), 1);
            });
            selected.wait();
            let blocked = matches!(shared.try_write(), Err(TryLockError::WouldBlock));
            release.wait();
            sender.join().unwrap();
            assert!(blocked);
        });
        b.verify(&receiver);
        let (next, next_rx) = endpoint(2);
        *shared.write().unwrap() = next;
        assert_eq!(b.send(&shared.read().unwrap()), 2);
        b.verify(&next_rx);
    }

    #[test]
    fn arc_snapshot_survives_two_replacements() {
        let (old, old_rx) = endpoint(1);
        let current = RwLock::new(Arc::new(old));
        let selected = Barrier::new(2);
        let release = Barrier::new(2);
        let b = batch(9, 3, 128);
        let (second, _second_rx) = endpoint(2);
        let (third, third_rx) = endpoint(3);
        thread::scope(|scope| {
            let sender = scope.spawn(|| {
                let snapshot = Arc::clone(&current.read().unwrap());
                selected.wait();
                release.wait();
                assert_eq!(b.send(&snapshot), 1);
            });
            selected.wait();
            *current.write().unwrap() = Arc::new(second);
            *current.write().unwrap() = Arc::new(third);
            release.wait();
            sender.join().unwrap();
        });
        b.verify(&old_rx);
        let latest = Arc::clone(&current.read().unwrap());
        assert_eq!(b.send(&latest), 3);
        b.verify(&third_rx);
    }

    #[test]
    fn arc_keeps_one_destination_across_mid_batch_replacement() {
        let (old, old_rx) = endpoint(1);
        let current = RwLock::new(Arc::new(old));
        let snapshot = Arc::clone(&current.read().unwrap());
        assert_eq!(batch(0, 1, 128).send(&snapshot), 1);
        let (next, new_rx) = endpoint(2);
        *current.write().unwrap() = Arc::new(next);
        assert_eq!(batch(1, 2, 128).send(&snapshot), 1);
        batch(0, 3, 128).verify(&old_rx);
        expect_empty(&old_rx);
        expect_empty(&new_rx);
        let latest = Arc::clone(&current.read().unwrap());
        assert_eq!(batch(3, 1, 128).send(&latest), 2);
        batch(3, 1, 128).verify(&new_rx);
        expect_empty(&new_rx);
    }

    #[test]
    fn concurrent_endpoint_churn_preserves_delivery() {
        for name in ["lock", "arc"] {
            let samples = churn(name, 3, 128, 64);
            assert_eq!(samples.delivery.len(), 64);
            assert_eq!(samples.publication.len(), 64);
        }
    }

    #[test]
    fn owner_processes_batch_and_replacement_in_fifo_order() {
        let (old, old_rx) = endpoint(1);
        let owner = Owner::new(old);
        let (next, new_rx) = endpoint(2);
        let b = batch(13, 3, 128);
        owner.commands.send(Command::Batch(b)).unwrap();
        owner.commands.send(Command::Replace(next)).unwrap();
        assert_eq!(owner.replies.recv_timeout(TIMEOUT).unwrap(), 1);
        assert_eq!(owner.replies.recv_timeout(TIMEOUT).unwrap(), 2);
        assert_eq!(owner.request(Command::Batch(b)), 2);
        b.verify(&old_rx);
        b.verify(&new_rx);
        owner.finish();
    }
}

#[cfg(test)]
mod retirement {
    use super::{Batch, Endpoint, TIMEOUT, batch, connect_endpoint, endpoint, expect_empty};
    use std::sync::mpsc::{Receiver, TrySendError, sync_channel};
    use std::sync::{Arc, RwLock, Weak};
    use std::thread;

    #[derive(Debug, PartialEq, Eq)]
    enum Outcome {
        Sent,
        Stale,
        FailedCurrent,
        FailedRetired,
        Stopped,
    }

    #[derive(Clone, Copy)]
    struct Ticket {
        generation: u64,
        batch: Batch,
    }

    fn ticket(generation: u64, first: u64) -> Ticket {
        Ticket {
            generation,
            batch: batch(first, 3, 128),
        }
    }

    struct Live {
        current: Option<Arc<Endpoint>>,
        recovery: bool,
    }

    struct State(RwLock<Live>);

    impl State {
        fn new(initial: Endpoint) -> Self {
            Self(RwLock::new(Live {
                current: Some(Arc::new(initial)),
                recovery: false,
            }))
        }

        fn publish(&self, next: Endpoint) -> bool {
            let mut state = self.0.write().unwrap();
            let Some(current) = &state.current else {
                return false;
            };
            if next.generation <= current.generation {
                return false;
            }
            state.current = Some(Arc::new(next));
            state.recovery = false;
            true
        }

        fn select(&self, generation: u64) -> Result<Arc<Endpoint>, Outcome> {
            let state = self.0.read().unwrap();
            match &state.current {
                Some(current) if current.generation == generation => Ok(Arc::clone(current)),
                Some(_) => Err(Outcome::Stale),
                None => Err(Outcome::Stopped),
            }
        }

        fn failure(&self, generation: u64) -> Outcome {
            let mut state = self.0.write().unwrap();
            if state
                .current
                .as_ref()
                .is_some_and(|current| current.generation == generation)
            {
                state.recovery = true;
                Outcome::FailedCurrent
            } else {
                Outcome::FailedRetired
            }
        }

        fn recovery(&self) -> bool {
            self.0.read().unwrap().recovery
        }

        fn witness(&self) -> Weak<Endpoint> {
            Arc::downgrade(self.0.read().unwrap().current.as_ref().unwrap())
        }

        fn stop(&self) {
            let mut state = self.0.write().unwrap();
            state.current = None;
            state.recovery = false;
        }
    }

    // Only the single consumer selects a resource. Queued work has no Arc.
    struct Worker<'a> {
        state: &'a State,
        inbox: Receiver<Ticket>,
    }

    impl Worker<'_> {
        fn next(&mut self, send: impl FnOnce(&Endpoint, Batch) -> Result<(), ()>) -> Outcome {
            let ticket = self.inbox.recv_timeout(TIMEOUT).unwrap();
            let selected = match self.state.select(ticket.generation) {
                Ok(selected) => selected,
                Err(outcome) => return outcome,
            };
            match send(&selected, ticket.batch) {
                Ok(()) => Outcome::Sent,
                Err(()) => self.state.failure(selected.generation),
            }
        }
    }

    fn deliver(resource: &Endpoint, batch: Batch) -> Result<(), ()> {
        assert_eq!(batch.send(resource), resource.generation);
        Ok(())
    }

    #[test]
    fn one_selected_batch_bounds_retired_resource_count() {
        let (old, old_rx) = endpoint(1);
        let (second, second_rx) = endpoint(2);
        let address = second_rx.local_addr().unwrap();
        let state = State::new(old);
        let mut witnesses = vec![state.witness()];
        let (tx, inbox) = sync_channel(2);
        let (selected_tx, selected_rx) = sync_channel(1);
        let (release_tx, release_rx) = sync_channel(1);
        tx.send(ticket(1, 0)).unwrap();
        thread::scope(|scope| {
            let state_ref = &state;
            let sender = scope.spawn(move || {
                let mut worker = Worker {
                    state: state_ref,
                    inbox,
                };
                worker.next(|resource, batch| {
                    selected_tx.send(()).unwrap();
                    release_rx.recv_timeout(TIMEOUT).unwrap();
                    deliver(resource, batch)
                })
            });
            selected_rx.recv_timeout(TIMEOUT).unwrap();
            assert!(state.publish(second));
            witnesses.push(state.witness());
            for generation in 3..=65 {
                assert!(state.publish(connect_endpoint(generation, address)));
                witnesses.push(state.witness());
                assert_eq!(
                    witnesses.iter().filter(|w| w.upgrade().is_some()).count(),
                    2
                );
            }
            release_tx.send(()).unwrap();
            assert_eq!(sender.join().unwrap(), Outcome::Sent);
        });
        batch(0, 3, 128).verify(&old_rx);
        expect_empty(&second_rx);
        assert!(witnesses[0].upgrade().is_none());
        assert_eq!(
            witnesses.iter().filter(|w| w.upgrade().is_some()).count(),
            1
        );
        state.stop();
        assert!(witnesses.iter().all(|w| w.upgrade().is_none()));
    }

    #[test]
    fn queue_is_bounded_and_stale_tickets_are_not_rerouted() {
        let (old, old_rx) = endpoint(1);
        let state = State::new(old);
        let retired = state.witness();
        let (tx, inbox) = sync_channel(2);
        tx.try_send(ticket(1, 0)).unwrap();
        tx.try_send(ticket(1, 3)).unwrap();
        assert!(matches!(
            tx.try_send(ticket(1, 6)),
            Err(TrySendError::Full(_))
        ));
        let (next, new_rx) = endpoint(2);
        assert!(state.publish(next));
        assert!(retired.upgrade().is_none());
        let mut worker = Worker {
            state: &state,
            inbox,
        };
        for _ in 0..2 {
            assert_eq!(worker.next(deliver), Outcome::Stale);
        }
        tx.try_send(ticket(2, 9)).unwrap();
        assert_eq!(worker.next(deliver), Outcome::Sent);
        batch(9, 3, 128).verify(&new_rx);
        expect_empty(&old_rx);
        expect_empty(&new_rx);
    }

    #[test]
    fn retired_failure_cannot_request_recovery_of_new_generation() {
        let (old, _old_rx) = endpoint(1);
        let (next, new_rx) = endpoint(2);
        let state = State::new(old);
        let (tx, inbox) = sync_channel(2);
        let mut worker = Worker {
            state: &state,
            inbox,
        };
        tx.send(ticket(1, 0)).unwrap();
        let failed = worker.next(|_, _| {
            assert!(state.publish(next));
            Err(())
        });
        assert_eq!(failed, Outcome::FailedRetired);
        assert!(!state.recovery());

        tx.send(ticket(2, 3)).unwrap();
        assert_eq!(worker.next(|_, _| Err(())), Outcome::FailedCurrent);
        assert!(state.recovery());

        let (third, third_rx) = endpoint(3);
        assert!(state.publish(third));
        assert!(!state.recovery());
        tx.send(ticket(3, 6)).unwrap();
        assert_eq!(worker.next(deliver), Outcome::Sent);
        batch(6, 3, 128).verify(&third_rx);
        expect_empty(&new_rx);
        expect_empty(&third_rx);
    }

    #[test]
    fn stop_retires_selection_and_rejects_all_later_work() {
        let (old, old_rx) = endpoint(1);
        let state = State::new(old);
        let retired = state.witness();
        let (tx, inbox) = sync_channel(2);
        let mut worker = Worker {
            state: &state,
            inbox,
        };
        tx.send(ticket(1, 0)).unwrap();
        tx.send(ticket(1, 3)).unwrap();
        let failed = worker.next(|_, _| {
            state.stop();
            assert!(retired.upgrade().is_some());
            Err(())
        });
        assert_eq!(failed, Outcome::FailedRetired);
        assert!(retired.upgrade().is_none());
        assert!(!state.recovery());
        assert_eq!(worker.next(deliver), Outcome::Stopped);
        let (next, new_rx) = endpoint(2);
        assert!(!state.publish(next));
        expect_empty(&old_rx);
        expect_empty(&new_rx);
    }

    #[test]
    fn generations_cannot_roll_back_or_repeat() {
        let (initial, receiver) = endpoint(2);
        let state = State::new(initial);
        let address = receiver.local_addr().unwrap();
        assert!(!state.publish(connect_endpoint(1, address)));
        assert!(!state.publish(connect_endpoint(2, address)));
        let selected = state.select(2).unwrap();
        assert_eq!(batch(0, 3, 128).send(&selected), 2);
        batch(0, 3, 128).verify(&receiver);
        expect_empty(&receiver);
    }
}
