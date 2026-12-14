//! Explicit loopback family ownership. No mapped-address or wildcard
//! socket assumptions, no shared ownership and no additional worker.

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};

pub(super) struct Front {
    primary: UdpSocket,
    secondary: Option<UdpSocket>,
    prefer_secondary: bool,
    primary_v4: bool,
}

impl Front {
    pub(super) fn validate(primary: SocketAddr, secondary: Option<SocketAddr>) -> io::Result<()> {
        if !primary.ip().is_loopback()
            || secondary.is_some_and(|other| {
                !other.ip().is_loopback() || other.is_ipv4() == primary.is_ipv4()
            })
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(())
    }

    pub(super) fn bind(primary: SocketAddr, secondary: Option<SocketAddr>) -> io::Result<Self> {
        Self::validate(primary, secondary)?;
        let first = open(primary)?;
        let second = secondary.map(open).transpose()?;
        Ok(Self {
            primary: first,
            secondary: second,
            prefer_secondary: false,
            primary_v4: primary.is_ipv4(),
        })
    }

    pub(super) fn addresses(&self) -> io::Result<(SocketAddr, Option<SocketAddr>)> {
        Ok((
            self.primary.local_addr()?,
            self.secondary
                .as_ref()
                .map(UdpSocket::local_addr)
                .transpose()?,
        ))
    }

    pub(super) fn count(&self) -> usize {
        1 + usize::from(self.secondary.is_some())
    }

    /// Rotate the first checked family on every dual-listener poll. Read
    /// at most one datagram; probe the other only when the first is empty.
    pub(super) fn recv_from(&mut self, slot: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let Some(second) = self.secondary.as_ref() else {
            return self.primary.recv_from(slot);
        };
        let (first, second) = if self.prefer_secondary {
            (second, &self.primary)
        } else {
            (&self.primary, second)
        };
        self.prefer_secondary = !self.prefer_secondary;
        match first.recv_from(slot) {
            Err(error) if error.kind() == ErrorKind::WouldBlock => second.recv_from(slot),
            result => result,
        }
    }

    /// Send only through the listener of the destination's exact family.
    /// No fallback to a different address family or native endpoint.
    pub(super) fn send_to(&self, bytes: &[u8], address: SocketAddr) -> io::Result<usize> {
        if !address.ip().is_loopback() {
            return Err(ErrorKind::InvalidInput.into());
        }
        if address.is_ipv4() == self.primary_v4 {
            return self.primary.send_to(bytes, address);
        }
        self.secondary
            .as_ref()
            .ok_or(ErrorKind::InvalidInput)?
            .send_to(bytes, address)
    }
}

fn open(address: SocketAddr) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind(address)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::Front;
    use std::io::ErrorKind;
    use std::net::UdpSocket;

    #[test]
    fn both_ready_families_alternate_and_empty_family_does_not_block() {
        let mut front = Front::bind(
            "127.0.0.1:0".parse().unwrap(),
            Some("[::1]:0".parse().unwrap()),
        )
        .unwrap();
        let (v4, v6) = front.addresses().unwrap();
        let v6 = v6.unwrap();
        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let b = UdpSocket::bind("[::1]:0").unwrap();
        for n in 0..8 {
            a.send_to(&[n], v4).unwrap();
            b.send_to(&[n + 10], v6).unwrap();
        }
        let mut slot = [0; 8];
        for n in 0..8 {
            assert_eq!(
                front.recv_from(&mut slot).unwrap(),
                (1, a.local_addr().unwrap())
            );
            assert_eq!(slot[0], n);
            assert_eq!(
                front.recv_from(&mut slot).unwrap(),
                (1, b.local_addr().unwrap())
            );
            assert_eq!(slot[0], n + 10);
        }
        b.send_to(&[42], v6).unwrap();
        assert_eq!(
            front.recv_from(&mut slot).unwrap(),
            (1, b.local_addr().unwrap())
        );
        assert_eq!(slot[0], 42);
        assert_eq!(
            front.recv_from(&mut slot).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    }

    #[test]
    fn invalid_or_failed_second_bind_leaves_no_first_listener() {
        let first = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = first.local_addr().unwrap();
        drop(first);
        let occupied = UdpSocket::bind("[::1]:0").unwrap();
        let other = occupied.local_addr().unwrap();
        assert!(
            matches!(Front::bind(address, Some(other)), Err(e) if e.kind() == ErrorKind::AddrInUse)
        );
        let released = UdpSocket::bind(address).unwrap();
        drop(released);
        for bad in ["[::]:0", "127.0.0.1:0"] {
            assert!(matches!(
                Front::bind(address, Some(bad.parse().unwrap())),
                Err(e) if e.kind() == ErrorKind::InvalidInput
            ));
        }
        let single = Front::bind(address, None).unwrap();
        assert_eq!(single.count(), 1);
        assert_eq!(
            single.send_to(&[1], other).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
}
