use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use super::fixtures::{TTL, client, data, encode, handshake, profiles, server_values};
use crate::config::general::Mode;
use crate::protocol::wire::WireProfile;
use crate::runtime::server::ClientApproval;
use crate::runtime::server::udp::{ClientStep, LoopbackServer, NativeStep, UdpError};
use crate::session::Ticket;
use crate::session::delivery::Target;
use crate::transport::{Endpoint, Limits, Transmit};

mod scale;

fn address(socket: &UdpSocket) -> SocketAddr {
    socket.local_addr().unwrap()
}

fn socket() -> UdpSocket {
    socket_at("127.0.0.1:0")
}

fn socket_v6() -> UdpSocket {
    socket_at("[::1]:0")
}

fn socket_at(address: &str) -> UdpSocket {
    let socket = UdpSocket::bind(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    socket
}

fn read(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut bytes = [0; 1501];
    let (size, source) = socket.recv_from(&mut bytes).unwrap();
    (bytes[..size].to_vec(), source)
}

fn empty(socket: &UdpSocket) {
    socket.set_nonblocking(true).unwrap();
    let mut bytes = [0; 1501];
    assert_eq!(
        socket.recv_from(&mut bytes).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    socket.set_nonblocking(false).unwrap();
}

struct Lab {
    server: LoopbackServer,
    native: UdpSocket,
    front: SocketAddr,
    front6: Option<SocketAddr>,
    back: SocketAddr,
    now: Instant,
}

impl Lab {
    fn new() -> Self {
        Self::with_limits(None)
    }

    fn queued(slots: usize) -> Self {
        Self::with_limits(Some(Limits {
            slots,
            max_payload: 1500,
            max_age: Duration::from_secs(1),
        }))
    }

    fn with_limits(limits: Option<Limits>) -> Self {
        Self::with_fronts(limits, false)
    }

    fn with_fronts(limits: Option<Limits>, dual: bool) -> Self {
        Self::with_server_values(limits, dual, &server_values())
    }

    fn with_server_values(
        limits: Option<Limits>,
        dual: bool,
        values: &BTreeMap<String, String>,
    ) -> Self {
        let native = socket();
        let front = "127.0.0.1:0".parse().unwrap();
        let endpoint = Endpoint {
            bind: "127.0.0.1:0".parse().unwrap(),
            peer: address(&native),
        };
        let profiles = profiles(values, Mode::Server);
        let server = if dual {
            LoopbackServer::bind_dual(
                front,
                "[::1]:0".parse().unwrap(),
                endpoint,
                &profiles,
                TTL,
                limits,
            )
        } else {
            match limits {
                Some(limits) => {
                    LoopbackServer::bind_queued(front, endpoint, &profiles, TTL, limits)
                }
                None => LoopbackServer::bind(front, endpoint, &profiles, TTL),
            }
        }
        .unwrap();
        let (front, back) = server.addresses().unwrap();
        let (primary, front6) = server.client_addresses().unwrap();
        assert_eq!(primary, front);
        assert_eq!(front6.is_some(), dual);
        Self {
            server,
            native,
            front,
            front6,
            back,
            now: Instant::now(),
        }
    }

    fn front_for(&self, socket: &UdpSocket) -> SocketAddr {
        if address(socket).is_ipv4() {
            self.front
        } else {
            self.front6.unwrap()
        }
    }

    fn client_poll(
        &mut self,
        socket: &UdpSocket,
        peer: u8,
        profile: u8,
        native: &[u8],
        approval: Option<ClientApproval>,
    ) -> ClientStep {
        let expected = address(socket);
        let limit = Instant::now() + Duration::from_secs(2);
        loop {
            let result = self
                .server
                .poll_client(
                    self.now,
                    |source, _| (source == expected).then_some((peer, profile)),
                    |message, _| {
                        assert_eq!(message.as_bytes(), native);
                        approval
                    },
                )
                .unwrap();
            if !matches!(result, ClientStep::Idle) {
                return result;
            }
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
    }

    fn native_poll(&mut self, native: &[u8], target: Option<Target>) -> NativeStep {
        self.native.send_to(native, self.back).unwrap();
        self.receive_native(native, target)
    }

    fn receive_native(&mut self, native: &[u8], target: Option<Target>) -> NativeStep {
        let limit = Instant::now() + Duration::from_secs(2);
        loop {
            let result = self
                .server
                .poll_native(self.now, |message| {
                    assert_eq!(message.as_bytes(), native);
                    target
                })
                .unwrap();
            if !matches!(result, NativeStep::Idle) {
                return result;
            }
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
    }

    fn admit(&mut self, socket: &UdpSocket, peer: u8, profile: u8, index: u32) -> Ticket {
        let native = handshake(1, index, 0, 1);
        socket
            .send_to(
                &encode(&client(peer, profile), &native),
                self.front_for(socket),
            )
            .unwrap();
        let ClientStep::Forwarded(ticket) = self.client_poll(
            socket,
            peer,
            profile,
            &native,
            Some(ClientApproval::Initiation),
        ) else {
            panic!("approved initiation not forwarded");
        };
        assert_eq!(read(&self.native), (native, self.back));
        ticket
    }

    fn expect_wire(&self, socket: &UdpSocket, codec: &WireProfile, native: &[u8]) {
        let (wire, source) = read(socket);
        assert_eq!(source, self.front_for(socket));
        let mut decoded = [0; 1500];
        let result = codec.decode(&wire, &mut decoded).unwrap();
        assert_eq!(&decoded[..result.length], native);
    }

    fn establish(
        &mut self,
        socket: &UdpSocket,
        codec: &WireProfile,
        ticket: Ticket,
        indices: (u32, u32),
        public: u8,
    ) {
        let (client, server) = indices;
        let native = handshake(2, server, client, public);
        assert!(matches!(
            self.native_poll(&native, Some(Target::Session(ticket))),
            NativeStep::Forwarded(None)
        ));
        self.expect_wire(socket, codec, &native);
    }
}

#[test]
fn two_real_client_sockets_receive_only_their_approved_profile_and_payload() {
    two_real_clients(false);
}

#[test]
fn dual_stack_clients_share_native_endpoint_without_cross_delivery() {
    two_real_clients(true);
}

fn two_real_clients(dual: bool) {
    let mut lab = Lab::with_fronts(None, dual);
    let a = socket();
    let b = if dual { socket_v6() } else { socket() };
    let ca = client(0, 0);
    let cb = client(1, 1);
    let first = lab.admit(&a, 0, 0, 10);
    let second = lab.admit(&b, 1, 1, 20);
    lab.establish(&a, &ca, first, (10, 100), 2);
    empty(&b);
    lab.establish(&b, &cb, second, (20, 200), 3);
    empty(&a);

    for counter in 1..=16 {
        for (socket, codec, peer, ticket, ci, si) in
            [(&a, &ca, 0, first, 10, 100), (&b, &cb, 1, second, 20, 200)]
        {
            let native = data(si, counter);
            let binding = lab
                .server
                .core()
                .unwrap()
                .capture_ingress(ticket, lab.now)
                .unwrap();
            socket
                .send_to(&encode(codec, &native), lab.front_for(socket))
                .unwrap();
            assert!(matches!(
                lab.client_poll(
                    socket,
                    peer,
                    peer,
                    &native,
                    Some(ClientApproval::Transport(binding))
                ),
                ClientStep::Forwarded(_)
            ));
            assert_eq!(read(&lab.native), (native.to_vec(), lab.back));
            let native = data(ci, counter);
            assert!(matches!(
                lab.native_poll(&native, Some(Target::Session(ticket))),
                NativeStep::Forwarded(None)
            ));
            lab.expect_wire(socket, codec, &native);
            empty(if peer == 0 { &b } else { &a });
        }
    }

    assert!(matches!(
        lab.native_poll(&data(10, 20), Some(Target::Session(second))),
        NativeStep::Rejected(_)
    ));
    empty(&a);
    empty(&b);
    assert_eq!(lab.server.socket_count(), if dual { 3 } else { 2 });
    lab.server.stop();
    assert_eq!(lab.server.socket_count(), 0);
    assert!(lab.server.core().is_none());
    let _front = UdpSocket::bind(lab.front).unwrap();
    let _back = UdpSocket::bind(lab.back).unwrap();
    let _front6 = lab.front6.map(|address| UdpSocket::bind(address).unwrap());
}

#[test]
fn actual_initiation_send_publishes_pending_and_response_consumes_it() {
    let mut lab = Lab::new();
    let a = socket();
    let b = socket();
    let ca = client(0, 0);
    let first = lab.admit(&a, 0, 0, 10);
    lab.admit(&b, 1, 1, 20);
    lab.establish(&a, &ca, first, (10, 100), 2);
    let native = handshake(1, 500, 0, 2);
    let NativeStep::Forwarded(Some(token)) = lab.native_poll(&native, Some(Target::Initiate(0)))
    else {
        panic!("initiation send not confirmed");
    };
    lab.expect_wire(&a, &ca, &native);
    empty(&b);
    assert!(lab.server.core().unwrap().capture_pending(0, 500, lab.now) == Some(token));
    let response = handshake(2, 11, 500, 1);
    a.send_to(&encode(&ca, &response), lab.front).unwrap();
    let ClientStep::Forwarded(ticket) =
        lab.client_poll(&a, 0, 0, &response, Some(ClientApproval::Handshake(token)))
    else {
        panic!("correlated response not forwarded");
    };
    assert_eq!(read(&lab.native), (response, lab.back));
    assert!(
        lab.server
            .core()
            .unwrap()
            .capture_ingress(ticket, lab.now)
            .is_some()
    );
    assert!(
        lab.server
            .core()
            .unwrap()
            .capture_pending(0, 500, lab.now)
            .is_none()
    );
    empty(&b);
}

#[test]
fn denied_and_oversize_datagrams_are_not_forwarded_and_stop_is_final() {
    let mut lab = Lab::new();
    let a = socket();
    let native = handshake(1, 10, 0, 1);
    a.send_to(&encode(&client(0, 0), &native), lab.front)
        .unwrap();
    assert!(matches!(
        lab.client_poll(&a, 0, 0, &native, None),
        ClientStep::Rejected(_)
    ));
    empty(&lab.native);
    a.send_to(&[0x5a; 1501], lab.front).unwrap();
    let limit = Instant::now() + Duration::from_secs(2);
    loop {
        match lab
            .server
            .poll_client(
                lab.now,
                |_, _| panic!("oversize must not select"),
                |_, _| panic!("oversize must not authorize"),
            )
            .unwrap()
        {
            ClientStep::Idle => {
                assert!(Instant::now() < limit);
                std::thread::yield_now();
            }
            ClientStep::Dropped => break,
            _ => panic!("oversize outcome"),
        }
    }
    empty(&lab.native);
    assert!(matches!(
        lab.native_poll(&native, None),
        NativeStep::Dropped
    ));
    empty(&a);
    lab.server.stop();
    assert!(matches!(
        lab.server.poll_native(lab.now, |_| panic!("closed")),
        Err(UdpError::Closed)
    ));
}

#[test]
fn external_bind_is_refused_before_any_socket_admission() {
    let native = socket();
    let result = LoopbackServer::bind(
        "0.0.0.0:0".parse().unwrap(),
        Endpoint {
            bind: "127.0.0.1:0".parse().unwrap(),
            peer: address(&native),
        },
        &profiles(&server_values(), Mode::Server),
        TTL,
    );
    assert!(matches!(result, Err(UdpError::Io(error)) if error.kind() == ErrorKind::InvalidInput));
}

#[test]
fn queued_udp_preserves_two_directions_and_stops_reading_at_capacity() {
    let mut lab = Lab::queued(1);
    let a = socket();
    let b = socket();
    let ca = client(0, 0);
    let cb = client(1, 1);
    let first = lab.admit(&a, 0, 0, 10);
    let second = lab.admit(&b, 1, 1, 20);
    lab.establish(&a, &ca, first, (10, 100), 2);
    lab.establish(&b, &cb, second, (20, 200), 3);
    let to_a = data(10, 1);
    let to_b = data(20, 1);
    let from_b = data(200, 1);
    let from_a = data(100, 1);
    let binding_b = lab
        .server
        .core()
        .unwrap()
        .capture_ingress(second, lab.now)
        .unwrap();
    let binding_a = lab
        .server
        .core()
        .unwrap()
        .capture_ingress(first, lab.now)
        .unwrap();
    assert!(matches!(
        lab.native_poll(&to_a, Some(Target::Session(first))),
        NativeStep::Queued
    ));
    b.send_to(&encode(&cb, &from_b), lab.front).unwrap();
    assert!(matches!(
        lab.client_poll(
            &b,
            1,
            1,
            &from_b,
            Some(ClientApproval::Transport(binding_b))
        ),
        ClientStep::Queued(_)
    ));
    assert_eq!(lab.server.pending_payloads(), Some([(1, 48), (1, 48)]));
    empty(&a);
    empty(&b);
    empty(&lab.native);

    lab.native.send_to(&to_b, lab.back).unwrap();
    a.send_to(&encode(&ca, &from_a), lab.front).unwrap();
    assert!(matches!(
        lab.server
            .poll_native(lab.now, |_| panic!("full native queue read"))
            .unwrap(),
        NativeStep::Backpressure
    ));
    assert!(matches!(
        lab.server
            .poll_client(
                lab.now,
                |_, _| panic!("full client queue read"),
                |_, _| panic!("full client queue approved")
            )
            .unwrap(),
        ClientStep::Backpressure
    ));
    let flushed = lab.server.flush_payloads(lab.now).unwrap();
    assert_eq!(flushed.to_native, Transmit::Sent(48));
    assert_eq!(flushed.to_client, Transmit::Sent(48));
    assert_eq!(read(&lab.native), (from_b.to_vec(), lab.back));
    lab.expect_wire(&a, &ca, &to_a);
    empty(&b);
    assert_eq!(lab.server.pending_payloads(), Some([(0, 0), (0, 0)]));

    assert!(matches!(
        lab.receive_native(&to_b, Some(Target::Session(second))),
        NativeStep::Queued
    ));
    assert!(matches!(
        lab.client_poll(
            &a,
            0,
            0,
            &from_a,
            Some(ClientApproval::Transport(binding_a))
        ),
        ClientStep::Queued(_)
    ));
    let flushed = lab.server.flush_payloads(lab.now).unwrap();
    assert_eq!(flushed.to_native, Transmit::Sent(48));
    assert_eq!(flushed.to_client, Transmit::Sent(48));
    assert_eq!(read(&lab.native), (from_a.to_vec(), lab.back));
    lab.expect_wire(&b, &cb, &to_b);
    empty(&a);
    assert_eq!(lab.server.pending_payloads(), Some([(0, 0), (0, 0)]));
}

#[test]
fn queued_udp_drops_old_route_after_migration_and_preserves_other_client() {
    queued_migration(false);
}

#[test]
fn queued_dual_stack_migration_retires_old_family_and_preserves_other_peer() {
    queued_migration(true);
}

fn queued_migration(dual: bool) {
    let mut lab = Lab::with_fronts(
        Some(Limits {
            slots: 2,
            max_payload: 1500,
            max_age: Duration::from_secs(1),
        }),
        dual,
    );
    let a = socket();
    let moved = if dual { socket_v6() } else { socket() };
    let b = if dual { socket_v6() } else { socket() };
    let ca = client(0, 0);
    let cb = client(1, 1);
    let first = lab.admit(&a, 0, 0, 10);
    let second = lab.admit(&b, 1, 1, 20);
    lab.establish(&a, &ca, first, (10, 100), 2);
    lab.establish(&b, &cb, second, (20, 200), 3);
    let to_a = data(10, 1);
    let to_b = data(20, 1);
    assert!(matches!(
        lab.native_poll(&to_a, Some(Target::Session(first))),
        NativeStep::Queued
    ));
    assert!(matches!(
        lab.native_poll(&to_b, Some(Target::Session(second))),
        NativeStep::Queued
    ));
    let binding = lab
        .server
        .core()
        .unwrap()
        .capture_ingress(first, lab.now)
        .unwrap();
    let native = data(100, 2);
    moved
        .send_to(&encode(&ca, &native), lab.front_for(&moved))
        .unwrap();
    let ClientStep::Queued(current) = lab.client_poll(
        &moved,
        0,
        0,
        &native,
        Some(ClientApproval::Transport(binding)),
    ) else {
        panic!("approved migration did not queue data");
    };
    let flushed = lab.server.flush_payloads(lab.now).unwrap();
    assert_eq!(flushed.to_native, Transmit::Sent(48));
    assert_eq!(
        flushed.to_client,
        Transmit::Failed(ErrorKind::PermissionDenied)
    );
    assert_eq!(read(&lab.native), (native.to_vec(), lab.back));
    empty(&a);
    empty(&moved);
    empty(&b);
    let flushed = lab.server.flush_payloads(lab.now).unwrap();
    assert_eq!(flushed.to_client, Transmit::Sent(48));
    lab.expect_wire(&b, &cb, &to_b);

    assert!(matches!(
        lab.native_poll(&to_a, Some(Target::Session(current))),
        NativeStep::Queued
    ));
    assert_eq!(
        lab.server.flush_payloads(lab.now).unwrap().to_client,
        Transmit::Sent(48)
    );
    lab.expect_wire(&moved, &ca, &to_a);
    empty(&a);
    empty(&b);
}

#[test]
fn queued_udp_expiry_and_stop_discard_owned_payloads() {
    let mut lab = Lab::queued(1);
    let a = socket();
    let ca = client(0, 0);
    let ticket = lab.admit(&a, 0, 0, 10);
    lab.establish(&a, &ca, ticket, (10, 100), 2);
    let native = data(10, 1);
    assert!(matches!(
        lab.native_poll(&native, Some(Target::Session(ticket))),
        NativeStep::Queued
    ));
    lab.now += Duration::from_secs(1);
    assert_eq!(
        lab.server.flush_payloads(lab.now).unwrap().to_client,
        Transmit::Expired(48)
    );
    empty(&a);
    assert!(matches!(
        lab.native_poll(&native, Some(Target::Session(ticket))),
        NativeStep::Queued
    ));
    lab.server.stop();
    assert!(lab.server.pending_payloads().is_none());
    assert_eq!(lab.server.socket_count(), 0);
    assert!(matches!(
        lab.server.flush_payloads(lab.now),
        Err(UdpError::Closed)
    ));
    empty(&a);
    let _front = UdpSocket::bind(lab.front).unwrap();
    let _back = UdpSocket::bind(lab.back).unwrap();
}

#[test]
fn conflicting_native_initiation_is_not_sent_and_server_remains_active() {
    let mut lab = Lab::new();
    let a = socket();
    let b = socket();
    let ca = client(0, 0);
    let cb = client(1, 1);
    let first = lab.admit(&a, 0, 0, 10);
    let second = lab.admit(&b, 1, 1, 20);
    lab.establish(&a, &ca, first, (10, 100), 2);
    lab.establish(&b, &cb, second, (20, 200), 3);
    let first_init = handshake(1, 500, 0, 2);
    let NativeStep::Forwarded(Some(token)) =
        lab.native_poll(&first_init, Some(Target::Initiate(0)))
    else {
        panic!("initial send failed");
    };
    lab.expect_wire(&a, &ca, &first_init);
    let conflicting = handshake(1, 500, 0, 3);
    assert!(matches!(
        lab.native_poll(&conflicting, Some(Target::Initiate(1))),
        NativeStep::Rejected(_)
    ));
    empty(&a);
    empty(&b);
    assert_eq!(lab.server.socket_count(), 2);
    assert!(lab.server.core().unwrap().capture_pending(0, 500, lab.now) == Some(token));
    let native = data(20, 1);
    assert!(matches!(
        lab.native_poll(&native, Some(Target::Session(second))),
        NativeStep::Forwarded(None)
    ));
    lab.expect_wire(&b, &cb, &native);
}
