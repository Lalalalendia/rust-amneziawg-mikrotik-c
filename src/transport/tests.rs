use std::io::ErrorKind;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

use super::{Endpoint, Limits, Queue, Transmit, UdpBridge};

fn pending(queue: &mut Queue) {
    let result = queue.poll(
        Instant::now(),
        |slot| {
            slot[..3].copy_from_slice(b"old");
            Ok(3)
        },
        |_| Err(ErrorKind::WouldBlock.into()),
    );
    assert_eq!(result.pending, 1);
}

#[test]
fn failed_bind_retains_both_queues_and_publishing_discards_both() {
    let bind = "127.0.0.1:0".parse().unwrap();
    let socket = UdpSocket::bind(bind).unwrap();
    let peer = socket.local_addr().unwrap();
    let valid = Endpoint { bind, peer };
    let mut bridge = UdpBridge::bind(
        valid,
        valid,
        Limits {
            max_age: Duration::from_secs(2),
            max_payload: 64,
            slots: 2,
        },
    )
    .unwrap();
    let before = bridge.addresses().unwrap();
    pending(&mut bridge.outbound);
    pending(&mut bridge.inbound);
    let busy = Endpoint { bind: peer, peer };
    assert_eq!(
        bridge.replace_remote(busy).unwrap_err().kind(),
        ErrorKind::AddrInUse
    );
    assert_eq!(bridge.addresses().unwrap(), before);
    assert_eq!(bridge.replace_remote(valid).unwrap(), (1, 1));
    let after = bridge.addresses().unwrap();
    assert_eq!(before.0, after.0);
    assert_ne!(before.1, after.1);
    let step = bridge.step();
    for progress in [step.inbound, step.outbound] {
        assert_eq!(progress.transmit, Transmit::Idle);
        assert_eq!((progress.pending, progress.pending_bytes), (0, 0));
    }
}
