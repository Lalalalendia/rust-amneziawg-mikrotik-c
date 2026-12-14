//! Closed-loop, real UDP acceptance matrix. No throughput threshold:
//! all fixture datagrams are paced and every expected packet is checked.

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use super::super::fixtures::{
    TTL, client_with_key, data, encode, handshake_with_key, scale_public, scale_values,
};
use super::lab::{Lab, empty, read, socket, socket_v6};
use crate::protocol::wire::WireProfile;
use crate::runtime::server::ClientApproval;
use crate::runtime::server::udp::{ClientStep, NativeStep};
use crate::session::Ticket;
use crate::session::delivery::Target;
use crate::transport::{Limits, Transmit};

const SLOTS: usize = 16;
const ROUNDS: u64 = 8;
const RESOURCE_ROUNDS: u64 = 128;

struct Peer {
    socket: UdpSocket,
    codec: WireProfile,
    slot: u8,
    profile: u8,
    ticket: Ticket,
    client: u32,
    server: u32,
}

impl Peer {
    fn open(lab: &mut Lab, index: usize) -> Self {
        let slot = u8::try_from(index).unwrap();
        let profile = slot % 2;
        // Both profiles occur in both address families.
        let socket = if (index / 2) % 2 == 0 {
            socket()
        } else {
            socket_v6()
        };
        let public = scale_public(slot);
        let codec = client_with_key(public, profile);
        let client = u32::from(slot) + 1;
        let server = u32::from(slot) + 1024;
        let native = handshake_with_key(1, client, 0, [1; 32]);
        socket
            .send_to(&encode(&codec, &native), lab.front_for(&socket))
            .unwrap();
        let ClientStep::Forwarded(ticket) = lab.client_poll(
            &socket,
            slot,
            profile,
            &native,
            Some(ClientApproval::Initiation),
        ) else {
            panic!("peer {slot}: initiation was not forwarded");
        };
        assert_eq!(read(&lab.native), (native, lab.back));
        let reply = handshake_with_key(2, server, client, public);
        assert!(matches!(
            lab.native_poll(&reply, Some(Target::Session(ticket))),
            NativeStep::Forwarded(None)
        ));
        lab.expect_wire(&socket, &codec, &reply);
        Self {
            socket,
            codec,
            slot,
            profile,
            ticket,
            client,
            server,
        }
    }

    fn queue_pair(&self, lab: &mut Lab, counter: u64) {
        let incoming = data(self.server, counter);
        let binding = lab
            .server
            .core()
            .unwrap()
            .capture_ingress(self.ticket, lab.now)
            .unwrap();
        self.socket
            .send_to(&encode(&self.codec, &incoming), lab.front_for(&self.socket))
            .unwrap();
        assert!(matches!(
            lab.client_poll(
                &self.socket,
                self.slot,
                self.profile,
                &incoming,
                Some(ClientApproval::Transport(binding)),
            ),
            ClientStep::Queued(_)
        ));
        let outgoing = data(self.client, counter);
        assert!(matches!(
            lab.native_poll(&outgoing, Some(Target::Session(self.ticket))),
            NativeStep::Queued
        ));
    }

    fn verify_pair(&self, lab: &mut Lab, counter: u64) {
        let result = lab.server.flush_payloads(lab.now).unwrap();
        assert_eq!(result.to_native, Transmit::Sent(48));
        assert_eq!(result.to_client, Transmit::Sent(48));
        assert_eq!(
            read(&lab.native),
            (data(self.server, counter).to_vec(), lab.back)
        );
        lab.expect_wire(&self.socket, &self.codec, &data(self.client, counter));
    }

    fn reject_other_ticket(&self, lab: &mut Lab, other: &Self, counter: u64) {
        // The native receiver belongs to this peer, not the supplied ticket.
        assert!(matches!(
            lab.native_poll(
                &data(self.client, counter),
                Some(Target::Session(other.ticket))
            ),
            NativeStep::Rejected(_)
        ));
        // Even independently supplied approval of another binding cannot
        // redirect this peer's native transport message.
        let binding = lab
            .server
            .core()
            .unwrap()
            .capture_ingress(other.ticket, lab.now)
            .unwrap();
        let incoming = data(self.server, counter);
        self.socket
            .send_to(&encode(&self.codec, &incoming), lab.front_for(&self.socket))
            .unwrap();
        assert!(matches!(
            lab.client_poll(
                &self.socket,
                self.slot,
                self.profile,
                &incoming,
                Some(ClientApproval::Transport(binding)),
            ),
            ClientStep::Rejected(_)
        ));
    }
}

