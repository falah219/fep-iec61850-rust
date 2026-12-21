//! Real layer-2 transport for substation LANs.
//!
//! Ported from `pkg/l2/raw_linux.go`, `raw_darwin.go` and `raw_other.go`.
//!
//! - **Linux** uses an `AF_PACKET` raw socket and needs `CAP_NET_RAW`
//!   (typically root).
//! - **macOS** uses the Berkeley Packet Filter (`/dev/bpf*`) and needs read and
//!   write access to those devices (root, or the `access_bpf` group that
//!   Wireshark's ChmodBPF installs).
//! - Elsewhere the constructor fails so callers fall back to a
//!   [`LoopbackBus`](crate::LoopbackBus) or [`UdpTransport`](crate::UdpTransport).
//!
//! Unlike the blocking Go implementation, reads and writes are driven by
//! [`tokio::io::unix::AsyncFd`], so a raw transport never occupies a thread
//! while idle and `close` wakes a pending `receive`.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::RawTransport;

#[cfg(target_os = "macos")]
mod bpf;
#[cfg(target_os = "macos")]
pub use bpf::RawTransport;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod unsupported;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub use unsupported::RawTransport;

/// Ethertype filter shared by the platform implementations.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Default)]
pub(crate) struct Filter {
    accept: Vec<u16>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Filter {
    pub(crate) fn new(accept: &[u16]) -> Self {
        Self {
            accept: accept.to_vec(),
        }
    }

    /// Reports whether a frame should be delivered.
    ///
    /// An empty filter accepts everything. A VLAN-tagged frame is matched on
    /// its inner Ethertype, as the macOS implementation did; the Linux
    /// implementation additionally always accepted the VLAN Ethertype itself,
    /// which this unified rule subsumes.
    pub(crate) fn wanted(&self, frame: &[u8]) -> bool {
        if frame.len() < crate::ETH_HEADER_LEN {
            return false;
        }
        if self.accept.is_empty() {
            return true;
        }
        match crate::ethertype(frame) {
            Some(et) => self.accept.contains(&et) || self.accept.contains(&crate::VLAN_TPID),
            None => false,
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    fn frame(et: u16) -> Vec<u8> {
        let mut f = vec![0u8; 20];
        f[12..14].copy_from_slice(&et.to_be_bytes());
        f
    }

    #[test]
    fn empty_filter_accepts_all() {
        let f = Filter::new(&[]);
        assert!(f.wanted(&frame(0x0800)));
        assert!(!f.wanted(&[0u8; 4]), "a runt frame is never wanted");
    }

    #[test]
    fn filter_matches_ethertype() {
        let f = Filter::new(&[0x88B8]);
        assert!(f.wanted(&frame(0x88B8)));
        assert!(!f.wanted(&frame(0x88BA)));
    }

    #[test]
    fn filter_follows_vlan_tag() {
        let f = Filter::new(&[0x88B8]);
        let mut tagged = frame(crate::VLAN_TPID);
        tagged[16..18].copy_from_slice(&0x88B8u16.to_be_bytes());
        assert!(f.wanted(&tagged), "inner Ethertype must be matched");
    }
}
