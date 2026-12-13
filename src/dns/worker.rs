use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use super::selection::{Candidates, LookupError, Query};

type Answer = Result<Candidates, LookupError>;

struct Job {
    query: Query,
    reply: SyncSender<Answer>,
}

struct Slot {
    answer: Receiver<Answer>,
    // None means a canceled or expired job. It still owns the single slot.
    deadline: Option<Instant>,
}

/// Reuse one resolver per service. A timed-out libc lookup cannot be interrupted.
/// It holds the single job slot until it returns, without blocking literal IPs.
pub struct Resolver {
    jobs: SyncSender<Job>,
    slot: Option<Slot>,
}

impl Resolver {
    pub fn new() -> Result<Self, LookupError> {
        Self::with_lookup(Query::system_lookup)
    }

    pub(crate) fn with_lookup(
        mut lookup: impl FnMut(Query) -> Answer + Send + 'static,
    ) -> Result<Self, LookupError> {
        let (jobs, requests) = mpsc::sync_channel::<Job>(1);
        thread::Builder::new()
            .name("awg-dns".into())
            .spawn(move || {
                while let Ok(job) = requests.recv() {
                    let _ = job.reply.try_send(lookup(job.query));
                }
            })
            .map_err(|_| LookupError::WorkerUnavailable)?;
        Ok(Self { jobs, slot: None })
    }

    fn dispatch(&mut self, query: Query) -> Result<Receiver<Answer>, LookupError> {
        if let Some(slot) = &self.slot {
            if slot.deadline.is_some() || matches!(slot.answer.try_recv(), Err(TryRecvError::Empty))
            {
                return Err(LookupError::Busy);
            }
            self.slot = None;
        }
        let (reply, result) = mpsc::sync_channel(1);
        self.jobs
            .try_send(Job { query, reply })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => LookupError::Busy,
                mpsc::TrySendError::Disconnected(_) => LookupError::WorkerUnavailable,
            })?;
        Ok(result)
    }

    /// The caller's wait is bounded. An expired answer is never reused.
    /// Failure leaves any currently active endpoint under caller ownership.
    pub fn resolve(&mut self, query: Query, timeout: Duration) -> Answer {
        let start = Instant::now();
        if timeout.is_zero() || start.checked_add(timeout).is_none() {
            return Err(LookupError::Deadline);
        }
        if let Some(address) = query.literal() {
            return query.select([address]);
        }
        let result = self.dispatch(query)?;
        let remaining = timeout.saturating_sub(start.elapsed());
        match result.recv_timeout(remaining) {
            Ok(_) if start.elapsed() >= timeout => Err(LookupError::Deadline),
            Ok(answer) => answer,
            Err(RecvTimeoutError::Disconnected) => Err(LookupError::WorkerUnavailable),
            Err(RecvTimeoutError::Timeout) => {
                self.slot = Some(Slot {
                    answer: result,
                    deadline: None,
                });
                Err(LookupError::Deadline)
            }
        }
    }

    /// Start a periodic hostname check. No second thread on timeout.
    pub(crate) fn begin(&mut self, query: Query, deadline: Instant) -> Result<(), LookupError> {
        if query.literal().is_some() {
            return Err(LookupError::InvalidEndpoint);
        }
        let answer = self.dispatch(query)?;
        self.slot = Some(Slot {
            answer,
            deadline: Some(deadline),
        });
        Ok(())
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(slot) = &mut self.slot {
            slot.deadline = None;
        }
    }

    /// Even a queued result cannot be published at or past the deadline.
    pub(crate) fn poll(&mut self, now: Instant) -> Option<Answer> {
        let slot = self.slot.as_mut()?;
        if now >= slot.deadline? {
            slot.deadline = None;
            return Some(Err(LookupError::Deadline));
        }
        let answer = match slot.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(LookupError::WorkerUnavailable),
        };
        self.slot = None;
        Some(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::{LookupError, Query, Resolver};
    use crate::config::endpoint::RemoteEndpoint;
    use crate::dns::selection::Rotation;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn query(text: &str) -> Query {
        Query::new(
            &RemoteEndpoint::parse(text).unwrap(),
            443,
            None,
            Rotation::Keep,
        )
        .unwrap()
    }

    #[test]
    fn stalled_lookup_is_bounded_and_late_results_are_discarded() {
        let (gate, wait) = mpsc::sync_channel(1);
        let mut lookup = Resolver::with_lookup(move |query| {
            let ip = wait.recv_timeout(Duration::from_secs(5)).unwrap();
            query.select([ip])
        })
        .unwrap();
        let short = Duration::from_millis(10);
        let long = Duration::from_secs(2);
        let first = lookup.resolve(query("a.test:443"), short);
        assert_eq!(first.err(), Some(LookupError::Deadline));
        let busy = lookup.resolve(query("b.test:443"), long);
        assert_eq!(busy.err(), Some(LookupError::Busy));
        assert!(
            lookup
                .resolve(query("[::1]:443"), long)
                .unwrap()
                .v6
                .is_some()
        );
        gate.send("192.0.2.1:1".parse().unwrap()).unwrap();
        gate.send("192.0.2.2:1".parse().unwrap()).unwrap();
        let start = Instant::now();
        loop {
            let result = lookup.resolve(query("b.test:443"), long);
            if matches!(result, Err(LookupError::Busy)) {
                assert!(start.elapsed() < long);
                std::thread::yield_now();
                continue;
            }
            assert_eq!(result.unwrap().v4, Some("192.0.2.2:443".parse().unwrap()));
            break;
        }
    }
    #[test]
    fn nonblocking_cancel_and_deadline_keep_one_slot_and_discard_late_answers() {
        let (release, gate) = mpsc::sync_channel(1);
        let mut resolver = Resolver::with_lookup(move |request| {
            let address = gate.recv_timeout(Duration::from_secs(5)).unwrap();
            request.select([address])
        })
        .unwrap();
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let next = || query("example.test:443");
        resolver.begin(next(), deadline).unwrap();
        for _ in 0..256 {
            assert!(resolver.poll(now).is_none());
            assert_eq!(resolver.begin(next(), deadline), Err(LookupError::Busy));
        }
        assert_eq!(
            resolver.poll(deadline).unwrap().err(),
            Some(LookupError::Deadline)
        );
        assert!(resolver.poll(deadline).is_none());
        assert_eq!(resolver.begin(next(), deadline), Err(LookupError::Busy));
        release.send("192.0.2.1:1".parse().unwrap()).unwrap();
        let begin_next = |worker: &mut Resolver| {
            let limit = Instant::now() + Duration::from_secs(3);
            loop {
                match worker.begin(next(), deadline) {
                    Ok(()) => break,
                    Err(LookupError::Busy) => {
                        assert!(Instant::now() < limit);
                        std::thread::yield_now();
                    }
                    Err(error) => panic!("worker unavailable: {error:?}"),
                }
            }
        };
        begin_next(&mut resolver);
        resolver.cancel();
        assert!(resolver.poll(now).is_none());
        assert_eq!(resolver.begin(next(), deadline), Err(LookupError::Busy));
        release.send("192.0.2.2:1".parse().unwrap()).unwrap();
        begin_next(&mut resolver);
        release.send("192.0.2.3:1".parse().unwrap()).unwrap();
        let limit = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = resolver.poll(now) {
                assert_eq!(result.unwrap().v4, Some("192.0.2.3:443".parse().unwrap()));
                break;
            }
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
    }
}
