//! IEC 61850-8-1 MMS (Manufacturing Message Specification) client and server
//! for client/server services: reading and writing data, browsing the object
//! model, reporting and control.
//!
//! MMS PDUs are ASN.1 BER encoded and carried over the ISO transport stack:
//! TPKT (RFC 1006) framing over TCP and the ISO 8073 COTP class-0
//! connection-oriented transport. Two association modes are supported — a
//! compact COTP+MMS handshake and the full OSI upper stack (ISO 8327 Session,
//! ISO 8823 Presentation and ISO 8650 ACSE) — and the server auto-detects
//! which a client uses.
//!
//! Ported from the Go package `pkg/mms`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use thiserror::Error;

pub mod assoc;
pub mod client;
pub mod control;
pub mod ctlclient;
pub mod errors;
pub mod initiate;
pub mod isotp;
pub mod link;
pub mod osi;
pub mod pdu;
pub mod rcb;
pub mod refmap;
pub mod report;
pub mod reportmgr;
pub mod server;
pub mod typed;
pub mod varattr;

pub use assoc::ServerAssociation;
pub use client::{Client, ClientConfig, DataSetMember};
pub use control::CommandTermination;
pub use control::{ControlService, CONTROL_ERROR_BASE};
pub use ctlclient::{ControlClient, CtlValKind, Outcome};
pub use errors::{data_access_error, RejectError, ServiceError};
pub use initiate::InitiateParams;
pub use isotp::IsoConn;
pub use link::MmsLink;
pub use osi::{OsiAddress, OsiAddresses};
pub use pdu::{AccessResult, Envelope, NameListRequest, ObjectName};
pub use rcb::{RcbValues, RcbWrite, RcbWriteError, BRCB_ATTRS, URCB_ATTRS};
pub use report::{InformationReport, LastApplError, Report};
pub use reportmgr::{ReportControl, ReportManager};
pub use server::{Server, ServerConfig};
pub use typed::{TypedData, TypedResult};
pub use varattr::{TypeKind, TypeSpec};

/// Errors produced by the MMS layer.
#[derive(Debug, Error)]
pub enum MmsError {
    /// The peer returned a confirmed-ErrorPDU.
    #[error(transparent)]
    Service(#[from] ServiceError),
    /// The peer rejected the request.
    #[error(transparent)]
    Reject(#[from] RejectError),
    /// A protocol rule was broken.
    #[error("mms: {0}")]
    Protocol(String),
    /// The peer sent a COTP Disconnect Request.
    #[error("mms: peer disconnected (COTP DR, reason {0})")]
    PeerDisconnected(String),
    /// A BER field was malformed.
    #[error("mms: {0}")]
    Ber(#[from] iec61850_ber::BerError),
    /// The association was refused or closed.
    #[error("mms: association closed")]
    Closed,
    /// A request timed out.
    #[error("mms: request timed out")]
    Timeout,
    /// An access was denied by the authorizer.
    #[error(transparent)]
    AccessDenied(#[from] iec61850_security::AccessDenied),
    /// A model operation failed.
    #[error(transparent)]
    Model(#[from] iec61850_model::ModelError),
    /// An I/O operation failed.
    #[error("mms: io: {0}")]
    Io(#[from] std::io::Error),
}

/// Convenience result alias.
pub type Result<T> = core::result::Result<T, MmsError>;
