use super::{Mode, StopReason, open, packet, peer, read};
use awg_proxy_rust::runtime::component::ComponentError;
use awg_proxy_rust::runtime::fixed::driver::{RunCounts, run_fixed, stop_channel};
use std::net::UdpSocket;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn stop_before_first_poll_releases_both_sockets() {
    let (_client, a) = peer();
    let (_server, b) = peer();
    let owner = open(a, b, Mode::Normal, 0).unwrap();
    let (front, back) = owner.addresses().unwrap();
    let (handle, signal) = stop_channel();
    assert!(handle.request());
    assert!(handle.request());
    let report = run_fixed(owner, Instant::now(), signal).unwrap();
    assert_eq!(report.reason, StopReason::Requested);
    assert_eq!(report.counts, RunCounts::default());
    assert_eq!(report.peak_sockets, 2);
    assert_eq!(report.remaining_sockets, 0);
    assert!(!handle.request());
    let _front = UdpSocket::bind(front).unwrap();
    let _back = UdpSocket::bind(back).unwrap();
}

#[test]
fn immediate_deadline_and_disconnected_controller_do_not_poll() {
    let (_client, a) = peer();
    let (_server, b) = peer();
    let (_handle, signal) = stop_channel();
    let owner = open(a, b, Mode::Normal, 0).unwrap();
    let report = run_fixed(owner, Instant::now(), signal).unwrap();
    assert_eq!(report.reason, StopReason::Deadline);
    assert_eq!(report.counts, RunCounts::default());
    assert_eq!(report.remaining_sockets, 0);

    let (handle, signal) = stop_channel();
    drop(handle);
    let owner = open(a, b, Mode::Reverse, 0).unwrap();
    let report = run_fixed(owner, Instant::now(), signal).unwrap();
    assert_eq!(report.reason, StopReason::DependencyStopped);
    assert_eq!(report.counts, RunCounts::default());
    assert_eq!(report.remaining_sockets, 0);
}

#[test]
fn stopped_adapter_cannot_be_restarted_by_driver() {
    let (_client, a) = peer();
    let (_server, b) = peer();
    let mut owner = open(a, b, Mode::Normal, 0).unwrap();
    owner.stop(StopReason::Requested).unwrap();
    let (_handle, signal) = stop_channel();
    assert_eq!(
        run_fixed(owner, Instant::now(), signal),
        Err(ComponentError::AdmissionClosed)
    );
}

#[test]
fn deadline_stops_an_idle_adapter() {
    let (_client, a) = peer();
    let (_server, b) = peer();
    let owner = open(a, b, Mode::Normal, 0).unwrap();
    let (_handle, signal) = stop_channel();
    let report = run_fixed(owner, Instant::now() + Duration::from_millis(20), signal).unwrap();
    assert_eq!(report.reason, StopReason::Deadline);
    assert_eq!(report.counts.polls, report.counts.idle_waits);
    assert_eq!(report.counts.outbound_sent, 0);
    assert_eq!(report.counts.inbound_sent, 0);
    assert_eq!(report.remaining_sockets, 0);
}

#[test]
fn two_continuous_drivers_forward_and_stop_without_manual_polls() {
    let (client, a) = peer();
    let (left, b) = peer();
    let (right, c) = peer();
    let (server, d) = peer();
    let normal = open(a, b, Mode::Normal, 0).unwrap();
    let reverse = open(c, d, Mode::Reverse, 0).unwrap();
    let (n1, n2) = normal.addresses().unwrap();
    let (r1, r2) = reverse.addresses().unwrap();
    let (normal_stop, normal_signal) = stop_channel();
    let (reverse_stop, reverse_signal) = stop_channel();
    let deadline = Instant::now() + Duration::from_secs(15);
    let normal_worker = thread::spawn(move || run_fixed(normal, deadline, normal_signal));
    let reverse_worker = thread::spawn(move || run_fixed(reverse, deadline, reverse_signal));

    let request = packet(4, 96, 17);
    client.send_to(&request, n1).unwrap();
    right.send_to(&read(&left, n2), r1).unwrap();
    assert_eq!(read(&server, r2), request);
    let reply = packet(4, 112, 34);
    server.send_to(&reply, r2).unwrap();
    left.send_to(&read(&right, r1), n2).unwrap();
    assert_eq!(read(&client, n1), reply);

    assert!(normal_stop.request());
    assert!(reverse_stop.request());
    for worker in [normal_worker, reverse_worker] {
        let report = worker.join().unwrap().unwrap();
        assert_eq!(report.reason, StopReason::Requested);
        assert_eq!(report.counts.outbound_sent, 1);
        assert_eq!(report.counts.inbound_sent, 1);
        assert_eq!(report.peak_sockets, 2);
        assert_eq!(report.remaining_sockets, 0);
    }
    for endpoint in [n1, n2, r1, r2] {
        let _released = UdpSocket::bind(endpoint).unwrap();
    }
}
