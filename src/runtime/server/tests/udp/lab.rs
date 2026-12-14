//! Shared loopback UDP acceptance fixture, with bounded receive waits.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use super::super::fixtures::{TTL, client, encode, handshake, profiles, server_values};
use crate::config::general::Mode;
use crate::protocol::wire::WireProfile;
use crate::runtime::server::ClientApproval;
use crate::runtime::server::udp::{ClientStep, LoopbackServer, NativeStep};
use crate::session::Ticket;
use crate::session::delivery::Target;
use crate::transport::{Endpoint, Limits};

pub(super) fn address(socket: &UdpSocket) -> SocketAddr {
    socket.local_addr().unwrap()
}

pub(super) fn socket() -> UdpSocket {
    socket_at("127.0.0.1:0")
}

pub(super) fn socket_v6() -> UdpSocket {
    socket_at("[::1]:0")
}

fn socket_at(address: &str) -> UdpSocket {
    let socket = UdpSocket::bind(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    socket
}

pub(super) fn read(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut bytes = [0; 1501];
    let (size, source) = socket.recv_from(&mut bytes).unwrap();
    (bytes[..size].to_vec(), source)
}

pub(super) fn empty(socket: &UdpSocket) {
    socket.set_nonblocking(true).unwrap();
    let mut bytes = [0; 1501];
    assert_eq!(
        socket.recv_from(&mut bytes).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    socket.set_nonblocking(false).unwrap();
}

pub(super) struct Lab {
    pub(super) server: LoopbackServer,
    pub(super) native: UdpSocket,
    pub(super) front: SocketAddr,
    pub(super) front6: Option<SocketAddr>,
    pub(super) back: SocketAddr,
    pub(super) now: Instant,
}

impl Lab {
    pub(super) fn new() -> Self {
        Self::with_limits(None)
    }

    pub(super) fn queued(slots: usize) -> Self {
        Self::with_limits(Some(Limits {
            slots,
            max_payload: 1500,
            max_age: Duration::from_secs(1),
        }))
    }

    fn with_limits(limits: Option<Limits>) -> Self {
        Self::with_fronts(limits, false)
    }

    pub(super) fn with_fronts(limits: Option<Limits>, dual: bool) -> Self {
        Self::with_server_values(limits, dual, &server_values())
    }

    pub(super) fn with_server_values(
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

    pub(super) fn front_for(&self, socket: &UdpSocket) -> SocketAddr {
        if address(socket).is_ipv4() {
            self.front
        } else {
            self.front6.unwrap()
        }
    }

    pub(super) fn client_poll(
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

    pub(super) fn native_poll(&mut self, native: &[u8], target: Option<Target>) -> NativeStep {
        self.native.send_to(native, self.back).unwrap();
        self.receive_native(native, target)
    }

    pub(super) fn receive_native(&mut self, native: &[u8], target: Option<Target>) -> NativeStep {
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

    pub(super) fn admit(
        &mut self,
        socket: &UdpSocket,
        peer: u8,
        profile: u8,
        index: u32,
    ) -> Ticket {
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

    pub(super) fn expect_wire(&self, socket: &UdpSocket, codec: &WireProfile, native: &[u8]) {
        let (wire, source) = read(socket);
        assert_eq!(source, self.front_for(socket));
        let mut decoded = [0; 1500];
        let result = codec.decode(&wire, &mut decoded).unwrap();
        assert_eq!(&decoded[..result.length], native);
    }

    pub(super) fn establish(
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
