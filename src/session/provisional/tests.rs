use std::time::{Duration, Instant};

use super::{CAPACITY, Candidate, Provisional, WAIT};
use crate::protocol::native::{INITIATION_BYTES, NativeMessage};
use crate::session::SessionError;

fn candidate(port: u16) -> Candidate {
    Candidate {
        profile: 0,
        address: ([127, 0, 0, 1], port).into(),
    }
}

fn initiation(sender: u32) -> [u8; INITIATION_BYTES] {
    let mut bytes = [0; INITIATION_BYTES];
    bytes[..4].copy_from_slice(&1_u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&sender.to_le_bytes());
    bytes
}

#[test]
fn full_table_never_evicts_and_expiry_reuses_storage_without_reusing_token() {
    let now = Instant::now();
    let mut table = Provisional::new().unwrap();
    let route = candidate(1000);
    let mut tokens = Vec::new();
    for client in 1..=CAPACITY as u32 {
        let bytes = initiation(client);
        let native = NativeMessage::parse(&bytes, 1500).unwrap();
        tokens.push(table.reserve(route, &native, now).unwrap().commit());
    }
    let bytes = initiation(257);
    let native = NativeMessage::parse(&bytes, 1500).unwrap();
    assert_eq!(
        table.reserve(route, &native, now).err(),
        Some(SessionError::Capacity)
    );
    for (index, token) in tokens.iter().copied().enumerate() {
        assert!(table.resolve(token, index as u32 + 1, now) == Some(route));
    }
    let deadline = now + WAIT;
    assert_eq!(table.expire(deadline), CAPACITY);
    let reused = initiation(1);
    let native = NativeMessage::parse(&reused, 1500).unwrap();
    let new = table.reserve(route, &native, deadline).unwrap().commit();
    assert!(new != tokens[0]);
    assert!(table.resolve(tokens[0], 1, deadline).is_none());
    assert!(table.resolve(new, 1, deadline) == Some(route));
}

#[test]
fn four_probe_limit_conflict_and_retransmission_deadline() {
    let now = Instant::now();
    let mut table = Provisional::new().unwrap();
    let route = candidate(1000);
    let bytes = initiation(1);
    let native = NativeMessage::parse(&bytes, 1500).unwrap();
    let first = table.reserve(route, &native, now).unwrap().commit();
    for client in [257, 513, 769] {
        let bytes = initiation(client);
        let native = NativeMessage::parse(&bytes, 1500).unwrap();
        table.reserve(route, &native, now).unwrap().commit();
    }
    let collision = initiation(1025);
    let collision = NativeMessage::parse(&collision, 1500).unwrap();
    assert_eq!(
        table.reserve(route, &collision, now).err(),
        Some(SessionError::Capacity)
    );
    let later = now + Duration::from_secs(10);
    assert!(table.reserve(route, &native, later).unwrap().commit() == first);
    assert_eq!(
        table.reserve(candidate(2000), &native, later).err(),
        Some(SessionError::Ownership)
    );
    let mut changed = bytes;
    changed[8] = 1;
    let changed = NativeMessage::parse(&changed, 1500).unwrap();
    assert_eq!(
        table.reserve(route, &changed, later).err(),
        Some(SessionError::Ownership)
    );
    assert!(table.resolve(first, 1, now + WAIT).is_none());
}

#[test]
fn uncommitted_foreign_and_backward_observations_do_not_create_candidates() {
    let now = Instant::now();
    let mut table = Provisional::new().unwrap();
    let route = candidate(1000);
    let bytes = initiation(9);
    let native = NativeMessage::parse(&bytes, 1500).unwrap();
    {
        let _reservation = table.reserve(route, &native, now).unwrap();
    }
    assert!(table.capture(9, now).is_none());
    let future = now + Duration::from_secs(1);
    let token = table.reserve(route, &native, future).unwrap().commit();
    assert!(table.capture(9, now).is_none());
    assert_eq!(
        table.reserve(route, &native, now).err(),
        Some(SessionError::Stale)
    );
    assert_eq!(table.expire(now), 0);
    assert!(
        Provisional::new()
            .unwrap()
            .resolve(token, 9, future)
            .is_none()
    );
    assert!(table.resolve(token, 9, future) == Some(route));
}
