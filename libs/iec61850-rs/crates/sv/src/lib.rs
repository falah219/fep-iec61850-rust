//! IEC 61850-9-2 (and the 9-2LE "light edition" profile) Sampled Values:
//! BER-encoded `savPdu` frames carried in Ethertype `0x88BA` Ethernet frames,
//! used to stream instantaneous current and voltage samples from merging units
//! to protection and metering IEDs.
//!
//! Ported from the Go package `pkg/sv`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use thiserror::Error;

pub mod auth;
pub mod frame;
pub mod pdu;
pub mod publisher;
pub mod subscriber;

pub use frame::{Frame, DEFAULT_DST_MAC, ETHER_TYPE};
pub use pdu::{Asdu, Channel, Pdu};
pub use publisher::{ChannelSource, Publisher, PublisherConfig};
pub use subscriber::{Event, Subscriber, SubscriberConfig};

/// Errors produced by the Sampled Values profile.
#[derive(Debug, Error)]
pub enum SvError {
    /// The bytes are not a Sampled Values frame (Go `ErrNotSV`).
    #[error("sv: not a Sampled Values frame")]
    NotSv,
    /// The APDU did not start with the `savPdu` application tag.
    #[error("sv: expected savPdu tag 0x60, got 0x{0:02x}")]
    WrongTag(u8),
    /// A BER field was malformed.
    #[error("sv: {0}")]
    Ber(#[from] iec61850_ber::BerError),
    /// The transport failed.
    #[error("sv: transport: {0}")]
    Transport(#[from] iec61850_l2::L2Error),
}

/// Convenience result alias.
pub type Result<T> = core::result::Result<T, SvError>;
