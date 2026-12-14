use std::time::{Duration, Instant};

use super::{LIFETIME, RouteLeases};
use crate::protocol::native::{INITIATION_BYTES, NativeMessage};
use crate::session::provisional::{Candidate, Provisional, Token};
use crate::session::{Route, SessionError};

fn route(peer: u8) -> Route {
    Route {
        peer,
        profile: 0,
        address: ([127, 0, 0, 1], 1000 + u16::from(peer)).into(),
    }
}

fn token(now: Instant) -> Token {
    let mut table = Provisional::new().unwrap();
    let mut bytes = [0; INITIATION_BYTES];
    bytes[..4].copy_from_slice(&1_u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&1_u32.to_le_bytes());
    let message = NativeMessage::parse(&bytes, 1500).unwrap();
    table
        .reserve(
            Candidate {
                profile: 0,
                address: route(0).address,
            },
            &message,
            now,
        )
        .unwrap()
        .commit()
}

#[test]
fn reverse_collision_and_dropped_reservation_never_replace_live_entry() {
    let now = Instant::now();
    let mut table = RouteLeases::new().unwrap();
    let first = token(now);
    let second = token(now);
    table
        .reserve(first, 1, 100, route(0), now)
        .unwrap()
        .commit();
    assert_eq!(
        table.reserve(second, 2, 4196, route(1), now).err(),
        Some(SessionError::Capacity)
    );
    {
        let _dropped = table.reserve(second, 2, 101, route(1), now).unwrap();
    }
    assert!(table.by_client(2, now).is_none());
    assert!(table.by_server(101, now).is_none());
    assert!(table.by_server(100, now).unwrap().token == first);
    assert!(table.by_server(4196, now).is_none());

    let expiry = now + LIFETIME;
    assert_eq!(table.expire(expiry), 1);
    table
        .reserve(second, 2, 4196, route(1), expiry)
        .unwrap()
        .commit();
    assert!(table.by_server(100, expiry).is_none());
    assert!(table.by_server(4196, expiry).unwrap().token == second);
}

#[test]
fn future_entry_and_duplicate_keep_absolute_deadline() {
    let now = Instant::now();
    let future = now + Duration::from_secs(1);
    let mut table = RouteLeases::new().unwrap();
    let token = token(now);
    table
        .reserve(token, 1, 100, route(0), future)
        .unwrap()
        .commit();
    assert!(table.by_client(1, now).is_none());
    assert_eq!(table.expire(now), 0);
    assert_eq!(
        table.reserve(token, 1, 100, route(0), now).err(),
        Some(SessionError::Stale)
    );
    let later = future + Duration::from_secs(100);
    table
        .reserve(token, 1, 100, route(0), later)
        .unwrap()
        .commit();
    assert!(table.by_client(1, future + LIFETIME).is_none());
}
