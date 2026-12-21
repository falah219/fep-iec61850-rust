//! Backend logic of IEC 61850 Studio.
//!
//! Everything the desktop application does lives here, free of any GUI
//! framework: MMS client associations (browse, read, write, reporting,
//! control), SCL-driven IED simulators, the GOOSE monitor and publisher,
//! single-line diagrams, and automated test plans. The Tauri shell in
//! `../src-tauri` is a thin layer of command wrappers over this crate, so all
//! of this logic is unit-testable without a window.
//!
//! Ported from the Go package in `studio/`, which was bound directly to Wails.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod client;
pub mod goose_mon;
pub mod host;
pub mod simulator;
pub mod sld;
pub mod state;
pub mod testrunner;
pub mod values;

pub use client::{
    ConnConfig, ConnInfo, ControlReq, ControlResult, DetailResult, DomainModel, ItemRef,
    ReadResult, ReportEvent, ServerModel,
};
pub use state::{EventSink, FileDialogs, LogEntry, NoDialogs, NullSink, RecordingSink, Studio};
pub use values::{JValue, ParseError};

use thiserror::Error;

/// Errors the backend reports to the frontend.
///
/// The messages stay in Indonesian, as the UI shows them unchanged.
#[derive(Debug, Error)]
pub enum StudioError {
    /// No such association.
    #[error("koneksi {0} tidak ditemukan")]
    NoConn(String),
    /// No such simulator.
    #[error("simulator {0} tidak ditemukan")]
    NoSim(String),
    /// Anything else, already phrased for the user.
    #[error("{0}")]
    Message(String),
    /// A value typed by the user could not be parsed.
    #[error("{0}")]
    Parse(#[from] ParseError),
    /// The MMS layer failed.
    #[error("{0}")]
    Mms(#[from] iec61850_mms::MmsError),
    /// The SCL layer failed.
    #[error("{0}")]
    Scl(#[from] iec61850_scl::SclError),
    /// A simulator failed.
    #[error("{0}")]
    Sim(#[from] iec61850_sim::SimError),
    /// A transport failed.
    #[error("{0}")]
    L2(#[from] iec61850_l2::L2Error),
    /// An I/O operation failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Serialises as the plain message, so a Tauri command's error reaches the
/// frontend as the string the UI already expects.
impl serde::Serialize for StudioError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

/// Convenience result alias.
pub type Result<T> = core::result::Result<T, StudioError>;