fn round(lab: &mut Lab, peers: &[Peer], counter: u64) {
    for batch in peers.chunks(SLOTS) {
        for peer in batch {
            peer.queue_pair(lab, counter);
        }
        let count = batch.len();
        assert_eq!(
            lab.server.pending_payloads(),
            Some([(count, count * 48), (count, count * 48)])
        );
        empty(&lab.native);
        for peer in batch {
            empty(&peer.socket);
        }
        for peer in batch {
            peer.verify_pair(lab, counter);
        }
        assert_eq!(lab.server.pending_payloads(), Some([(0, 0), (0, 0)]));
    }
    empty(&lab.native);
    for peer in peers {
        empty(&peer.socket);
    }
}

fn reject_cross_peer(lab: &mut Lab, peers: &[Peer], counter: u64) {
    for (index, peer) in peers.iter().enumerate() {
        let other = &peers[(index + 1) % peers.len()];
        peer.reject_other_ticket(lab, other, counter);
        assert_eq!(lab.server.pending_payloads(), Some([(0, 0), (0, 0)]));
    }
    empty(&lab.native);
    for peer in peers {
        empty(&peer.socket);
    }
}

fn verify_deadlines_and_stop(lab: &mut Lab, peers: &[Peer]) {
    let core = lab.server.core().unwrap();
    let last = lab.now;
    for peer in peers {
        assert!(core.capture_ingress(peer.ticket, last).is_some());
        assert!(
            core.capture_ingress(peer.ticket, last + TTL).is_none(),
            "peer {}: expired binding still accepted",
            peer.slot
        );
    }
    assert_eq!(lab.server.socket_count(), 3);
    lab.server.stop();
    assert_eq!(lab.server.socket_count(), 0);
    assert!(lab.server.core().is_none());
    assert!(lab.server.pending_payloads().is_none());
    let _v4 = UdpSocket::bind(lab.front).unwrap();
    let _v6 = UdpSocket::bind(lab.front6.unwrap()).unwrap();
    let _native = UdpSocket::bind(lab.back).unwrap();
}

fn run(count: usize, rounds: u64) {
    let limits = Limits {
        slots: SLOTS,
        max_payload: 1500,
        max_age: Duration::from_secs(1),
    };
    let mut lab = Lab::with_server_values(Some(limits), true, &scale_values(count));
    let peers: Vec<_> = (0..count)
        .map(|index| Peer::open(&mut lab, index))
        .collect();
    assert_eq!(peers.len(), count);
    assert_eq!(lab.server.socket_count(), 3);
    let started = Instant::now();
    for counter in 1..=rounds {
        lab.now += Duration::from_millis(1);
        round(&mut lab, &peers, counter);
    }
    let elapsed = started.elapsed();
    reject_cross_peer(&mut lab, &peers, rounds + 1);
    verify_deadlines_and_stop(&mut lab, &peers);
    if rounds == RESOURCE_ROUNDS {
        let datagrams = 2 * count as u64 * rounds;
        println!(
            "\nAWG_SCALE_SAMPLE_V1 peers={count} rounds={rounds} datagrams={datagrams} elapsed_ns={}",
            elapsed.as_nanos()
        );
    }
}

#[test]
fn sixteen_concurrent_client_sessions() {
    run(16, ROUNDS);
}

#[test]
fn sixty_four_concurrent_client_sessions() {
    run(64, ROUNDS);
}

#[test]
fn one_hundred_twenty_eight_concurrent_client_sessions() {
    run(128, ROUNDS);
}

#[test]
fn maximum_256_concurrent_client_sessions() {
    run(256, ROUNDS);
}

#[test]
#[ignore = "isolated release resource probe"]
fn resource_16_clients() {
    run(16, RESOURCE_ROUNDS);
}

#[test]
#[ignore = "isolated release resource probe"]
fn resource_64_clients() {
    run(64, RESOURCE_ROUNDS);
}

#[test]
#[ignore = "isolated release resource probe"]
fn resource_128_clients() {
    run(128, RESOURCE_ROUNDS);
}

#[test]
#[ignore = "isolated release resource probe"]
fn resource_256_clients() {
    run(256, RESOURCE_ROUNDS);
}
