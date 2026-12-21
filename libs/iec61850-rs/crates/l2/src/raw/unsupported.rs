//! Fallback for platforms with no raw layer-2 transport.
//!
//! Ported from `pkg/l2/raw_other.go`: the constructor fails so callers fall
//! back to a [`LoopbackBus`](crate::LoopbackBus) or
//! [`UdpTransport`](crate::UdpTransport).

use async_trait::async_trait;

use crate::{L2Error, Result, Transport};

const MSG: &str = "raw layer-2 transport is only available on Linux (AF_PACKET) and macOS (BPF); use a UDP or loopback transport otherwise";

/// Placeholder raw transport. It can never be constructed successfully on this
/// platform.
#[derive(Debug)]
pub struct RawTransport {
    _private: (),
}

impl RawTransport {
    /// Always fails with [`L2Error::Unsupported`] on this platform.
    pub fn open(_if_name: &str, _accept_types: &[u16]) -> Result<Self> {
        Err(L2Error::Unsupported(MSG.to_string()))
    }
}

#[async_trait]
impl Transport for RawTransport {
    async fn send(&self, _frame: &[u8]) -> Result<()> {
        Err(L2Error::Unsupported(MSG.to_string()))
    }

    async fn receive(&self) -> Result<Vec<u8>> {
        Err(L2Error::Unsupported(MSG.to_string()))
    }

    async fn close(&self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_is_unsupported() {
        assert!(matches!(
            RawTransport::open("eth0", &[]),
            Err(L2Error::Unsupported(_))
        ));
    }
}
