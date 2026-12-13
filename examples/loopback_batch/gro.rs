//! Bounded Linux UDP GRO reader for the synthetic connected localhost owner.
use std::io::{self, ErrorKind};
use std::mem::{size_of, size_of_val};
use std::net::UdpSocket;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use zeroize::Zeroize;

const BUFFER: usize = 65_536;
const CAP: usize = 1500;
const MAX_SEGMENTS: usize = 64;

#[derive(Default)]
struct Counts {
    calls: u64,
    messages: u64,
    aggregates: u64,
    segments: u64,
    mapped: u64,
    peak: usize,
}

pub(super) struct Reader {
    bytes: Vec<u8>,
    cursor: usize,
    end: usize,
    segment: usize,
    admitted: Instant,
    enabled: bool,
    counts: Counts,
}

// Connected UDP supplies either a single datagram with no cmsg or a
// coalesced payload with one native int UDP_GRO segment size. Never guess.
fn shape(length: usize, gro: Option<i32>) -> io::Result<(usize, usize)> {
    let segment = match gro {
        Some(size) => usize::try_from(size).map_err(|_| ErrorKind::InvalidData)?,
        None => length,
    };
    if length == 0 || length > BUFFER || segment == 0 || segment > CAP || segment > length {
        return Err(ErrorKind::InvalidData.into());
    }
    let count = length.div_ceil(segment);
    if count > MAX_SEGMENTS {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok((segment, count))
}

fn metadata(header: &libc::msghdr, control: &[usize]) -> io::Result<Option<i32>> {
    if header.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
        return Err(ErrorKind::InvalidData.into());
    }
    let used = header.msg_controllen;
    // Linux musl exposes socklen_t here, while glibc already uses size_t.
    #[cfg(target_env = "musl")]
    let used = used as usize;
    if used == 0 {
        return Ok(None);
    }
    // SAFETY: CMSG_LEN/SPACE calculate sizes for this target ABI.
    let (length, space) = unsafe {
        (
            libc::CMSG_LEN(size_of::<libc::c_int>() as _) as usize,
            libc::CMSG_SPACE(size_of::<libc::c_int>() as _) as usize,
        )
    };
    if used < length
        || used > space
        || used > size_of_val(control)
        || header.msg_control.cast_const() != control.as_ptr().cast()
    {
        return Err(ErrorKind::InvalidData.into());
    }
    // SAFETY: the pointer was checked against the live aligned buffer,
    // with at least length bytes available. We accept
    // exactly one expected cmsg and verify its length before reading data.
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(header);
        if cmsg.is_null()
            || (*cmsg).cmsg_len as usize != length
            || (*cmsg).cmsg_level != libc::IPPROTO_UDP
            || (*cmsg).cmsg_type != libc::UDP_GRO
        {
            return Err(ErrorKind::InvalidData.into());
        }
        let value = libc::CMSG_DATA(cmsg).cast::<libc::c_int>().read_unaligned();
        Ok(Some(value))
    }
}

fn enable(socket: &UdpSocket, requested: bool) -> io::Result<bool> {
    if !requested {
        return Ok(false);
    }
    let value: libc::c_int = 1;
    // SAFETY: valid connected socket and initialized integer option.
    let status = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_UDP,
            libc::UDP_GRO,
            (&value as *const libc::c_int).cast(),
            size_of::<libc::c_int>() as _,
        )
    };
    if status == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.raw_os_error(),
        Some(libc::ENOPROTOOPT | libc::EOPNOTSUPP | libc::EINVAL)
    ) {
        // Retain the same metadata-aware reader. No live toggle or switch
        // to an ancillary-blind reader, including after a failed enable.
        return Ok(false);
    }
    Err(error)
}

impl Drop for Reader {
    fn drop(&mut self) {
        // Allocation support is disabled in zeroize; the initialized slice
        // covers our entire fixed-size receive buffer, including any suffix
        // left by a failed conversion or a truncated receive.
        self.bytes.as_mut_slice().zeroize();
    }
}

impl Reader {
    pub(super) fn new(socket: &UdpSocket, requested: bool) -> io::Result<Self> {
        Ok(Self {
            bytes: vec![0; BUFFER],
            cursor: 0,
            end: 0,
            segment: 0,
            admitted: Instant::now(),
            enabled: enable(socket, requested)?,
            counts: Counts::default(),
        })
    }

    fn receive(&mut self, socket: &UdpSocket) -> io::Result<bool> {
        assert_eq!(self.cursor, self.end);
        let mut vector = libc::iovec {
            iov_base: self.bytes.as_mut_ptr().cast(),
            iov_len: self.bytes.len(),
        };
        let mut control = [0usize; 8];
        // SAFETY: initialized C descriptor; buffers remain live throughout
        // recvmsg and metadata inspection. Connected socket filters source.
        let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
        header.msg_iov = &mut vector;
        header.msg_iovlen = 1;
        header.msg_control = control.as_mut_ptr().cast();
        header.msg_controllen = size_of_val(&control) as _;
        self.counts.calls += 1;
        // SAFETY: the descriptor refers only to the initialized writable
        // payload and aligned ancillary buffers above.
        let result =
            unsafe { libc::recvmsg(socket.as_raw_fd(), &mut header, libc::MSG_DONTWAIT as _) };
        if result < 0 {
            let error = io::Error::last_os_error();
            return match error.kind() {
                ErrorKind::WouldBlock | ErrorKind::Interrupted => Ok(false),
                _ => Err(error),
            };
        }
        let length = result as usize;
        let (segment, count) = shape(length, metadata(&header, &control)?)?;
        self.cursor = 0;
        self.end = length;
        self.segment = segment;
        self.admitted = Instant::now();
        self.counts.messages += 1;
        if count > 1 {
            self.counts.aggregates += 1;
        }
        self.counts.segments += count as u64;
        self.counts.peak = self.counts.peak.max(count);
        Ok(true)
    }

