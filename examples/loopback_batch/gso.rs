//! Experimental Linux UDP segmentation on a connected localhost socket.
use std::io::{self, ErrorKind, Read};
use std::mem::{size_of, size_of_val};
use std::net::UdpSocket;
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_SEGMENTS: usize = 64;
const MAX_PAYLOAD: usize = 65_507;

// Owner-local counters; never record payload, addresses or key material.
// Enabled for both sides of the measured A/B; no atomics on packet I/O.
#[derive(Default)]
pub(super) struct Counters {
    pub(super) attempts: u64,
    pub(super) calls: u64,
    pub(super) segments: u64,
    pub(super) retries: u64,
    pub(super) fallbacks: u64,
    pub(super) ordinary_calls: u64,
    pub(super) ordinary_packets: u64,
}

impl Counters {
    pub(super) fn report(&self, direction: &str, pending: usize) {
        println!(
            "gso-report,{direction},{},{},{},{},{},{},{},{pending}",
            self.attempts,
            self.calls,
            self.segments,
            self.retries,
            self.fallbacks,
            self.ordinary_calls,
            self.ordinary_packets
        );
    }
}

// Only the opt-in measurement uses a control pipe. A single byte or EOF
// requests shutdown after the current bounded scheduler step. The reader
// is process-lifetime test infrastructure, not a production worker.
pub(super) fn report_stop() -> io::Result<Option<Arc<AtomicBool>>> {
    if std::env::var_os("AWG_TEST_BATCH_REPORT").is_none() {
        return Ok(None);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let _reader = std::thread::Builder::new()
        .name("gso-report-stop".into())
        .spawn(move || {
            let _ = io::stdin().read(&mut [0u8; 1]);
            flag.store(true, Ordering::Relaxed);
        })?;
    Ok(Some(stop))
}

pub(super) fn stop_requested(stop: Option<&Arc<AtomicBool>>) -> bool {
    stop.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Run {
    count: usize,
    segment: u16,
    bytes: usize,
}

// A run may end with one shorter, nonempty datagram. Never cross a
// zero-length entry, a longer datagram, or the conservative IPv4 limit.
fn plan(lengths: &[usize]) -> Option<Run> {
    let first = *lengths.first()?;
    if first == 0 || first > MAX_PAYLOAD {
        return None;
    }
    let mut run = Run {
        count: 1,
        segment: u16::try_from(first).ok()?,
        bytes: first,
    };
    for &length in lengths.iter().take(MAX_SEGMENTS).skip(1) {
        if length == 0 || length > first || length > MAX_PAYLOAD - run.bytes {
            break;
        }
        run.count += 1;
        run.bytes += length;
        if length < first {
            break;
        }
    }
    (run.count > 1).then_some(run)
}

fn classify(result: io::Result<usize>, run: Run, enabled: &mut bool) -> io::Result<Option<usize>> {
    match result {
        Ok(bytes) if bytes == run.bytes => Ok(Some(run.count)),
        // An anomalous positive short send has ambiguous packet ownership.
        // Abort the experiment; never retry the possibly published run.
        Ok(_) => Err(ErrorKind::WriteZero.into()),
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
            Ok(Some(0))
        }
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(
                    libc::ENOPROTOOPT
                        | libc::EOPNOTSUPP
                        | libc::EINVAL
                        | libc::EMSGSIZE
                        | libc::EIO
                )
            ) =>
        {
            *enabled = false;
            eprintln!("experimental UDP_SEGMENT disabled: {error}");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn send<const STRIDE: usize>(
    socket: &UdpSocket,
    slots: &[[u8; STRIDE]],
    lengths: &[usize],
    run: Run,
) -> io::Result<usize> {
    let mut vectors = [libc::iovec {
        iov_base: std::ptr::null_mut(),
        iov_len: 0,
    }; MAX_SEGMENTS];
    for i in 0..run.count {
        let bytes = slots
            .get(i)
            .and_then(|slot| slot.get(..lengths[i]))
            .ok_or(ErrorKind::InvalidInput)?;
        vectors[i] = libc::iovec {
            iov_base: bytes.as_ptr().cast_mut().cast(),
            iov_len: bytes.len(),
        };
    }
    // usize alignment matches Linux cmsghdr alignment. Space is checked
    // using the target libc's CMSG_SPACE, not a hard-coded ABI offset.
    let mut control = [0usize; 8];
    // SAFETY: msghdr is a C descriptor with null pointers and zero lengths
    // as a valid empty state. All referenced buffers remain live for sendmsg.
    let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
    let space = unsafe { libc::CMSG_SPACE(size_of::<u16>() as _) } as usize;
    if space > size_of_val(&control) {
        return Err(ErrorKind::InvalidInput.into());
    }
    header.msg_iov = vectors.as_mut_ptr();
    header.msg_iovlen = run.count as _;
    header.msg_control = control.as_mut_ptr().cast();
    header.msg_controllen = space as _;
    // SAFETY: control is aligned, initialized and large enough for one
    // cmsghdr and u16; the CMSG helpers use this target's layout.
    let result = unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&header);
        if cmsg.is_null() {
            return Err(ErrorKind::InvalidInput.into());
        }
        (*cmsg).cmsg_level = libc::IPPROTO_UDP;
        (*cmsg).cmsg_type = libc::UDP_SEGMENT;
        (*cmsg).cmsg_len = libc::CMSG_LEN(size_of::<u16>() as _) as _;
        std::ptr::copy_nonoverlapping(
            run.segment.to_ne_bytes().as_ptr(),
            libc::CMSG_DATA(cmsg),
            size_of::<u16>(),
        );
        libc::sendmsg(
            socket.as_raw_fd(),
            &header,
            (libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) as _,
        )
    };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result as usize)
    }
}

