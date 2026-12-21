//! IEC 61850-8-1 GOOSE (Generic Object Oriented Substation Event)
//! publish/subscribe: BER-encoded `goosePdu` frames carried in Ethertype
//! `0x88B8` Ethernet frames, with the standard state-number / sequence-number
//! semantics, retransmission timing and `timeAllowedToLive` supervision.
//!
//! Frames are exchanged through an [`iec61850_l2::Transport`]. A
//! [`LoopbackBus`](iec61850_l2::LoopbackBus) serves tests and single-host
//! demos; a raw `AF_PACKET`/BPF transport serves real substation LANs.
//!
//! Ported from the Go package `pkg/goose`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use thiserror::Error;

pub mod auth;
pub mod frame;
pub mod pdu;
pub mod publisher;
pub mod subscriber;

pub use frame::{Frame, DEFAULT_DST_MAC, ETHER_TYPE};
pub use pdu::Pdu;
pub use publisher::{data_set_source, Publisher, PublisherConfig, ValueSource};
pub use subscriber::{Event, Subscriber, SubscriberConfig};

/// Re-exported so callers need not depend on `iec61850-data` for the time
/// helpers the Go `goose` package exposed.
pub use iec61850_data::{decode_utc_time, encode_utc_time};

/// Errors produced by the GOOSE profile.
#[derive(Debug, Error)]
pub enum GooseError {
    /// The bytes are not a GOOSE frame (Go `ErrNotGOOSE`).
    #[error("goose: not a GOOSE frame")]
    NotGoose,
    /// The APDU did not start with the `goosePdu` application tag.
    #[error("goose: expected goosePdu tag 0x61, got 0x{0:02x}")]
    WrongTag(u8),
    /// A BER field was malformed.
    #[error("goose: {0}")]
    Ber(#[from] iec61850_ber::BerError),
    /// The transport failed.
    #[error("goose: transport: {0}")]
    Transport(#[from] iec61850_l2::L2Error),
}

/// Convenience result alias.
pub type Result<T> = core::result::Result<T, GooseError>;
