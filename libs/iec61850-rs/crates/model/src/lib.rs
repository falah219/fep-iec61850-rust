//! The IEC 61850 ACSI (Abstract Communication Service Interface) information
//! model defined in IEC 61850-7-x.
//!
//! A [`Server`] hosts one or more [`LogicalDevice`]s, each logical device hosts
//! [`LogicalNode`]s, and each logical node hosts [`DataObject`]s composed of
//! [`DataAttribute`]s. [`DataSet`]s group references to attributes for
//! reporting, GOOSE and Sampled Values.
//!
//! The model is transport agnostic: the `iec61850-mms`, `iec61850-goose` and
//! `iec61850-sv` crates project this model onto their respective wire formats.
//!
//! Ported from the Go package `pkg/model`.
//!
//! # Example
//!
//! ```
//! use iec61850_model::{cdc, LogicalDevice, LogicalNode, Server, Value};
//!
//! let srv = Server::new("IED1");
//! let mmxu = LogicalNode::new("MMXU1", "MMXU").with_do(cdc::mv("PhV", 230.0));
//! srv.add_logical_device(LogicalDevice::new("SENSORS").with_ln(mmxu));
//!
//! let phv = srv.object_reference("SENSORS/MMXU1.PhV.mag.f").unwrap();
//! assert_eq!(phv.get(), Value::Float32(230.0));
//! phv.set(231.5_f32).unwrap();
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod attribute;
pub mod cdc;
pub mod control;
pub mod dataset;
pub mod server;
pub mod value;

pub use attribute::{AttrRef, DataAttribute, DataObject, IntoFc};
pub use control::{
    AddCause, ApplyError, ApplyFn, ApplyResult, ControlCommand, ControlModel, ControlObject,
    DEFAULT_SELECT_TIMEOUT,
};
pub use dataset::{DataSet, DataSetEntry};
pub use server::{LogicalDevice, LogicalNode, Server};
pub use value::{
    BasicType, BitString, FunctionalConstraint, Quality, Source, Timestamp, Validity, Value,
};

use thiserror::Error;

/// Errors produced by the information model.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModelError {
    /// A value's type does not match the attribute's declared basic type.
    #[error("attribute {name:?}: a {value_type} value is not assignable to {declared}")]
    TypeMismatch {
        /// Attribute name.
        name: String,
        /// Type name of the offered value.
        value_type: &'static str,
        /// The attribute's declared type.
        declared: BasicType,
    },
    /// An object reference did not resolve against the model.
    #[error("object reference {reference:?} does not resolve")]
    UnknownReference {
        /// The reference that failed to resolve.
        reference: String,
    },
}
