// Syntax-only fixture. Not a runtime example.
fn candidates(buffer: &[u8], lock: &Mutex<u32>) {
    let _channel = std::sync::mpsc::channel();
    loop {
        let _owned = buffer.to_vec();
        let mut v = Vec::with_capacity(1500);
        v.extend_from_slice(buffer);
        let _guard = lock.lock();
        let _socket = std::net::UdpSocket::bind("127.0.0.1:0");
        let _worker = std::thread::spawn(|| {});
    }
}
