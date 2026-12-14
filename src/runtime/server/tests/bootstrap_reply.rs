use std::io::ErrorKind;
use std::time::{Duration, Instant};

use super::fixtures::{client, core, encode, handshake, profiles, server_values};
use super::{admit, establish, route};
use crate::config::general::Mode;
use crate::protocol::native::NativeMessage;
use crate::protocol::wire::FrameError;
use crate::runtime::server::bootstrap::{Bootstrap, BootstrapError};
use crate::runtime::server::{ServerCore, ServerError};
use crate::session::provisional::{Candidate, Token};

fn open(
    bootstrap: &mut Bootstrap,
    server: &ServerCore,
    index: u32,
    profile: u8,
    port: u16,
    now: Instant,
) -> Token {
    let source = Candidate {
        profile,
        address: ([127, 0, 0, 1], port).into(),
    };
    let init = handshake(1, index, 0, 1);
    let wire = encode(&client(0, profile), &init);
    let mut output = [0; 1500];
    bootstrap
        .forward_initiation(server, source, &wire, &mut output, now, |bytes| {
            Ok(bytes.len())
        })
        .unwrap()
}

fn cookie(receiver: u32) -> [u8; 64] {
    let mut bytes = [0x5a; 64];
    bytes[..4].copy_from_slice(&3_u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&receiver.to_le_bytes());
    bytes
}

#[test]
fn response_is_published_only_after_complete_send_and_never_admits_session() {
    let server = core();
    let mut bootstrap = Bootstrap::new(&server).unwrap();
    let now = Instant::now();
    let token = open(&mut bootstrap, &server, 10, 1, 101, now);
    let bytes = handshake(2, 100, 10, 3);
    let native = NativeMessage::parse(&bytes, 1500).unwrap();
    let mut output = [0; 1500];

    let failed = bootstrap.forward_response(&server, token, &native, &mut output, now, |_, _| {
        Err(ErrorKind::WouldBlock.into())
    });
    assert!(matches!(failed, Err(BootstrapError::Io(_))));
    assert!(bootstrap.sent_response(&server, token, 10, now).is_none());
    let short = bootstrap.forward_response(&server, token, &native, &mut output, now, |_, wire| {
        Ok(wire.len() - 1)
    });
    assert!(
        matches!(short, Err(BootstrapError::Io(error)) if error.kind() == ErrorKind::WriteZero)
    );
    assert!(bootstrap.sent_response(&server, token, 10, now).is_none());
    let hint = bootstrap
        .forward_response(
            &server,
            token,
            &native,
            &mut output,
            now,
            |address, wire| {
                assert_eq!(address, "127.0.0.1:101".parse().unwrap());
                assert_eq!(wire[..4], 202_u32.to_le_bytes());
                let mut decoded = [0; 1500];
                let converted = client(1, 1).decode(wire, &mut decoded).unwrap();
                assert_eq!(&decoded[..converted.length], native.as_bytes());
                Ok(wire.len())
            },
        )
        .unwrap();
    assert!(hint.route == route(1, 1, "127.0.0.1:101"));
    assert_eq!(hint.server_index, 100);
    assert!(server.sessions.lookup(10, now).is_none());
    let stored = bootstrap.sent_response(&server, token, 10, now).unwrap();
    assert!(stored.route == hint.route);

    let later = now + Duration::from_secs(14);
    bootstrap
        .forward_response(&server, token, &native, &mut output, later, |_, wire| {
            Ok(wire.len())
        })
        .unwrap();
    assert!(bootstrap.sent_response(&server, token, 10, later).is_some());
    assert!(
        bootstrap
            .sent_response(&server, token, 10, now + Duration::from_secs(15))
            .is_none()
    );
}

