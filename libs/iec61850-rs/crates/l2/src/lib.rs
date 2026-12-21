//! Layer-2 (Ethernet) transport abstraction shared by the GOOSE and Sampled
//! Values publishers and subscribers.
//!
//! Three transports are provided:
//!
//! - [`LoopbackBus`] — an in-process broadcast domain for tests and demos,
//!   needing no OS privileges.
//! - [`UdpTransport`] — carries whole Ethernet frames as IPv4 multicast UDP
//!   payloads, so simulators in separate processes or hosts can exchange GOOSE
//!   without raw-socket privileges.
//! - [`RawTransport`] — a real layer-2 socket for substation LANs
//!   (Linux `AF_PACKET`, macOS BPF).
//!
//! Ported from the Go package `pkg/l2`. The Go `Transport` interface had
//! blocking `Send`/`Receive`; here they are `async` and take `&self`, so one
//! transport can be shared behind an [`Arc`](std::sync::Arc) by a publisher
//! task and a subscriber task at once.

#![warn(missing_docs)]

use async_trait::async_trait;
use thiserror::Error;

pub mod link;
pub mod loopback;
pub mod raw;
pub mod udp;

pub use link::{LinkHeader, APP_HEADER_LEN};
pub use loopback::{LoopbackBus, LoopbackPort};
pub use raw::RawTransport;
pub use udp::{UdpConfig, UdpTransport};

/// Errors produced by a layer-2 transport.
#[derive(Debug, Error)]
pub enum L2Error {
    /// `Receive` was interrupted by `Close` (Go `ErrClosed`).
    #[error("l2: transport closed")]
    Closed,
    /// A frame was shorter than an Ethernet header.
    #[error("l2: frame too short ({0} bytes, need at least 14)")]
    FrameTooShort(usize),
    /// The named network interface could not be found.
    #[error("l2: interface {name:?}: {source}")]
    Interface {
        /// Interface name.
        name: String,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
    /// A socket operation failed.
    #[error("l2: {op}: {source}")]
    Io {
        /// What was being attempted.
        op: &'static str,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
    /// The transport is not available on this platform or configuration.
    #[error("l2: {0}")]
    Unsupported(String),
}

impl L2Error {
    /// Wraps an I/O error with the operation that produced it.
    pub fn io(op: &'static str, source: std::io::Error) -> Self {
        L2Error::Io { op, source }
    }
}

/// Convenience result alias.
pub type Result<T> = core::result::Result<T, L2Error>;

/// The medium that carries GOOSE/SV frames.
///
/// `send` transmits a fully marshalled Ethernet frame; `receive` waits for the
/// next frame or until the transport is closed.
#[async_trait]
pub trait Transport: Send + Sync {
    /// Transmits a fully marshalled Ethernet frame.
    async fn send(&self, frame: &[u8]) -> Result<()>;

    /// Waits for the next frame. Returns [`L2Error::Closed`] once the transport
    /// has been closed.
    async fn receive(&self) -> Result<Vec<u8>>;

    /// Releases the transport. Closing twice is not an error.
    async fn close(&self) -> Result<()>;
}

#[async_trait]
impl<T: Transport + ?Sized> Transport for std::sync::Arc<T> {
    async fn send(&self, frame: &[u8]) -> Result<()> {
        (**self).send(frame).await
    }
    async fn receive(&self) -> Result<Vec<u8>> {
        (**self).receive().await
    }
    async fn close(&self) -> Result<()> {
        (**self).close().await
    }
}

/// A shared, type-erased transport handle.
pub type SharedTransport = std::sync::Arc<dyn Transport>;

/// Reads the Ethertype from a marshalled Ethernet frame, following a single
/// VLAN tag (`0x8100`) to the inner Ethertype.
pub fn ethertype(frame: &[u8]) -> Option<u16> {
    if frame.len() < 14 {
        return None;
    }
    let et = u16::from_be_bytes([frame[12], frame[13]]);
    if et == VLAN_TPID && frame.len() >= 18 {
        return Some(u16::from_be_bytes([frame[16], frame[17]]));
    }
    Some(et)
}

/// The IEEE 802.1Q VLAN tag protocol identifier.
pub const VLAN_TPID: u16 = 0x8100;

/// Minimum length of an Ethernet header.
pub const ETH_HEADER_LEN: usize = 14;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ethertype_reads_plain_and_tagged_frames() {
        let mut frame = vec![0u8; 20];
        frame[12] = 0x88;
        frame[13] = 0xB8;
        assert_eq!(ethertype(&frame), Some(0x88B8));

        // VLAN-tagged: outer 0x8100, inner at offset 16.
        frame[12] = 0x81;
        frame[13] = 0x00;
        frame[16] = 0x88;
        frame[17] = 0xBA;
        assert_eq!(ethertype(&frame), Some(0x88BA));

        assert_eq!(ethertype(&[0u8; 8]), None);
    }
}
