//! Offline loopback comparison; not a VPN backend or production implementation.
use std::net::UdpSocket;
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

fn endpoint(generation: u64) -> (Endpoint, UdpSocket) {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver.set_read_timeout(Some(TIMEOUT)).unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.connect(receiver.local_addr().unwrap()).unwrap();
    socket.set_nonblocking(true).unwrap();
    (Endpoint { socket, generation }, receiver)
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

enum Model {
    Locked(RwLock<Endpoint>),
    Shared(RwLock<Arc<Endpoint>>),
    Owned(Owner),
}

impl Model {
    fn new(name: &str, endpoint: Endpoint) -> Self {
        match name {
            "lock" => Self::Locked(RwLock::new(endpoint)),
            "arc" => Self::Shared(RwLock::new(Arc::new(endpoint))),
            "owner" => Self::Owned(Owner::new(endpoint)),
            _ => panic!("unknown candidate"),
        }
    }

    fn send(&self, batch: Batch) -> u64 {
        match self {
            Self::Locked(current) => batch.send(&current.read().unwrap()),
            Self::Shared(current) => {
                let snapshot = Arc::clone(&current.read().unwrap());
                batch.send(&snapshot)
            }
            Self::Owned(owner) => owner.request(Command::Batch(batch)),
        }
    }

    fn replace(&self, next: Endpoint) {
        let generation = next.generation;
        match self {
            Self::Locked(current) => *current.write().unwrap() = next,
            Self::Shared(current) => *current.write().unwrap() = Arc::new(next),
            Self::Owned(owner) => {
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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
