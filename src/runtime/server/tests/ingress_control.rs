use std::io::{self, ErrorKind};
use std::time::{Duration, Instant};

use super::fixtures::{client, core, data, encode, handshake};
use super::{admit, establish, route};
use crate::runtime::server::{ClientApproval, ClientReceive, ControlSendError, ServerCore};
use crate::session::delivery::Target;
use crate::session::{Route, Ticket};

fn send_control(
    server: &mut ServerCore,
    source: Route,
    native: &[u8],
    now: Instant,
    approval: Option<ClientApproval>,
    send: impl FnOnce(&[u8]) -> io::Result<usize>,
) -> Result<Ticket, ControlSendError> {
    let wire = encode(&client(source.peer, source.profile), native);
    let mut output = [0; 1500];
    match server.receive_for_send(source, &wire, &mut output, now, |_, _| approval, send)? {
        ClientReceive::Control(ticket) => Ok(ticket),
        ClientReceive::Transport(_) => panic!("unexpected transport"),
    }
}

#[test]
fn failed_client_initiation_does_not_retire_existing_routes() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let b = Route { peer: 1, ..a };
    let moved = route(0, 0, "[::1]:303");
    let first = admit(&mut server, 10, a, now);
    let second = admit(&mut server, 20, b, now);
    establish(&mut server, first, 0, 10, 100, now);
    establish(&mut server, second, 1, 20, 200, now);
    let init = handshake(1, 11, 0, 1);
    let native = data(10, 1);
    let mut output = [0; 1500];
    let plan = server
        .prepare_delivery(&native, Target::Session(first), &mut output, 1500, now)
        .unwrap();

    for kind in [
        ErrorKind::WouldBlock,
        ErrorKind::Interrupted,
        ErrorKind::TimedOut,
        ErrorKind::PermissionDenied,
    ] {
        let result = send_control(
            &mut server,
            moved,
            &init,
            now,
            Some(ClientApproval::Initiation),
            |bytes| {
                assert_eq!(bytes, init.as_slice());
                Err(kind.into())
            },
        );
        assert!(matches!(result, Err(ControlSendError::Io(error)) if error.kind() == kind));
        assert!(server.resolve_delivery(&plan, now).unwrap().0 == a);
        assert!(server.capture_ingress(second, now).is_some());
    }
    let short = send_control(
        &mut server,
        moved,
        &init,
        now,
        Some(ClientApproval::Initiation),
        |bytes| Ok(bytes.len() - 1),
    );
    assert!(
        matches!(short, Err(ControlSendError::Io(error)) if error.kind() == ErrorKind::WriteZero)
    );
    assert!(server.resolve_delivery(&plan, now).is_some());
    let current = send_control(
        &mut server,
        moved,
        &init,
        now,
        Some(ClientApproval::Initiation),
        |bytes| Ok(bytes.len()),
    )
    .unwrap();
    assert!(server.resolve_delivery(&plan, now).is_none());
    assert!(server.capture_ingress(first, now).is_none());
    assert!(server.capture_ingress(second, now).is_some());
    assert!(server.capture_ingress(current, now).is_none());
    establish(&mut server, current, 0, 11, 101, now);
    assert!(server.capture_ingress(current, now).is_some());
}

#[test]
fn failed_client_response_preserves_pending_until_full_send() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let ticket = admit(&mut server, 10, a, now);
    establish(&mut server, ticket, 0, 10, 100, now);
    let init = handshake(1, 500, 0, 2);
    let mut output = [0; 1500];
    let prepared = server
        .prepare_delivery(&init, Target::Initiate(0), &mut output, 1500, now)
        .unwrap();
    let token = server.confirm_initiation_sent(&prepared, now).unwrap();
    let reply = handshake(2, 11, 500, 1);
    let approval = Some(ClientApproval::Handshake(token));
    let failure = send_control(&mut server, a, &reply, now, approval, |_| {
        Err(ErrorKind::WouldBlock.into())
    });
    assert!(matches!(failure, Err(ControlSendError::Io(_))));
    assert!(server.capture_pending(0, 500, now) == Some(token));
    assert!(server.capture_ingress(ticket, now).is_some());

    let short = send_control(&mut server, a, &reply, now, approval, |bytes| {
        Ok(bytes.len() - 1)
    });
    assert!(
        matches!(short, Err(ControlSendError::Io(error)) if error.kind() == ErrorKind::WriteZero)
    );
    assert!(server.capture_pending(0, 500, now) == Some(token));
    let new = send_control(&mut server, a, &reply, now, approval, |bytes| {
        assert_eq!(bytes, reply.as_slice());
        Ok(bytes.len())
    })
    .unwrap();
    assert!(server.capture_pending(0, 500, now).is_none());
    assert!(server.capture_ingress(new, now).is_some());
    assert!(server.capture_ingress(ticket, now).is_some());
    let duplicate = send_control(&mut server, a, &reply, now, approval, |_| {
        panic!("consumed token must not send")
    });
    assert!(matches!(duplicate, Err(ControlSendError::Rejected(_))));
}

#[test]
fn cookie_send_and_rejection_never_refresh_pending_or_authorize_new_address() {
    let now = Instant::now();
    let mut server = core();
    let a = route(1, 1, "127.0.0.1:101");
    admit(&mut server, 20, a, now);
    let init = handshake(1, 500, 0, 3);
    let mut output = [0; 1500];
    let prepared = server
        .prepare_delivery(&init, Target::Initiate(1), &mut output, 1500, now)
        .unwrap();
    let token = server.confirm_initiation_sent(&prepared, now).unwrap();
    let approval = Some(ClientApproval::Handshake(token));
    let mut cookie = [0x5a; 64];
    cookie[..4].copy_from_slice(&3_u32.to_le_bytes());
    cookie[4..8].copy_from_slice(&500_u32.to_le_bytes());
    let wrong = route(1, 1, "[::1]:202");
    let later = now + Duration::from_secs(10);
    let rejected = send_control(&mut server, wrong, &cookie, later, approval, |_| {
        panic!("unapproved source")
    });
    assert!(matches!(rejected, Err(ControlSendError::Rejected(_))));
    let declined = send_control(&mut server, a, &cookie, later, None, |_| {
        panic!("no independent approval")
    });
    assert!(matches!(declined, Err(ControlSendError::Rejected(_))));
    let failed = send_control(&mut server, a, &cookie, later, approval, |_| {
        Err(ErrorKind::Interrupted.into())
    });
    assert!(matches!(failed, Err(ControlSendError::Io(_))));
    send_control(&mut server, a, &cookie, later, approval, |bytes| {
        assert_eq!(bytes, cookie.as_slice());
        Ok(bytes.len())
    })
    .unwrap();
    assert!(server.capture_pending(1, 500, later) == Some(token));
    let deadline = now + Duration::from_secs(15);
    assert!(server.capture_pending(1, 500, deadline).is_none());
    let late = send_control(&mut server, a, &cookie, deadline, approval, |_| {
        panic!("expired token")
    });
    assert!(matches!(late, Err(ControlSendError::Rejected(_))));
}
