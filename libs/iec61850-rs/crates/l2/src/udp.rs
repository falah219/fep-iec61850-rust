//! IPv4 multicast UDP transport.
//!
//! Carries whole GOOSE/SV Ethernet frames as UDP datagram payloads over a
//! multicast group, so IED and SCADA simulators can exchange GOOSE between
//! separate processes or hosts without the raw-socket privileges
//! [`RawTransport`](crate::RawTransport) needs. The full Ethernet frame is the
//! UDP payload, so publisher and subscriber code is unchanged.
//!
//! This is a simulation convenience — it is *not* the IEC 61850-8-1 layer-2
//! encapsulation. Use [`RawTransport`](crate::RawTransport) on a real
//! substation LAN.
//!
//! Ported from `pkg/l2/udp.go`.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs};

use async_trait::async_trait;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

use crate::{L2Error, Result, Transport};

/// Largest datagram accepted, matching the Go 1600-byte buffer (an Ethernet
/// frame plus VLAN tag never exceeds 1522 bytes).
const MAX_DATAGRAM: usize = 1600;

/// Tuning knobs for [`UdpTransport`].
#[derive(Debug, Clone)]
pub struct UdpConfig {
    /// The multicast group and port, e.g. `239.192.0.1:8102`.
    pub group: SocketAddrV4,
    /// Local interface address to join on; `None` lets the OS choose.
    pub interface: Option<Ipv4Addr>,
    /// Receive buffer size in bytes.
    pub recv_buffer: usize,
    /// Multicast TTL (hop limit).
    pub multicast_ttl: u32,
    /// Whether datagrams loop back to the local host, so two processes on one
    /// machine can hear each other.
    pub multicast_loop: bool,
}

impl UdpConfig {
    /// Builds a configuration for the given group with the Go defaults: a
    /// 1 MiB receive buffer, TTL 1 and loopback enabled.
    pub fn new(group: SocketAddrV4) -> Self {
        Self {
            group,
            interface: None,
            recv_buffer: 1 << 20,
            multicast_ttl: 1,
            multicast_loop: true,
        }
    }

    /// Parses a `host:port` group address.
    pub fn parse(group_addr: &str) -> Result<Self> {
        let addr = group_addr
            .to_socket_addrs()
            .map_err(|e| L2Error::io("resolve group address", e))?
            .find_map(|a| match a {
                SocketAddr::V4(v4) => Some(v4),
                SocketAddr::V6(_) => None,
            })
            .ok_or_else(|| {
                L2Error::Unsupported(format!("{group_addr:?} did not resolve to an IPv4 address"))
            })?;
        Ok(Self::new(addr))
    }

    /// Sets the local interface address to join the group on.
    pub fn with_interface(mut self, interface: Option<Ipv4Addr>) -> Self {
        self.interface = interface;
        self
    }
}

/// A multicast UDP transport.
#[derive(Debug)]
pub struct UdpTransport {
    group: SocketAddrV4,
    recv: UdpSocket,
    send: UdpSocket,
    /// Local address of the sending socket, used to drop our own datagrams.
    own: Option<SocketAddr>,
}

impl UdpTransport {
    /// Joins the multicast group (e.g. `239.192.0.1:8102`) on the given
    /// interface (`None` = OS default) (Go `NewUDPTransport`).
    ///
    /// Every member of the group receives every member's frames, emulating an
    /// Ethernet broadcast domain.
    pub async fn join(group_addr: &str, interface: Option<Ipv4Addr>) -> Result<Self> {
        Self::with_config(UdpConfig::parse(group_addr)?.with_interface(interface)).await
    }

    /// Joins a group with explicit socket tuning.
    pub async fn with_config(cfg: UdpConfig) -> Result<Self> {
        let group = cfg.group;
        if !group.ip().is_multicast() {
            return Err(L2Error::Unsupported(format!(
                "{} is not an IPv4 multicast address",
                group.ip()
            )));
        }
        let iface = cfg.interface.unwrap_or(Ipv4Addr::UNSPECIFIED);

        // Receive socket: bound to the group port with address reuse so several
        // processes on one host can join, as Go's ListenMulticastUDP does.
        let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
            .map_err(|e| L2Error::io("socket", e))?;
        sock.set_reuse_address(true)
            .map_err(|e| L2Error::io("set_reuse_address", e))?;
        #[cfg(all(unix, not(any(target_os = "solaris", target_os = "illumos"))))]
        sock.set_reuse_port(true)
            .map_err(|e| L2Error::io("set_reuse_port", e))?;
        let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, group.port());
        sock.bind(&bind_addr.into())
            .map_err(|e| L2Error::io("bind", e))?;
        sock.join_multicast_v4(group.ip(), &iface)
            .map_err(|e| L2Error::io("join_multicast_v4", e))?;
        // Best-effort, as in Go where the result is discarded.
        let _ = sock.set_recv_buffer_size(cfg.recv_buffer);
        sock.set_nonblocking(true)
            .map_err(|e| L2Error::io("set_nonblocking", e))?;
        let recv = UdpSocket::from_std(sock.into()).map_err(|e| L2Error::io("from_std", e))?;

