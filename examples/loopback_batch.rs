//! Linux-only bounded UDP batching experiments on localhost.
#[cfg(target_os = "linux")]
#[path = "loopback_batch/gso.rs"]
mod gso;

#[cfg(target_os = "linux")]
#[path = "loopback_batch/gro.rs"]
mod gro;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::BTreeMap;
    use std::io::{self, ErrorKind};
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    use awg_proxy_rust::config::general::Mode;
    use awg_proxy_rust::config::input::ConfigInput;
    use awg_proxy_rust::config::profile_set::{ProfileAdmission, ProfileSet};
    use awg_proxy_rust::config::validation::JunkBudget;
    use awg_proxy_rust::protocol::wire::WireProfile;
    use zeroize::{Zeroize, Zeroizing};

    const SLOTS: usize = 8;
    const CAP: usize = 1500;
    const STRIDE: usize = CAP + 1;
    const DRAIN_BATCHES: usize = 4;

    // Continue only after a full batch was received and fully transmitted.
    // Always return to the outer scheduler within a bounded number of steps.
    fn drain_ready_batches<const N: usize>(
        mut step: impl FnMut() -> io::Result<(usize, usize)>,
    ) -> io::Result<usize> {
        let mut progress = 0;
        for _ in 0..DRAIN_BATCHES {
            let (received, sent) = step()?;
            progress += received + sent;
            if received != N || sent != received {
                break;
            }
        }
        Ok(progress)
    }

    struct Batch<const N: usize> {
        slots: [[u8; STRIDE]; N],
        lengths: [usize; N],
        head: usize,
        end: usize,
        admitted: Instant,
        gso_enabled: bool,
        counters: Option<super::gso::Counters>,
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

    fn headers<const N: usize>(vectors: &mut [libc::iovec; N]) -> [libc::mmsghdr; N] {
        std::array::from_fn(|i| {
            // SAFETY: msghdr/mmsghdr contain only C integers and raw pointers;
            // zero initializes optional name, control and flags.
            let mut entry: libc::mmsghdr = unsafe { std::mem::zeroed() };
            entry.msg_hdr.msg_iov = &mut vectors[i];
            entry.msg_hdr.msg_iovlen = 1;
            entry
        })
    }

    impl<const N: usize> Batch<N> {
        fn new() -> Self {
            Self {
                slots: [[0; STRIDE]; N],
                lengths: [0; N],
                head: 0,
                end: 0,
                admitted: Instant::now(),
                gso_enabled: false,
                counters: None,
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
                    N as libc::c_uint,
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
            if self.gso_enabled {
                let sent = super::gso::try_send(
                    socket,
                    &self.slots[self.head..self.end],
                    &self.lengths[self.head..self.end],
                    &mut self.gso_enabled,
                    self.counters.as_mut(),
                )?;
                if let Some(sent) = sent {
                    self.retire(sent);
                    return Ok(sent);
                }
            }
            let mut vectors: [libc::iovec; N] = std::array::from_fn(|i| {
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
            if let Some(stats) = &mut self.counters {
                stats.ordinary_calls += 1;
            }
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
            if let Some(stats) = &mut self.counters {
                stats.ordinary_packets += sent as u64;
            }
            self.retire(sent);
            Ok(sent)
        }

        fn step(&mut self, from: &UdpSocket, to: &UdpSocket) -> io::Result<usize> {
            let received = self.receive(from)?;
            Ok(received + self.transmit(to)?)
        }
    }

    impl<const N: usize> Drop for Batch<N> {
        fn drop(&mut self) {
            for slot in &mut self.slots {
                slot.zeroize();
            }
        }
    }

    // Separate input and output slabs: preserve the existing checked codec
    // and measure batching before attempting an in-place transformation.
    struct MappedBatch<const N: usize> {
        input: Batch<N>,
        output: Batch<N>,
        gro: Option<super::gro::Reader>,
    }

    impl<const N: usize> MappedBatch<N> {
        fn new() -> Self {
            Self {
                input: Batch::new(),
                output: Batch::new(),
                gro: None,
            }
        }

        fn convert(&mut self, profile: &WireProfile, encode: bool) -> io::Result<()> {
            assert!(self.output.empty());
            let count = self.input.end - self.input.head;
            for (index, i) in (self.input.head..self.input.end).enumerate() {
                let input = &self.input.slots[i][..self.input.lengths[i]];
                self.output.lengths[index] =
                    convert_packet(profile, encode, input, &mut self.output.slots[index][..CAP])?;
            }
            // Publish only after every conversion succeeds; on error the
            // experiment terminates without transmitting a partial batch.
            self.output.admitted = self.input.admitted;
            self.output.head = 0;
            self.output.end = count;
            self.input.retire(count);
            Ok(())
        }

        fn step_counts(
            &mut self,
            from: &UdpSocket,
            to: &UdpSocket,
            profile: &WireProfile,
            encode: bool,
        ) -> io::Result<(usize, usize)> {
            let mut received = 0;
            if self.output.empty() {
                if let Some(reader) = &mut self.gro {
                    let output = &mut self.output;
                    let (count, admitted) = reader.map::<N>(from, |index, packet| {
                        output.lengths[index] = convert_packet(
                            profile,
                            encode,
                            packet,
                            &mut output.slots[index][..CAP],
                        )?;
                        Ok(())
                    })?;
                    received = count;
                    output.admitted = admitted;
                    output.head = 0;
                    output.end = count;
                } else {
                    received = self.input.receive(from)?;
                    if received != 0 {
                        self.convert(profile, encode)?;
                    }
                }
            }
            Ok((received, self.output.transmit(to)?))
        }

        fn step(
            &mut self,
            from: &UdpSocket,
            to: &UdpSocket,
            profile: &WireProfile,
            encode: bool,
        ) -> io::Result<usize> {
            let (received, sent) = self.step_counts(from, to, profile, encode)?;
            Ok(received + sent)
        }

        fn step_drained(
            &mut self,
            from: &UdpSocket,
            to: &UdpSocket,
            profile: &WireProfile,
            encode: bool,
        ) -> io::Result<usize> {
            drain_ready_batches::<N>(|| self.step_counts(from, to, profile, encode))
        }
    }

    fn convert_packet(
        profile: &WireProfile,
        encode: bool,
        input: &[u8],
        output: &mut [u8],
    ) -> io::Result<usize> {
        let frame = if encode {
            profile.encode(input, output, CAP)
        } else {
            profile.decode(input, output)
        }
        .map_err(|_| ErrorKind::InvalidData)?;
        if frame.prelude_required || frame.length > CAP {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(frame.length)
    }

    // The hot path holds one slot from receive through successful send.
    // The ordinary codec remains the fallback for every unsupported shape.
    struct InPlaceBatch {
        batch: Batch<SLOTS>,
        scratch: Zeroizing<[u8; CAP]>,
    }

    fn convert_slot(
        profile: &WireProfile,
        encode: bool,
        slot: &mut [u8],
        length: usize,
        scratch: &mut [u8],
    ) -> io::Result<usize> {
        let rewritten = if encode {
            profile.try_encode_transport_in_place(&mut slot[..length])
        } else {
            profile.try_decode_transport_in_place(&mut slot[..length])
        }
        .map_err(|_| ErrorKind::InvalidData)?;
        if rewritten {
            return Ok(length);
        }
        let frame = if encode {
            profile.encode(&slot[..length], scratch, CAP)
        } else {
            profile.decode(&slot[..length], scratch)
        }
        .map_err(|_| ErrorKind::InvalidData)?;
        if frame.prelude_required || frame.length > CAP {
            return Err(ErrorKind::InvalidData.into());
        }
        slot[..length].zeroize();
        slot[..frame.length].copy_from_slice(&scratch[..frame.length]);
        scratch[..frame.length].zeroize();
        Ok(frame.length)
    }

    impl InPlaceBatch {
        fn new() -> Self {
            Self {
                batch: Batch::new(),
                scratch: Zeroizing::new([0; CAP]),
            }
        }

        fn convert(&mut self, profile: &WireProfile, encode: bool) -> io::Result<()> {
            for i in self.batch.head..self.batch.end {
                let result = convert_slot(
                    profile,
                    encode,
                    &mut self.batch.slots[i],
                    self.batch.lengths[i],
                    &mut self.scratch[..],
                );
                match result {
                    Ok(length) => self.batch.lengths[i] = length,
                    Err(error) => {
                        self.batch.retire(self.batch.end - self.batch.head);
                        self.scratch.zeroize();
                        return Err(error);
                    }
                }
            }
            Ok(())
        }

        fn step(
            &mut self,
            from: &UdpSocket,
            to: &UdpSocket,
            profile: &WireProfile,
            encode: bool,
        ) -> io::Result<usize> {
            let received = self.batch.receive(from)?;
            if received != 0 {
                self.convert(profile, encode)?;
            }
            Ok(received + self.batch.transmit(to)?)
        }
    }

    fn wire_profile(values: &BTreeMap<String, String>) -> io::Result<WireProfile> {
        let input = ConfigInput::new(values);
        let profiles = ProfileSet::parse(
            &input,
            Mode::Normal,
            ProfileAdmission {
                junk: JunkBudget {
                    max_packets: 0,
                    max_datagram_bytes: 0,
                    max_total_bytes: 0,
                },
                peer_file: None,
            },
        )
        .map_err(|_| ErrorKind::InvalidInput)?;
        let keys = profiles.keys();
        if profiles.summary().profile_count != 1
            || profiles.primary().junk_count != 0
            || profiles.templates().values.iter().any(Option::is_some)
            || *keys.server.as_bytes() == [0; 32]
            || keys
                .client
                .as_ref()
                .is_none_or(|key| *key.as_bytes() == [0; 32])
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        WireProfile::new(&profiles, Mode::Normal, 0).map_err(|_| ErrorKind::InvalidInput.into())
    }

    fn run_mapped(local: &UdpSocket, remote: &UdpSocket, inplace: bool) -> io::Result<()> {
        let values = std::env::vars()
            .filter(|(key, _)| key.starts_with("AWG_"))
            .collect();
        let profile = wire_profile(&values)?;
        let requested = std::env::var("AWG_TEST_BATCH_DEPTH");
        let gso = std::env::var_os("AWG_TEST_BATCH_GSO").is_some();
        let report = std::env::var_os("AWG_TEST_BATCH_REPORT").is_some();
        let gro = match std::env::var("AWG_TEST_BATCH_GRO") {
            Ok(value) if value == "0" => Some(false),
            Ok(value) if value == "1" => Some(true),
            Err(std::env::VarError::NotPresent) => None,
            _ => return Err(ErrorKind::InvalidInput.into()),
        };
        if gro.is_some() && (gso || !report) {
            return Err(ErrorKind::InvalidInput.into());
        }
        if inplace {
            if gso || report || !matches!(requested, Err(std::env::VarError::NotPresent)) {
                return Err(ErrorKind::InvalidInput.into());
            }
            return run_inplace(local, remote, &profile);
        }
        let depth = match requested {
            Ok(value) => parse_depth(&value)?,
            Err(std::env::VarError::NotPresent) => SLOTS,
            Err(_) => return Err(ErrorKind::InvalidInput.into()),
        };
        let drain = std::env::var_os("AWG_TEST_BATCH_DRAIN").is_some();
        if drain && (depth != SLOTS || gso || report || gro.is_some()) {
            return Err(ErrorKind::InvalidInput.into());
        }
        match depth {
            1 => run_mapped_depth::<1>(local, remote, &profile, drain, gso, gro),
            4 => run_mapped_depth::<4>(local, remote, &profile, drain, gso, gro),
            8 => run_mapped_depth::<8>(local, remote, &profile, drain, gso, gro),
            16 => run_mapped_depth::<16>(local, remote, &profile, drain, gso, gro),
            32 => run_mapped_depth::<32>(local, remote, &profile, drain, gso, gro),
            _ => Err(ErrorKind::InvalidInput.into()),
        }
    }

    fn parse_depth(value: &str) -> io::Result<usize> {
        match value {
            "1" => Ok(1),
            "4" => Ok(4),
            "8" => Ok(8),
            "16" => Ok(16),
            "32" => Ok(32),
            _ => Err(ErrorKind::InvalidInput.into()),
        }
    }

    fn run_mapped_depth<const N: usize>(
        local: &UdpSocket,
        remote: &UdpSocket,
        profile: &WireProfile,
        drain: bool,
        gso: bool,
        gro: Option<bool>,
    ) -> io::Result<()> {
        let mut outbound = MappedBatch::<N>::new();
        let mut inbound = MappedBatch::<N>::new();
        outbound.output.gso_enabled = gso;
        inbound.output.gso_enabled = gso;
        if let Some(enabled) = gro {
            outbound.gro = Some(super::gro::Reader::new(local, enabled)?);
            inbound.gro = Some(super::gro::Reader::new(remote, enabled)?);
        }
        let stop = super::gso::report_stop()?;
        if stop.is_some() {
            outbound.output.counters = Some(super::gso::Counters::default());
            inbound.output.counters = Some(super::gso::Counters::default());
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20)
            && !super::gso::stop_requested(stop.as_ref())
        {
            let progress = if drain {
                outbound.step_drained(local, remote, profile, true)?
                    + inbound.step_drained(remote, local, profile, false)?
            } else {
                outbound.step(local, remote, profile, true)?
                    + inbound.step(remote, local, profile, false)?
            };
            if progress == 0 && outbound.output.empty() && inbound.output.empty() {
                wait_readable(local, remote)?;
            }
        }
        for (direction, batch) in [("outbound", &outbound), ("inbound", &inbound)] {
            let output = &batch.output;
            if let Some(stats) = &output.counters {
                stats.report(direction, output.end - output.head);
            }
            if let Some(reader) = &batch.gro {
                reader.report(direction);
            }
        }
        Ok(())
    }

    fn run_inplace(local: &UdpSocket, remote: &UdpSocket, profile: &WireProfile) -> io::Result<()> {
        let mut outbound = InPlaceBatch::new();
        let mut inbound = InPlaceBatch::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            let progress = outbound.step(local, remote, profile, true)?
                + inbound.step(remote, local, profile, false)?;
            if progress == 0 && outbound.batch.empty() && inbound.batch.empty() {
                wait_readable(local, remote)?;
            }
        }
        Ok(())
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
        if std::env::var_os("AWG_TEST_BATCH_INPLACE").is_some() {
            return run_mapped(&local, &remote, true);
        }
        if std::env::var_os("AWG_TEST_BATCH_MAP").is_some() {
            return run_mapped(&local, &remote, false);
        }
        if std::env::var_os("AWG_TEST_BATCH_DEPTH").is_some()
            || std::env::var_os("AWG_TEST_BATCH_GSO").is_some()
            || std::env::var_os("AWG_TEST_BATCH_REPORT").is_some()
            || std::env::var_os("AWG_TEST_BATCH_GRO").is_some()
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let wait = std::env::var_os("AWG_TEST_BATCH_WAIT").is_some();
        let mut outbound = Batch::<SLOTS>::new();
        let mut inbound = Batch::<SLOTS>::new();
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

        fn profile_with(overrides: &[(&str, &str)]) -> WireProfile {
            use base64::{Engine as _, engine::general_purpose::STANDARD};

            let mut values = BTreeMap::new();
            values.insert("AWG_SERVER_PUB".into(), STANDARD.encode([17; 32]));
            values.insert("AWG_CLIENT_PUB".into(), STANDARD.encode([34; 32]));
            values.insert("AWG_JC".into(), "0".into());
            values.insert("AWG_JMIN".into(), "1".into());
            values.insert("AWG_JMAX".into(), "8".into());
            for i in 1..=4 {
                values.insert(format!("AWG_S{i}"), "0".into());
                values.insert(format!("AWG_H{i}"), (100 * i).to_string());
            }
            for (key, value) in overrides {
                values.insert((*key).into(), (*value).into());
            }
            wire_profile(&values).unwrap()
        }

        fn test_profile() -> WireProfile {
            profile_with(&[])
        }

        fn native_packet(sequence: u64) -> [u8; 64] {
            let mut packet = [0x59; 64];
            packet[..4].copy_from_slice(&4u32.to_le_bytes());
            packet[4..8].copy_from_slice(&1u32.to_le_bytes());
            packet[8..16].copy_from_slice(&sequence.to_le_bytes());
            packet
        }

        #[test]
        fn drain_caps_full_batches_and_stops_on_partial_progress() {
            let mut calls = 0;
            let progress = drain_ready_batches::<SLOTS>(|| {
                calls += 1;
                Ok((SLOTS, SLOTS))
            })
            .unwrap();
            assert_eq!(calls, DRAIN_BATCHES);
            assert_eq!(progress, 2 * SLOTS * DRAIN_BATCHES);
            for (received, sent) in [(0, 0), (1, 1), (SLOTS, 3), (0, 3)] {
                let mut calls = 0;
                let progress = drain_ready_batches::<SLOTS>(|| {
                    calls += 1;
                    Ok((received, sent))
                })
                .unwrap();
                assert_eq!(calls, 1);
                assert_eq!(progress, received + sent);
            }
        }

        #[test]
        fn drain_propagates_io_failure() {
            let mut calls = 0;
            let error = drain_ready_batches::<SLOTS>(|| {
                calls += 1;
                if calls == 1 {
                    Ok((SLOTS, SLOTS))
                } else {
                    Err(ErrorKind::ConnectionReset.into())
                }
            })
            .unwrap_err();
            assert_eq!(calls, 2);
            assert_eq!(error.kind(), ErrorKind::ConnectionReset);
        }

        #[test]
        fn only_declared_batch_depths_are_admitted() {
            for depth in [1, 4, 8, 16, 32] {
                assert_eq!(parse_depth(&depth.to_string()).unwrap(), depth);
            }
            for value in ["", "0", "2", "64", "08", "-1"] {
                assert_eq!(
                    parse_depth(value).unwrap_err().kind(),
                    ErrorKind::InvalidInput
                );
            }
        }

        fn check_depth<const N: usize>() {
            let sender = UdpSocket::bind(local(0)).unwrap();
            let sink = UdpSocket::bind(local(0)).unwrap();
            sink.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let input = socket(0, sender.local_addr().unwrap().port()).unwrap();
            let output = socket(0, sink.local_addr().unwrap().port()).unwrap();
            let profile = test_profile();
            for sequence in 0..=N {
                sender
                    .send_to(&native_packet(sequence as u64), input.local_addr().unwrap())
                    .unwrap();
            }
            let mut batch = MappedBatch::<N>::new();
            assert_eq!(
                batch.step_counts(&input, &output, &profile, true).unwrap(),
                (N, N)
            );
            assert_eq!(
                batch.step_counts(&input, &output, &profile, true).unwrap(),
                (1, 1)
            );
            assert!(batch.input.empty() && batch.output.empty());
            assert!(batch.input.slots.iter().flatten().all(|byte| *byte == 0));
            assert!(batch.output.slots.iter().flatten().all(|byte| *byte == 0));
            let mut wire = [0; 64];
            let mut native = [0; 64];
            for sequence in 0..=N {
                assert_eq!(sink.recv(&mut wire).unwrap(), 64);
                profile.decode(&wire, &mut native).unwrap();
                assert_eq!(native, native_packet(sequence as u64));
            }
        }

        #[test]
        fn mapped_depths_bound_real_receive_and_preserve_order() {
            check_depth::<1>();
            check_depth::<4>();
            check_depth::<8>();
            check_depth::<16>();
            check_depth::<32>();
        }

        #[test]
        fn gro_reader_maps_each_native_datagram_without_copying_into_input_slots() {
            let sender = UdpSocket::bind(local(0)).unwrap();
            let sink = UdpSocket::bind(local(0)).unwrap();
            sink.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let input = socket(0, sender.local_addr().unwrap().port()).unwrap();
            let output = socket(0, sink.local_addr().unwrap().port()).unwrap();
            sender.connect(input.local_addr().unwrap()).unwrap();
            let profile = test_profile();
            let mut batch = MappedBatch::<4>::new();
            batch.gro = Some(super::super::gro::Reader::new(&input, true).unwrap());
            let slots = std::array::from_fn::<_, 5, _>(|i| native_packet(i as u64));
            let lengths = [64, 64, 64, 64, 32];
            let mut gso = true;
            let result = super::super::gso::try_send(&sender, &slots, &lengths, &mut gso, None);
            match result.unwrap() {
                Some(5) => {}
                None => {
                    for (slot, &length) in slots.iter().zip(&lengths) {
                        sender.send(&slot[..length]).unwrap();
                    }
                }
                other => panic!("unexpected send result: {other:?}"),
            }
            let deadline = Instant::now() + Duration::from_secs(1);
            let mut sent = 0;
            while sent < slots.len() && Instant::now() < deadline {
                let (_, count) = batch.step_counts(&input, &output, &profile, true).unwrap();
                sent += count;
            }
            assert_eq!(sent, slots.len());
            assert!(batch.input.slots.iter().flatten().all(|&byte| byte == 0));
            let mut wire = [0; 64];
            let mut restored = [0; 64];
            for (slot, &length) in slots.iter().zip(&lengths) {
                let size = sink.recv(&mut wire).unwrap();
                assert_eq!(size, length);
                let decoded = profile.decode(&wire[..size], &mut restored).unwrap();
                assert_eq!(&restored[..decoded.length], &slot[..length]);
            }
        }

        #[test]
        fn mapped_batch_round_trip_and_retirement() {
            let profile = test_profile();
            let mut forward = MappedBatch::<SLOTS>::new();
            let mut reverse = MappedBatch::<SLOTS>::new();
            for i in 0..SLOTS {
                let native = native_packet(i as u64);
                forward.input.slots[i][..64].copy_from_slice(&native);
                forward.input.lengths[i] = 64;
            }
            forward.input.end = SLOTS;
            forward.convert(&profile, true).unwrap();
            assert!(forward.input.empty());
            for i in 0..SLOTS {
                assert_eq!(&forward.input.slots[i][..64], &[0; 64]);
                let wire = &forward.output.slots[i][..64];
                assert_eq!(&wire[..4], &400u32.to_le_bytes());
                assert_eq!(&wire[4..], &native_packet(i as u64)[4..]);
                reverse.input.slots[i][..64].copy_from_slice(wire);
                reverse.input.lengths[i] = 64;
            }
            reverse.input.end = SLOTS;
            reverse.convert(&profile, false).unwrap();
            for i in 0..SLOTS {
                assert_eq!(&reverse.output.slots[i][..64], &native_packet(i as u64));
            }
            forward.output.retire(3);
            assert_eq!(forward.output.head, 3);
            assert_eq!(forward.output.end, SLOTS);
            assert_eq!(&forward.output.slots[3][..4], &400u32.to_le_bytes());
        }

        #[test]
        fn malformed_batch_is_not_published() {
            let profile = test_profile();
            let mut batch = MappedBatch::<SLOTS>::new();
            batch.input.slots[0][..64].copy_from_slice(&native_packet(0));
            batch.input.lengths[0] = 64;
            batch.input.lengths[1] = 1;
            batch.input.end = 2;
            assert!(batch.convert(&profile, true).is_err());
            assert!(batch.output.empty());
        }

        #[test]
        fn inplace_matches_copying_codec_at_all_transport_lengths() {
            for profile in [test_profile(), profile_with(&[("AWG_H4", "4")])] {
                let mut expected = [0; CAP];
                let mut native = [0x59; CAP];
                native[..4].copy_from_slice(&4u32.to_le_bytes());
                for length in 32..=CAP {
                    let mut packet = native;
                    let encoded = profile
                        .encode(&native[..length], &mut expected, CAP)
                        .unwrap();
                    assert_eq!(encoded.length, length);
                    assert!(
                        profile
                            .try_encode_transport_in_place(&mut packet[..length])
                            .unwrap()
                    );
                    assert_eq!(&packet[..length], &expected[..length]);
                    let decoded = profile.decode(&expected[..length], &mut native).unwrap();
                    assert_eq!(decoded.length, length);
                    assert!(
                        profile
                            .try_decode_transport_in_place(&mut packet[..length])
                            .unwrap()
                    );
                    assert_eq!(&packet[..length], &native[..length]);
                }
            }
        }

        #[test]
        fn unsupported_shapes_fall_back_unchanged() {
            let mut handshake = [0; 148];
            handshake[..4].copy_from_slice(&1u32.to_le_bytes());
            let original = handshake;
            let profile = test_profile();
            assert!(
                !profile
                    .try_encode_transport_in_place(&mut handshake)
                    .unwrap()
            );
            assert_eq!(handshake, original);
            let mut wire = [0; CAP];
            let encoded = profile.encode(&handshake, &mut wire, CAP).unwrap();
            let saved = wire;
            assert!(
                !profile
                    .try_decode_transport_in_place(&mut wire[..encoded.length])
                    .unwrap()
            );
            assert_eq!(wire, saved);
            let mut slot = [0; STRIDE];
            let mut scratch = [0; CAP];
            slot[..handshake.len()].copy_from_slice(&handshake);
            let length =
                convert_slot(&profile, true, &mut slot, handshake.len(), &mut scratch).unwrap();
            assert_eq!(length, encoded.length);
            assert_eq!(&slot[..length], &saved[..length]);
            assert_eq!(scratch, [0; CAP]);
            for profile in [
                profile_with(&[("AWG_S4", "16")]),
                profile_with(&[("AWG_H4", "400-410")]),
            ] {
                let mut packet = native_packet(1);
                let before = packet;
                assert!(!profile.try_encode_transport_in_place(&mut packet).unwrap());
                assert!(!profile.try_decode_transport_in_place(&mut packet).unwrap());
                assert_eq!(packet, before);
            }
        }

        #[test]
        fn rejected_transport_lengths_leave_input_unchanged() {
            let profile = test_profile();
            let mut native = [0x59; STRIDE];
            native[..4].copy_from_slice(&4u32.to_le_bytes());
            let mut wire = native;
            wire[..4].copy_from_slice(&400u32.to_le_bytes());
            let original_native = native;
            let original_wire = wire;
            for length in (0..32).chain(std::iter::once(STRIDE)) {
                let mut out = [0; CAP];
                assert_eq!(
                    profile.try_encode_transport_in_place(&mut native[..length]),
                    profile
                        .encode(&original_native[..length], &mut out, CAP)
                        .map(|_| true)
                );
                assert_eq!(
                    profile.try_decode_transport_in_place(&mut wire[..length]),
                    profile
                        .decode(&original_wire[..length], &mut out)
                        .map(|_| true)
                );
                assert_eq!(native, original_native);
                assert_eq!(wire, original_wire);
            }
        }

        #[test]
        fn inplace_invalid_batch_is_retired_without_send() {
            let profile = test_profile();
            let mut batch = InPlaceBatch::new();
            batch.batch.slots[0][..64].copy_from_slice(&native_packet(0));
            batch.batch.lengths[..2].copy_from_slice(&[64, 1]);
            batch.batch.end = 2;
            assert!(batch.convert(&profile, true).is_err());
            assert!(batch.batch.empty());
            assert_eq!(&batch.batch.slots[0][..64], &[0; 64]);
        }

        #[test]
        fn retirement_keeps_unsent_suffix() {
            let mut batch = Batch::<SLOTS>::new();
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
            let mut batch = Batch::<SLOTS>::new();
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
