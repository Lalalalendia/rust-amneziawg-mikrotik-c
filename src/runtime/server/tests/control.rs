use std::io::{self, ErrorKind};
use std::time::{Duration, Instant};

use super::fixtures::{client, core, handshake};
use super::{admit, establish, route};
use crate::protocol::native::NativeMessage;
use crate::runtime::server::{ControlSendError, ServerCore, ServerError};
use crate::session::SessionError;
use crate::session::delivery::Target;

fn send(
    core: &mut ServerCore,
    native: &[u8],
    target: Target,
    now: Instant,
    callback: impl FnOnce(crate::session::Route, &[u8]) -> io::Result<usize>,
) -> Result<Option<crate::session::PendingToken>, ControlSendError> {
    let mut output = [0; 1500];
    core.send_control(
        NativeMessage::parse(native, 1500).unwrap(),
        target,
        &mut output,
        now,
        callback,
    )
}

#[test]
fn response_binding_is_published_only_after_complete_send() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let ticket = admit(&mut server, 10, a, now);
    let response = handshake(2, 100, 10, 2);
    let target = Target::Session(ticket);
    for kind in [
        ErrorKind::WouldBlock,
        ErrorKind::Interrupted,
        ErrorKind::TimedOut,
        ErrorKind::PermissionDenied,
    ] {
        let result = send(&mut server, &response, target, now, |actual, wire| {
            assert!(actual == a);
            assert_eq!(wire.len(), 92);
            Err(kind.into())
        });
        assert!(matches!(result, Err(ControlSendError::Io(error)) if error.kind() == kind));
        assert!(server.capture_ingress(ticket, now).is_none());
    }
    let short = send(&mut server, &response, target, now, |_, wire| {
        Ok(wire.len() - 1)
    });
    assert!(
        matches!(short, Err(ControlSendError::Io(error)) if error.kind() == ErrorKind::WriteZero)
    );
    assert!(server.capture_ingress(ticket, now).is_none());

    let result = send(&mut server, &response, target, now, |actual, wire| {
        assert!(actual == a);
        let mut decoded = [0; 1500];
        let conversion = client(0, 0).decode(wire, &mut decoded).unwrap();
        assert_eq!(&decoded[..conversion.length], response.as_slice());
        Ok(wire.len())
    })
    .unwrap();
    assert!(result.is_none());
    assert!(server.capture_ingress(ticket, now).is_some());
}

#[test]
fn initiation_collision_is_rejected_before_sender_is_called() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    let b = route(1, 1, "127.0.0.1:202");
    let first = admit(&mut server, 10, a, now);
    let second = admit(&mut server, 20, b, now);
    establish(&mut server, first, 0, 10, 100, now);
    let busy = handshake(1, 100, 0, 3);
    assert!(matches!(
        send(&mut server, &busy, Target::Initiate(1), now, |_, _| {
            panic!("reverse slot collision must not send")
        }),
        Err(ControlSendError::Rejected(ServerError::Session(
            SessionError::Capacity
        )))
    ));
    let init = handshake(1, 500, 0, 2);
    let token = send(
        &mut server,
        &init,
        Target::Initiate(0),
        now,
        |actual, bytes| {
            assert!(actual == a);
            Ok(bytes.len())
        },
    )
    .unwrap()
    .unwrap();
    let conflict = handshake(1, 500, 0, 3);
    assert!(matches!(
        send(&mut server, &conflict, Target::Initiate(1), now, |_, _| {
            panic!("pending collision must not send")
        }),
        Err(ControlSendError::Rejected(ServerError::Session(
            SessionError::Capacity
        )))
    ));
    assert!(server.capture_pending(0, 500, now) == Some(token));
    assert!(server.capture_pending(1, 500, now).is_none());

    let response = handshake(2, 100, 20, 3);
    assert!(matches!(
        send(
            &mut server,
            &response,
            Target::Session(second),
            now,
            |_, _| { panic!("response collision must not send") }
        ),
        Err(ControlSendError::Rejected(ServerError::Session(
            SessionError::Capacity
        )))
    ));
    assert!(server.capture_ingress(second, now).is_none());
    assert!(server.capture_ingress(first, now).is_some());
}

#[test]
fn failed_initiation_replacement_preserves_old_pending_and_deadline() {
    let now = Instant::now();
    let mut server = core();
    let a = route(0, 0, "127.0.0.1:101");
    admit(&mut server, 10, a, now);
    let first = handshake(1, 500, 0, 2);
    let target = Target::Initiate(0);
    let failed = send(&mut server, &first, target, now, |_, _| {
        Err(ErrorKind::WouldBlock.into())
    });
    assert!(matches!(failed, Err(ControlSendError::Io(_))));
    assert!(server.capture_pending(0, 500, now).is_none());
    let token = send(&mut server, &first, target, now, |_, wire| Ok(wire.len()))
        .unwrap()
        .unwrap();
    let later = now + Duration::from_secs(10);
    let next = handshake(1, 501, 0, 2);
    let failed = send(&mut server, &next, target, later, |_, _| {
        Err(ErrorKind::Interrupted.into())
    });
    assert!(matches!(failed, Err(ControlSendError::Io(_))));
    assert!(server.capture_pending(0, 500, later) == Some(token));
    assert!(server.capture_pending(0, 501, later).is_none());
    let duplicate = send(&mut server, &first, target, later, |_, wire| Ok(wire.len()))
        .unwrap()
        .unwrap();
    assert!(duplicate == token);
    let deadline = now + Duration::from_secs(15);
    assert!(server.capture_pending(0, 500, deadline).is_none());
    let replacement = send(&mut server, &next, target, deadline, |_, wire| {
        Ok(wire.len())
    })
    .unwrap()
    .unwrap();
    assert!(replacement != token);
    assert!(server.capture_pending(0, 501, deadline) == Some(replacement));
}