    // One receive at most per bounded scheduler step. Preserve unread
    // suffix and original admission time. No wait to fill an aggregate.
    pub(super) fn map<const N: usize>(
        &mut self,
        socket: &UdpSocket,
        mut convert: impl FnMut(usize, &[u8]) -> io::Result<()>,
    ) -> io::Result<(usize, Instant)> {
        if self.cursor == self.end && !self.receive(socket)? {
            return Ok((0, self.admitted));
        }
        if self.admitted.elapsed() >= Duration::from_secs(1) {
            return Err(ErrorKind::TimedOut.into());
        }
        let start = self.cursor;
        let mut count = 0;
        while count < N && self.cursor < self.end {
            let next = (self.cursor + self.segment).min(self.end);
            convert(count, &self.bytes[self.cursor..next])?;
            self.cursor = next;
            count += 1;
        }
        self.bytes[start..self.cursor].zeroize();
        self.counts.mapped += count as u64;
        Ok((count, self.admitted))
    }

    pub(super) fn report(&self, direction: &str) {
        let pending = if self.cursor == self.end {
            0
        } else {
            (self.end - self.cursor).div_ceil(self.segment)
        };
        println!(
            "gro-report,{direction},{},{},{},{},{},{},{},{}",
            u8::from(self.enabled),
            self.counts.calls,
            self.counts.messages,
            self.counts.aggregates,
            self.counts.segments,
            self.counts.mapped,
            pending,
            self.counts.peak,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{CAP, Reader, metadata, shape};
    use crate::gso::try_send;
    use std::io::ErrorKind;
    use std::net::UdpSocket;
    use std::time::{Duration, Instant};

    #[test]
    fn shapes_preserve_short_tail_and_reject_invalid_bounds() {
        assert_eq!(shape(64, None).unwrap(), (64, 1));
        assert_eq!(shape(288, Some(64)).unwrap(), (64, 5));
        assert_eq!(shape(4096, Some(64)).unwrap(), (64, 64));
        for (length, segment) in [
            (0, None),
            (CAP + 1, None),
            (64, Some(0)),
            (64, Some(-1)),
            (64, Some(65)),
            (4160, Some(64)),
        ] {
            assert_eq!(
                shape(length, segment).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn rejects_truncated_payload_or_ancillary() {
        // SAFETY: empty C descriptor; metadata rejects flags before reading.
        let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
        assert_eq!(metadata(&header, &[]).unwrap(), None);
        for flag in [libc::MSG_TRUNC, libc::MSG_CTRUNC] {
            header.msg_flags = flag;
            assert_eq!(
                metadata(&header, &[]).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn real_reader_keeps_suffix_and_exact_bytes() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.connect(receiver.local_addr().unwrap()).unwrap();
        receiver.connect(sender.local_addr().unwrap()).unwrap();
        let mut reader = Reader::new(&receiver, true).unwrap();
        let slots = [[11u8; 64], [22u8; 64], [33u8; 64], [44u8; 64], [55u8; 64]];
        let lengths = [64, 64, 64, 64, 32];
        let mut enabled = true;
        let segmented = try_send(&sender, &slots, &lengths, &mut enabled, None).unwrap();
        if segmented.is_none() {
            for (slot, &length) in slots.iter().zip(&lengths) {
                sender.send(&slot[..length]).unwrap();
            }
        } else {
            assert_eq!(segmented, Some(5));
        }
        let mut received = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(1);
        while received.len() < slots.len() && Instant::now() < deadline {
            let (count, _) = reader
                .map::<2>(&receiver, |_, data| {
                    received.push(data.to_vec());
                    Ok(())
                })
                .unwrap();
            assert!(count <= 2);
            if count == 0 {
                std::thread::yield_now();
            }
        }
        assert_eq!(received.len(), slots.len());
        for (index, packet) in received.iter().enumerate() {
            assert_eq!(packet.as_slice(), &slots[index][..lengths[index]]);
        }
        assert_eq!(reader.counts.segments, 5);
        assert_eq!(reader.counts.mapped, 5);
        assert_eq!(reader.cursor, reader.end);
        assert!(reader.bytes.iter().all(|&byte| byte == 0));
        if reader.enabled && segmented == Some(5) {
            assert_eq!(reader.counts.messages, 1);
            assert_eq!(reader.counts.aggregates, 1);
            assert_eq!(reader.counts.peak, 5);
        }
        assert_eq!(
            reader
                .map::<2>(&receiver, |_, _| panic!("extra packet"))
                .unwrap()
                .0,
            0
        );
    }
}
