//! Linux-only bounded, codec-free UDP batching experiment on localhost.
#[cfg(target_os = "linux")]
mod linux {
    use std::io::{self, ErrorKind};
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    use zeroize::Zeroize;

    const SLOTS: usize = 8;
    const CAP: usize = 1500;
    const STRIDE: usize = CAP + 1;

    struct Batch {
        slots: [[u8; STRIDE]; SLOTS],
        lengths: [usize; SLOTS],
        head: usize,
        end: usize,
        admitted: Instant,
    }

    fn count(result: libc::c_int) -> io::Result<usize> {
        if result >= 0 {
            return Ok(result as usize);
        }
        let error = io::Error::last_os_error();
        match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::Interrupted => Ok(0),
            _ => Err(error),
        }
    }

    fn headers(vectors: &mut [libc::iovec; SLOTS]) -> [libc::mmsghdr; SLOTS] {
        std::array::from_fn(|i| {
            // SAFETY: msghdr/mmsghdr contain only C integers and raw pointers;
            // zero initializes optional name, control and flags.
            let mut entry: libc::mmsghdr = unsafe { std::mem::zeroed() };
            entry.msg_hdr.msg_iov = &mut vectors[i];
            entry.msg_hdr.msg_iovlen = 1;
            entry
        })
    }

    impl Batch {
        fn new() -> Self {
            Self {
                slots: [[0; STRIDE]; SLOTS],
                lengths: [0; SLOTS],
                head: 0,
                end: 0,
                admitted: Instant::now(),
            }
        }

        fn empty(&self) -> bool {
            self.head == self.end
        }

        fn receive(&mut self, socket: &UdpSocket) -> io::Result<usize> {
            if !self.empty() {
                return Ok(0);
            }
            self.head = 0;
            self.end = 0;
            let mut vectors = self.slots.each_mut().map(|slot| libc::iovec {
                iov_base: slot.as_mut_ptr().cast(),
                iov_len: STRIDE,
            });
            let mut messages = headers(&mut vectors);
            // SAFETY: initialized descriptors reference distinct writable slots.
            // Socket, arrays and their pointees remain live throughout this call.
            let received = count(unsafe {
                libc::recvmmsg(
                    socket.as_raw_fd(),
                    messages.as_mut_ptr(),
                    SLOTS as libc::c_uint,
                    libc::MSG_DONTWAIT as _,
                    std::ptr::null_mut(),
                )
            })?;
            for (i, message) in messages[..received].iter().enumerate() {
                let length = message.msg_len as usize;
                if length > CAP || message.msg_hdr.msg_flags & libc::MSG_TRUNC != 0 {
                    return Err(ErrorKind::InvalidData.into());
                }
                self.lengths[i] = length;
            }
            self.end = received;
            self.admitted = Instant::now();
            Ok(received)
        }

        fn retire(&mut self, sent: usize) {
            for i in self.head..self.head + sent {
                self.slots[i][..self.lengths[i]].zeroize();
                self.lengths[i] = 0;
            }
            self.head += sent;
        }

        fn transmit(&mut self, socket: &UdpSocket) -> io::Result<usize> {
            let pending = self.end - self.head;
            if pending == 0 {
                return Ok(0);
            }
            if self.admitted.elapsed() >= Duration::from_secs(1) {
                self.retire(pending);
                return Err(ErrorKind::TimedOut.into());
            }
            let mut vectors = std::array::from_fn(|i| {
                let index = self.head + i;
                if index < self.end {
                    libc::iovec {
                        iov_base: self.slots[index].as_mut_ptr().cast(),
                        iov_len: self.lengths[index],
                    }
                } else {
                    libc::iovec {
                        iov_base: std::ptr::null_mut(),
                        iov_len: 0,
                    }
                }
            });
            let mut messages = headers(&mut vectors);
            // SAFETY: pending entries reference initialized live buffers and
            // connected socket. The kernel reads only the supplied lengths.
            let sent = count(unsafe {
                libc::sendmmsg(
                    socket.as_raw_fd(),
                    messages.as_mut_ptr(),
                    pending as libc::c_uint,
                    libc::MSG_DONTWAIT as _,
                )
            })?;
            for (i, message) in messages[..sent].iter().enumerate() {
                if message.msg_len as usize != self.lengths[self.head + i] {
                    return Err(ErrorKind::WriteZero.into());
                }
            }
            self.retire(sent);
            Ok(sent)
        }

        fn step(&mut self, from: &UdpSocket, to: &UdpSocket) -> io::Result<usize> {
            let received = self.receive(from)?;
            Ok(received + self.transmit(to)?)
        }
    }

    impl Drop for Batch {
        fn drop(&mut self) {
            for slot in &mut self.slots {
                slot.zeroize();
            }
        }
    }

    fn local(port: u16) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, port))
    }

    fn socket(bind: u16, peer: u16) -> io::Result<UdpSocket> {
        let socket = UdpSocket::bind(local(bind))?;
        socket.connect(local(peer))?;
        socket.set_nonblocking(true)?;
        Ok(socket)
    }

    fn wait_readable(local: &UdpSocket, remote: &UdpSocket) -> io::Result<()> {
        let mut fds = [local, remote].map(|socket| libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        // SAFETY: two live socket descriptors and initialized pollfd entries.
        count(unsafe { libc::poll(fds.as_mut_ptr(), 2, 10) })?;
        if fds.iter().any(|fd| fd.revents & libc::POLLNVAL != 0) {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(())
    }

    pub fn run() -> io::Result<()> {
        let ports: Vec<u16> = std::env::args()
            .skip(1)
            .take(4)
            .map(|value| value.parse().unwrap())
            .collect();
        assert!(ports.len() == 3 && !ports.contains(&0));
        let local = socket(ports[0], ports[1])?;
        let remote = socket(0, ports[2])?;
        let wait = std::env::var_os("AWG_TEST_BATCH_WAIT").is_some();
        let mut outbound = Batch::new();
        let mut inbound = Batch::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            let progress = outbound.step(&local, &remote)? + inbound.step(&remote, &local)?;
            if wait && progress == 0 && outbound.empty() && inbound.empty() {
                wait_readable(&local, &remote)?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn retirement_keeps_unsent_suffix() {
            let mut batch = Batch::new();
            batch.end = 3;
            batch.lengths[..3].fill(2);
            batch.slots[0][..2].copy_from_slice(b"aa");
            batch.slots[1][..2].copy_from_slice(b"bb");
            batch.slots[2][..2].copy_from_slice(b"cc");
            batch.retire(1);
            assert_eq!(batch.head, 1);
            assert_eq!(&batch.slots[0][..2], &[0, 0]);
            assert_eq!(&batch.slots[1][..2], b"bb");
            assert_eq!(&batch.slots[2][..2], b"cc");
            batch.retire(2);
            assert!(batch.empty());
        }

        #[test]
        fn sends_received_datagrams_in_order() {
            let sender = UdpSocket::bind(local(0)).unwrap();
            let sink = UdpSocket::bind(local(0)).unwrap();
            sink.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let input = socket(0, sender.local_addr().unwrap().port()).unwrap();
            let output = socket(0, sink.local_addr().unwrap().port()).unwrap();
            for bytes in [b"abc", b"def", b"ghi"] {
                sender.send_to(bytes, input.local_addr().unwrap()).unwrap();
            }
            let mut batch = Batch::new();
            assert_eq!(batch.receive(&input).unwrap(), 3);
            assert_eq!(batch.transmit(&output).unwrap(), 3);
            assert!(batch.empty());
            let mut buf = [0; 3];
            for bytes in [b"abc", b"def", b"ghi"] {
                assert_eq!(sink.recv(&mut buf).unwrap(), 3);
                assert_eq!(&buf, bytes);
            }
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    linux::run().unwrap();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux-only batch experiment");
}