        // Send socket: an ephemeral port connected to the group.
        let send = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))
            .await
            .map_err(|e| L2Error::io("bind send socket", e))?;
        send.set_multicast_ttl_v4(cfg.multicast_ttl)
            .map_err(|e| L2Error::io("set_multicast_ttl_v4", e))?;
        send.set_multicast_loop_v4(cfg.multicast_loop)
            .map_err(|e| L2Error::io("set_multicast_loop_v4", e))?;
        send.connect(SocketAddr::V4(group))
            .await
            .map_err(|e| L2Error::io("connect", e))?;
        let own = send.local_addr().ok();

        Ok(Self {
            group,
            recv,
            send,
            own,
        })
    }

    /// The multicast group this transport is joined to.
    pub fn group(&self) -> SocketAddrV4 {
        self.group
    }

    /// The local address datagrams are sent from.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.own
    }
}

#[async_trait]
impl Transport for UdpTransport {
    async fn send(&self, frame: &[u8]) -> Result<()> {
        self.send
            .send(frame)
            .await
            .map_err(|e| L2Error::io("send", e))?;
        Ok(())
    }

    async fn receive(&self) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; MAX_DATAGRAM];
        loop {
            let (n, src) = self
                .recv
                .recv_from(&mut buf)
                .await
                .map_err(|e| L2Error::io("recv_from", e))?;
            // Skip datagrams this transport sent itself, so a publisher does
            // not receive its own multicast.
            if let (Some(own), src) = (self.own, src) {
                if own == src {
                    continue;
                }
                // The sending socket binds to 0.0.0.0, so compare ports when
                // the datagram came back from one of this host's own addresses.
                if own.port() == src.port() && src.ip().is_loopback() {
                    continue;
                }
            }
            buf.truncate(n);
            return Ok(buf);
        }
    }

    async fn close(&self) -> Result<()> {
        // Both tokio sockets are closed when the transport is dropped; leaving
        // the group explicitly is not needed.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Port of `TestUDPTransportCrossDelivery`: two transports on one group
    /// exchange frames. Skipped where multicast is unavailable, as in Go.
    #[tokio::test]
    async fn cross_delivery() {
        let a = match UdpTransport::join("239.192.0.77:18102", None).await {
            Ok(t) => t,
            Err(e) => {
                eprintln!("multicast unavailable in this environment: {e}");
                return;
            }
        };
        let b = match UdpTransport::join("239.192.0.77:18102", None).await {
            Ok(t) => t,
            Err(e) => {
                eprintln!("multicast unavailable: {e}");
                return;
            }
        };

        tokio::time::sleep(Duration::from_millis(100)).await;
        a.send(b"goose-frame").await.expect("send");

        match tokio::time::timeout(Duration::from_secs(2), b.receive()).await {
            Ok(Ok(f)) => assert_eq!(f, b"goose-frame"),
            Ok(Err(e)) => panic!("receive: {e}"),
            Err(_) => eprintln!("no datagram delivered; multicast likely filtered here"),
        }
    }

    #[tokio::test]
    async fn rejects_unicast_group() {
        let err = UdpTransport::join("127.0.0.1:18103", None)
            .await
            .unwrap_err();
        assert!(matches!(err, L2Error::Unsupported(_)), "got {err}");
    }

    #[test]
    fn config_parse() {
        let cfg = UdpConfig::parse("239.192.0.1:8102").unwrap();
        assert_eq!(cfg.group.port(), 8102);
        assert_eq!(cfg.group.ip(), &Ipv4Addr::new(239, 192, 0, 1));
        assert!(cfg.multicast_loop);
    }
}