/// None: use ordinary sendmmsg. Some(0): retain pending entries. Some(n):
/// retire exactly the n accepted prefix entries. An error aborts the owner.
/// This is an experiment on connected UDP only, not a runtime API.
pub(super) fn try_send<const STRIDE: usize>(
    socket: &UdpSocket,
    slots: &[[u8; STRIDE]],
    lengths: &[usize],
    enabled: &mut bool,
    counters: Option<&mut Counters>,
) -> io::Result<Option<usize>> {
    if !*enabled {
        return Ok(None);
    }
    if slots.len() != lengths.len() || lengths.iter().any(|&length| length > STRIDE) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let Some(run) = plan(lengths) else {
        return Ok(None);
    };
    let result = classify(send(socket, slots, lengths, run), run, enabled);
    if let Some(stats) = counters {
        stats.attempts += 1;
        match &result {
            Ok(Some(0)) => stats.retries += 1,
            Ok(Some(sent)) => {
                stats.calls += 1;
                stats.segments += *sent as u64;
            }
            Ok(None) => stats.fallbacks += 1,
            Err(_) => {}
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{Counters, MAX_PAYLOAD, Run, classify, plan, try_send};
    use std::io::{self, ErrorKind};
    use std::net::UdpSocket;
    use std::time::Duration;

    #[test]
    fn run_preserves_packet_boundaries() {
        assert_eq!(
            plan(&[1400, 1400, 700, 1400]),
            Some(Run {
                count: 3,
                segment: 1400,
                bytes: 3500,
            })
        );
        assert_eq!(plan(&[1400, 700, 1400]).unwrap().count, 2);
        for values in [&[][..], &[0, 100], &[1400, 1500], &[1400, 0], &[32]] {
            assert_eq!(plan(values), None);
        }
        assert_eq!(plan(&[64; 65]).unwrap().count, 64);
        let run = plan(&[1400; 64]).unwrap();
        assert_eq!(run.count, MAX_PAYLOAD / 1400);
        assert!(run.bytes <= MAX_PAYLOAD);
    }

    #[test]
    fn only_confirmed_full_send_retires_entries() {
        let run = plan(&[64, 64, 32]).unwrap();
        let mut enabled = true;
        assert_eq!(classify(Ok(160), run, &mut enabled).unwrap(), Some(3));
        assert_eq!(
            classify(Ok(64), run, &mut enabled).unwrap_err().kind(),
            ErrorKind::WriteZero
        );
        for kind in [ErrorKind::WouldBlock, ErrorKind::Interrupted] {
            assert_eq!(
                classify(Err(kind.into()), run, &mut enabled).unwrap(),
                Some(0)
            );
            assert!(enabled);
        }
        assert!(
            classify(
                Err(io::Error::from_raw_os_error(libc::ECONNREFUSED)),
                run,
                &mut enabled
            )
            .is_err()
        );
        assert!(enabled);
        assert_eq!(
            classify(
                Err(io::Error::from_raw_os_error(libc::ENOPROTOOPT)),
                run,
                &mut enabled
            )
            .unwrap(),
            None
        );
        assert!(!enabled);
    }

    #[test]
    fn real_socket_preserves_bytes_and_short_final_segment() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.connect(receiver.local_addr().unwrap()).unwrap();
        let slots = [[11u8; 64], [22u8; 64], [33u8; 64]];
        let lengths = [64, 64, 32];
        let mut enabled = true;
        let mut counters = Counters::default();
        let result = try_send(&sender, &slots, &lengths, &mut enabled, Some(&mut counters));
        match result.unwrap() {
            Some(3) => {
                assert!(enabled);
                assert_eq!(
                    (counters.calls, counters.segments, counters.fallbacks),
                    (1, 3, 0)
                );
            }
            None => {
                // Older/unsupported kernel: explicitly exercise fallback.
                assert!(!enabled);
                assert_eq!(
                    (counters.calls, counters.segments, counters.fallbacks),
                    (0, 0, 1)
                );
                for (slot, &length) in slots.iter().zip(&lengths) {
                    assert_eq!(sender.send(&slot[..length]).unwrap(), length);
                }
            }
            other => panic!("unexpected send outcome: {other:?}"),
        }
        assert_eq!(counters.attempts, 1);
        assert_eq!(counters.retries, 0);
        let mut actual = [0; 65];
        for (slot, &length) in slots.iter().zip(&lengths) {
            let (n, source) = receiver.recv_from(&mut actual).unwrap();
            assert_eq!(source, sender.local_addr().unwrap());
            assert_eq!(n, length);
            assert_eq!(&actual[..n], &slot[..length]);
        }
        receiver.set_nonblocking(true).unwrap();
        assert_eq!(
            receiver.recv(&mut actual).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    }
}
