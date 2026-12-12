// Syntactic negative controls, not evidence of runtime performance.
fn reuse(buffer: &[u8], lock: &Mutex<u32>) {
    let mut v = Vec::with_capacity(1500);
    let _channel = std::sync::mpsc::sync_channel(16);
    let _socket = std::net::UdpSocket::bind("127.0.0.1:0");
    let _guard = lock.lock();
    let _worker = std::thread::spawn(|| {});
    let _owned = buffer.to_vec();
    v.extend_from_slice(buffer);
    for value in buffer {
        let _ = value;
        v.clear();
    }
}
