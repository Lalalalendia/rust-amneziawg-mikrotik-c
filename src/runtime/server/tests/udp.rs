use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use super::fixtures::{TTL, client, data, encode, handshake, profiles, server_values};
use crate::config::general::Mode;
use crate::protocol::wire::WireProfile;
use crate::runtime::server::ClientApproval;
use crate::runtime::server::udp::{ClientStep, LoopbackServer, NativeStep, UdpError};
use crate::session::delivery::Target;
use crate::session::Ticket;
use crate::transport::Endpoint;

fn address(socket: &UdpSocket) -> SocketAddr {
    socket.local_addr().unwrap()
}

fn socket() -> UdpSocket {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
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
    back: SocketAddr,
    now: Instant,
}

impl Lab {
    fn new() -> Self {
        let native = socket();
        let server = LoopbackServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            Endpoint {
                bind: "127.0.0.1:0".parse().unwrap(),
                peer: address(&native),
            },
            &profiles(&server_values(), Mode::Server),
            TTL,
        )
        .unwrap();
        let (front, back) = server.addresses().unwrap();
        Self {
            server,
            native,
            front,
            back,
            now: Instant::now(),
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
            .send_to(&encode(&client(peer, profile), &native), self.front)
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
        assert_eq!(source, self.front);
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
    let mut lab = Lab::new();
    let a = socket();
    let b = socket();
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
                .send_to(&encode(codec, &native), lab.front)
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
    assert_eq!(lab.server.socket_count(), 2);
    lab.server.stop();
    assert_eq!(lab.server.socket_count(), 0);
    assert!(lab.server.core().is_none());
    let _front = UdpSocket::bind(lab.front).unwrap();
    let _back = UdpSocket::bind(lab.back).unwrap();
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
    let NativeStep::Forwarded(Some(token)) =
        lab.native_poll(&native, Some(Target::Initiate(0)))
    else {
        panic!("initiation send not confirmed");
    };
    lab.expect_wire(&a, &ca, &native);
    empty(&b);
    assert!(lab.server.core().unwrap().capture_pending(0, 500, lab.now) == Some(token));
    let response = handshake(2, 11, 500, 1);
    a.send_to(&encode(&ca, &response), lab.front).unwrap();
    let ClientStep::Forwarded(ticket) = lab.client_poll(
        &a,
        0,
        0,
        &response,
        Some(ClientApproval::Handshake(token)),
    ) else {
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
        match lab.server.poll_client(
            lab.now,
            |_, _| panic!("oversize must not select"),
            |_, _| panic!("oversize must not authorize"),
        ).unwrap() {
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