#[test]
fn cookie_uses_only_candidate_profile_without_promotion_or_refresh() {
    let server = core();
    let mut bootstrap = Bootstrap::new(&server).unwrap();
    let now = Instant::now();
    let token = open(&mut bootstrap, &server, 10, 1, 101, now);
    let bytes = cookie(10);
    let native = NativeMessage::parse(&bytes, 1500).unwrap();
    let mut output = [0; 1500];
    let later = now + Duration::from_secs(14);
    assert!(bootstrap.capture_cookie(&native, later) == Some(token));
    assert!(bootstrap.capture_response(&native, later).is_none());
    bootstrap
        .forward_cookie(
            &server,
            token,
            &native,
            &mut output,
            later,
            |address, wire| {
                assert_eq!(address, "127.0.0.1:101".parse().unwrap());
                assert_eq!(wire[..4], 203_u32.to_le_bytes());
                let mut decoded = [0; 1500];
                let converted = client(0, 1).decode(wire, &mut decoded).unwrap();
                assert_eq!(&decoded[..converted.length], native.as_bytes());
                Ok(wire.len())
            },
        )
        .unwrap();
    assert!(bootstrap.sent_response(&server, token, 10, later).is_none());
    assert!(server.sessions.lookup(10, later).is_none());
    let deadline = now + Duration::from_secs(15);
    assert!(bootstrap.capture_cookie(&native, deadline).is_none());
    assert!(
        bootstrap
            .forward_cookie(&server, token, &native, &mut output, deadline, |_, _| {
                panic!("expired candidate")
            })
            .is_err()
    );
}

#[test]
fn cookie_disable_policy_is_preserved_before_send() {
    let mut values = server_values();
    values.insert("AWG_DISABLE_COOKIES".into(), "1".into());
    let server =
        ServerCore::new(&profiles(&values, Mode::Server), Duration::from_secs(60)).unwrap();
    let now = Instant::now();
    let mut bootstrap = Bootstrap::new(&server).unwrap();
    let token = open(&mut bootstrap, &server, 10, 0, 101, now);
    let bytes = cookie(10);
    let native = NativeMessage::parse(&bytes, 1500).unwrap();
    let result = bootstrap.forward_cookie(&server, token, &native, &mut [0; 1500], now, |_, _| {
        panic!("disabled cookie reached sender")
    });
    assert!(matches!(
        result,
        Err(BootstrapError::Rejected(ServerError::Wire(
            FrameError::CookiesDisabled
        )))
    ));
}

#[test]
fn conflicting_native_indices_and_owner_replacement_cannot_redirect_replies() {
    let now = Instant::now();
    let mut server = core();
    let mut bootstrap = Bootstrap::new(&server).unwrap();
    let first = open(&mut bootstrap, &server, 10, 0, 101, now);
    let second = open(&mut bootstrap, &server, 20, 1, 202, now);
    let mut output = [0; 1500];
    let one = handshake(2, 100, 10, 2);
    let one = NativeMessage::parse(&one, 1500).unwrap();
    bootstrap
        .forward_response(&server, first, &one, &mut output, now, |_, wire| {
            Ok(wire.len())
        })
        .unwrap();
    let collision = handshake(2, 100, 20, 3);
    let collision = NativeMessage::parse(&collision, 1500).unwrap();
    assert!(
        bootstrap
            .forward_response(&server, second, &collision, &mut output, now, |_, _| {
                panic!("duplicate native index")
            })
            .is_err()
    );
    let replacement = handshake(2, 101, 10, 3);
    let replacement = NativeMessage::parse(&replacement, 1500).unwrap();
    assert!(
        bootstrap
            .forward_response(&server, first, &replacement, &mut output, now, |_, _| {
                panic!("changed recipient or native index")
            })
            .is_err()
    );
    let original = bootstrap.sent_response(&server, first, 10, now).unwrap();
    assert!(original.route == route(0, 0, "127.0.0.1:101"));
    assert!(bootstrap.sent_response(&server, second, 20, now).is_none());

    let confirmed = admit(&mut server, 30, route(1, 0, "127.0.0.1:303"), now);
    establish(&mut server, confirmed, 1, 30, 200, now);
    let occupied = handshake(2, 200, 20, 3);
    let occupied = NativeMessage::parse(&occupied, 1500).unwrap();
    assert!(
        bootstrap
            .correlate_response(&server, second, &occupied, now)
            .is_none()
    );
    let foreign = core();
    assert!(bootstrap.sent_response(&foreign, first, 10, now).is_none());
    assert!(
        bootstrap
            .correlate_response(&foreign, first, &one, now)
            .is_none()
    );
    assert!(server.capture_ingress(confirmed, now).is_some());
}
