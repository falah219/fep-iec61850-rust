//! Reusable IEC 61850 IED (device) and SCADA (master) simulators built on the
//! model, MMS, GOOSE and layer-2 crates.
//!
//! An [`Ied`] serves MMS (read/write/browse, reporting, control), publishes its
//! breaker and interlock status as GOOSE, and subscribes to peer IEDs' GOOSE to
//! enforce a cross-IED interlock. A [`Master`] connects to IEDs over MMS,
//! receives their reports, and issues select-before-operate controls. An
//! [`SclIed`] is an IED simulator built from any ICD/CID/SCD file.
//!
//! Ported from the Go package `pkg/sim`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::sync::Arc;

use thiserror::Error;

pub mod coerce;
pub mod ied;
pub mod master;
pub mod sclied;

pub use coerce::{coerce_to_attr, set_model_value, touch, LooseValue};
pub use ied::{breaker_name, Ied, IedConfig, POS_CLOSED, POS_OPEN};
pub use master::{pos_name, reason_name, Master, ReportSink, Snapshot, DEFAULT_RCB};
pub use sclied::{
    AuditRecord, AuditSink, ConnSink, ControlEvent, ControlInfo, ControlSink, GooseInfo, RcbInfo,
    SclIed, SclIedConfig,
};

/// Receives human-readable simulator log lines.
///
/// Go used a `func(format string, args ...interface{})`; Rust has no variadic
/// closures, so callers format the line and pass the text.
pub type Logger = Arc<dyn Fn(&str) + Send + Sync>;

/// Builds a logger that prints to standard output.
pub fn stdout_logger() -> Logger {
    Arc::new(|line: &str| println!("{line}"))
}

/// Errors produced by the simulators.
#[derive(Debug, Error)]
pub enum SimError {
    /// An SCL document is required.
    #[error("sim: SCL document required")]
    MissingDocument,
    /// An object reference did not resolve.
    #[error("sim: unknown reference {0}")]
    UnknownReference(String),
    /// A write targeted a structure rather than a leaf.
    #[error("sim: {0} is a structure; write a leaf attribute")]
    NotALeaf(String),
    /// An IED name was not found in the document.
    #[error("sim: unknown IED {0:?}")]
    UnknownIed(String),
    /// A model operation failed.
    #[error(transparent)]
    Model(#[from] iec61850_model::ModelError),
    /// The SCL layer failed.
    #[error(transparent)]
    Scl(#[from] iec61850_scl::SclError),
    /// The MMS layer failed.
    #[error(transparent)]
    Mms(#[from] iec61850_mms::MmsError),
    /// A transport failed.
    #[error(transparent)]
    L2(#[from] iec61850_l2::L2Error),
    /// A GOOSE operation failed.
    #[error(transparent)]
    Goose(#[from] iec61850_goose::GooseError),
    /// An I/O operation failed.
    #[error("sim: io: {0}")]
    Io(#[from] std::io::Error),
}

/// Convenience result alias.
pub type Result<T> = core::result::Result<T, SimError>;
