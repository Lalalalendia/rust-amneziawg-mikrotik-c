use std::io::ErrorKind;
use std::time::{Duration, Instant};

use super::fixtures::{client, core, data, encode, handshake};
use super::{admit, establish, route};
use crate::protocol::native::NativeMessage;
use crate::runtime::server::bootstrap::{Bootstrap, BootstrapError};
use crate::session::provisional::Candidate;

fn candidate(profile: u8, port: u16) -> Candidate {
    Candidate {
        profile,
        address: ([127, 0, 0, 1], port).into(),
    }
}

#[test]
fn bootstrap_correlates_two_unknown_routes_without_granting_session_approval() {
    let now = Instant::now();
    let server = core();
    let mut bootstrap = Bootstrap::new(&server).unwrap();
    let mut output = [0; 1500];
    for (peer, profile, client_index, server_index, port) in
        [(0, 1, 10, 100, 101), (1, 0, 20, 200, 202)]
    {
        let source = candidate(profile, port);
        let init = handshake(1, client_index, 0, 1);
        let wire = encode(&client(peer, profile), &init);
        let token = bootstrap
            .forward_initiation(&server, source, &wire, &mut output, now, |bytes| {
                assert_eq!(bytes, init.as_slice());
                Ok(bytes.len())
            })
            .unwrap();
        let response = handshake(2, server_index, client_index, peer + 2);
        let response = NativeMessage::parse(&response, 1500).unwrap();
        assert!(bootstrap.capture_response(&response, now) == Some(token));
        let hint = bootstrap
            .correlate_response(&server, token, &response, now)
            .unwrap();
        assert!(hint.route == route(peer, profile, &source.address.to_string()));
        assert_eq!(hint.client_index, client_index);
        assert_eq!(hint.server_index, server_index);
        // Neither the native response nor its public MAC1 admits a session.
        assert!(server.sessions.lookup(client_index, now).is_none());
    }
}

#[test]
fn failed_send_wrong_type_recipient_and_stale_token_are_not_correlated() {
    let now = Instant::now();
    let mut server = core();
    let mut bootstrap = Bootstrap::new(&server).unwrap();
    let mut output = [0; 1500];
    let a = candidate(0, 101);
    let init = handshake(1, 10, 0, 1);
    let wire = encode(&client(0, 0), &init);
    let response = handshake(2, 100, 10, 2);
    let response = NativeMessage::parse(&response, 1500).unwrap();
    let failed = bootstrap.forward_initiation(&server, a, &wire, &mut output, now, |_| {
        Err(ErrorKind::WouldBlock.into())
    });
    assert!(matches!(failed, Err(BootstrapError::Io(_))));
    assert!(bootstrap.capture_response(&response, now).is_none());
    let short = bootstrap.forward_initiation(&server, a, &wire, &mut output, now, |bytes| {
        Ok(bytes.len() - 1)
    });
    assert!(
        matches!(short, Err(BootstrapError::Io(error)) if error.kind() == ErrorKind::WriteZero)
    );
    assert!(bootstrap.capture_response(&response, now).is_none());
    let token = bootstrap
        .forward_initiation(&server, a, &wire, &mut output, now, |bytes| Ok(bytes.len()))
        .unwrap();
    let unknown = handshake(2, 100, 10, 9);
    let unknown = NativeMessage::parse(&unknown, 1500).unwrap();
    assert!(
        bootstrap
            .correlate_response(&server, token, &unknown, now)
            .is_none()
    );
    let unrelated = handshake(2, 100, 11, 2);
    let unrelated = NativeMessage::parse(&unrelated, 1500).unwrap();
    assert!(
        bootstrap
            .correlate_response(&server, token, &unrelated, now)
            .is_none()
    );
    let transport = data(10, 1);
    let transport = NativeMessage::parse(&transport, 1500).unwrap();
    assert!(bootstrap.capture_response(&transport, now).is_none());
    assert!(
        bootstrap
            .correlate_response(&server, token, &transport, now)
            .is_none()
    );

    let deadline = now + Duration::from_secs(15);
    assert_eq!(bootstrap.expire(deadline), 1);
    assert!(
        bootstrap
            .correlate_response(&server, token, &response, deadline)
            .is_none()
    );
    let current = bootstrap
        .forward_initiation(&server, a, &wire, &mut output, deadline, |bytes| {
            Ok(bytes.len())
        })
        .unwrap();
    assert!(token != current);
    let established = admit(&mut server, 10, route(0, 0, "127.0.0.1:101"), deadline);
    establish(&mut server, established, 0, 10, 100, deadline);
    assert!(
        bootstrap
            .correlate_response(&server, current, &response, deadline)
            .is_none()
    );
    let rejected = bootstrap.forward_initiation(&server, a, &wire, &mut output, deadline, |_| {
        panic!("live client index must not be forwarded as provisional")
    });
    assert!(matches!(rejected, Err(BootstrapError::Rejected(_))));
    assert!(server.capture_ingress(established, deadline).is_some());
}
