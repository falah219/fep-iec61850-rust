//! Datasets: ordered collections of data attribute references.
//!
//! Ported from `pkg/model/dataset.go`.

use std::sync::{Arc, RwLock};

use crate::attribute::AttrRef;
use crate::server::Server;
use crate::value::{FunctionalConstraint, Value};

/// References a single member of a dataset by object reference and caches the
/// resolved attribute for fast sampling.
#[derive(Debug, Clone)]
pub struct DataSetEntry {
    /// The object reference as configured, e.g. `SENSORS/XCBR1.Pos`.
    pub reference: String,
    /// Optional FC restricting a structured member to one functional
    /// constraint.
    pub fc: Option<FunctionalConstraint>,
    /// The resolved attribute, or `None` when the reference did not resolve.
    ///
    /// The Go code kept a nil `Attr` for an unresolvable reference so the
    /// caller could report it; `Option` makes that explicit.
    pub attr: Option<AttrRef>,
}

/// An ordered, named collection of data attribute references used by
/// reporting, GOOSE and Sampled Values control blocks (IEC 61850-7-2 §12).
#[derive(Debug)]
pub struct DataSet {
    /// Dataset name, e.g. `LLN0$DataSet1` or `DataSet1`.
    pub name: String,
    entries: RwLock<Vec<DataSetEntry>>,
}

impl DataSet {
    /// Creates an empty dataset.
    pub fn new(name: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            name: name.into(),
            entries: RwLock::new(Vec::new()),
        })
    }

    /// Builds a dataset and resolves each member against the server
    /// (Go `NewDataSet`, extended with the per-member FC of `AddMember`).
    ///
    /// A reference that cannot be resolved is kept with `attr: None` so the
    /// caller can report it.
    pub fn build(
        name: impl Into<String>,
        srv: &Server,
        members: &[(&str, Option<FunctionalConstraint>)],
    ) -> Arc<Self> {
        let ds = Self::new(name);
        for (reference, fc) in members {
            ds.add_member(srv, reference, fc.clone());
        }
        ds
    }

    /// Builds a dataset from plain references, with no FC restriction
    /// (the exact Go `NewDataSet` signature).
    pub fn from_refs(name: impl Into<String>, srv: &Server, refs: &[&str]) -> Arc<Self> {
        let ds = Self::new(name);
        for reference in refs {
            ds.add_member(srv, reference, None);
        }
        ds
    }

    /// Appends a member resolved against `srv`, restricted to functional
    /// constraint `fc` when the reference names a structure (e.g. a whole data
    /// object `LD/XCBR1.Pos` with FC `ST` yields `{stVal, q, t}`).
    ///
    /// Returns `false` when the reference does not resolve; the entry is still
    /// added, with `attr: None` (Go `AddMember`).
    pub fn add_member(
        &self,
        srv: &Server,
        reference: &str,
        fc: Option<FunctionalConstraint>,
    ) -> bool {
        let attr = srv.object_reference(reference);
        let ok = attr.is_some();
        self.entries
            .write()
            .expect("data set lock poisoned")
            .push(DataSetEntry {
                reference: reference.to_string(),
                fc,
                attr,
            });
        ok
    }

    /// Appends an already resolved member.
    pub fn push_entry(&self, entry: DataSetEntry) {
        self.entries
            .write()
            .expect("data set lock poisoned")
            .push(entry);
    }

    /// Returns a snapshot of the current value of every member in order, taken
    /// under the dataset lock (Go `Values`).
    ///
    /// An unresolved member yields [`Value::Null`], which the encoders write as
    /// an empty structure — the same placeholder the Go code emitted for `nil`.
    pub fn values(&self) -> Vec<Value> {
        let entries = self.entries.read().expect("data set lock poisoned");
        entries
            .iter()
            .map(|e| match &e.attr {
                None => Value::Null,
                Some(a) => a.snapshot(e.fc.as_ref()),
            })
            .collect()
    }

    /// Returns the resolved attributes, with `None` for unresolved references
    /// (Go `Members`).
    pub fn members(&self) -> Vec<Option<AttrRef>> {
        self.entries
            .read()
            .expect("data set lock poisoned")
            .iter()
            .map(|e| e.attr.clone())
            .collect()
    }

    /// Returns a copy of the dataset's entries.
    pub fn entries(&self) -> Vec<DataSetEntry> {
        self.entries.read().expect("data set lock poisoned").clone()
    }

    /// Returns the member object references in order.
    pub fn references(&self) -> Vec<String> {
        self.entries
            .read()
            .expect("data set lock poisoned")
            .iter()
            .map(|e| e.reference.clone())
            .collect()
    }

    /// Number of members.
    pub fn len(&self) -> usize {
        self.entries.read().expect("data set lock poisoned").len()
    }

    /// Reports whether the dataset has no members.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdc;
    use crate::server::{LogicalDevice, LogicalNode};
    use crate::value::FunctionalConstraint as FC;

    fn srv() -> Arc<Server> {
        let s = Server::new("IED1");
        let xcbr = LogicalNode::new("XCBR1", "XCBR").with_do(cdc::dpc("Pos", 2));
        let mmxu = LogicalNode::new("MMXU1", "MMXU").with_do(cdc::mv("Hz", 50.0));
        s.add_logical_device(LogicalDevice::new("SENSORS").with_ln(xcbr).with_ln(mmxu));
        s
    }

    #[test]
    fn values_and_members() {
        let s = srv();
        let ds = DataSet::build(
            "DataSet1",
            &s,
            &[
                ("SENSORS/MMXU1.Hz.mag.f", None),
                ("SENSORS/XCBR1.Pos", Some(FC::Status)),
                ("SENSORS/MISSING.x", None),
            ],
        );
        assert_eq!(ds.len(), 3);
        let vals = ds.values();
        assert_eq!(vals[0], Value::Float32(50.0));
        // Pos restricted to ST yields {stVal, q, t} — ctlVal (CO) is excluded.
        assert_eq!(vals[1].as_slice().map(|s| s.len()), Some(3));
        assert!(vals[2].is_null(), "unresolved member must be null");

        let members = ds.members();
        assert!(members[0].is_some());
        assert!(members[2].is_none());
    }

    #[test]
    fn add_member_reports_resolution() {
        let s = srv();
        let ds = DataSet::new("DS");
        assert!(ds.add_member(&s, "SENSORS/MMXU1.Hz.mag.f", None));
        assert!(!ds.add_member(&s, "SENSORS/NOPE.x", None));
        assert_eq!(ds.len(), 2);
        assert_eq!(
            ds.references(),
            vec![
                "SENSORS/MMXU1.Hz.mag.f".to_string(),
                "SENSORS/NOPE.x".to_string()
            ]
        );
    }

    #[test]
    fn values_track_live_updates() {
        let s = srv();
        let ds = DataSet::from_refs("DS", &s, &["SENSORS/MMXU1.Hz.mag.f"]);
        s.write("SENSORS/MMXU1.Hz.mag.f", 49.5f32).unwrap();
        assert_eq!(ds.values()[0], Value::Float32(49.5));
    }
}
