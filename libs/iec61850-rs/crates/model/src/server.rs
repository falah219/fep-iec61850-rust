//! Logical nodes, logical devices and the server model root.
//!
//! Ported from `pkg/model/model.go`. The Go `Server` guarded its logical-device
//! slice and control registry with a `sync.RWMutex`; that is reproduced here.
//! Logical nodes and data objects were plain slices in Go, appended only while
//! the model was being built, so they are immutable once registered here — the
//! builder methods take ownership and hand back a shared handle.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::attribute::{AttrRef, DataObject};
use crate::control::ControlObject;
use crate::dataset::DataSet;

/// An IEC 61850 logical node (e.g. `MMXU1`, `XCBR1`, `LLN0`).
#[derive(Debug, Default)]
pub struct LogicalNode {
    /// Instance name, e.g. `MMXU1`.
    pub name: String,
    /// Four-character class, e.g. `MMXU`.
    pub class: String,
    /// Data objects hosted by this node.
    pub data_objects: Vec<Arc<DataObject>>,
    /// Datasets declared on this node.
    ///
    /// Late-bound: SCL projection and the simulators create datasets after the
    /// node's data objects exist, so this stays mutable behind a lock.
    data_sets: RwLock<Vec<Arc<DataSet>>>,
}

impl LogicalNode {
    /// Builds an empty logical node.
    pub fn new(name: impl Into<String>, class: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            class: class.into(),
            data_objects: Vec::new(),
            data_sets: RwLock::new(Vec::new()),
        }
    }

    /// Appends a data object while building, returning `self` for chaining.
    pub fn with_do(mut self, obj: DataObject) -> Self {
        self.data_objects.push(Arc::new(obj));
        self
    }

    /// Appends a data object while building.
    pub fn push_do(&mut self, obj: DataObject) -> Arc<DataObject> {
        let obj = Arc::new(obj);
        self.data_objects.push(Arc::clone(&obj));
        obj
    }

    /// Returns the data object with the given name (Go `DO`).
    pub fn data_object(&self, name: &str) -> Option<Arc<DataObject>> {
        self.data_objects.iter().find(|o| o.name == name).cloned()
    }

    /// Registers a dataset on this node.
    pub fn add_data_set(&self, ds: Arc<DataSet>) -> Arc<DataSet> {
        self.data_sets
            .write()
            .expect("data set lock poisoned")
            .push(Arc::clone(&ds));
        ds
    }

    /// Returns the dataset with the given name.
    pub fn data_set(&self, name: &str) -> Option<Arc<DataSet>> {
        self.data_sets
            .read()
            .expect("data set lock poisoned")
            .iter()
            .find(|d| d.name == name)
            .cloned()
    }

    /// Returns every dataset declared on this node.
    pub fn data_sets(&self) -> Vec<Arc<DataSet>> {
        self.data_sets
            .read()
            .expect("data set lock poisoned")
            .clone()
    }
}

/// Groups logical nodes under an IED.
#[derive(Debug, Default)]
pub struct LogicalDevice {
    /// Logical device name, e.g. `SENSORS`.
    pub name: String,
    /// Logical nodes hosted by this device.
    pub logical_nodes: Vec<Arc<LogicalNode>>,
}

impl LogicalDevice {
    /// Builds an empty logical device.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            logical_nodes: Vec::new(),
        }
    }

    /// Appends a logical node while building, returning `self` for chaining.
    pub fn with_ln(mut self, ln: LogicalNode) -> Self {
        self.logical_nodes.push(Arc::new(ln));
        self
    }

    /// Appends a logical node while building.
    pub fn push_ln(&mut self, ln: LogicalNode) -> Arc<LogicalNode> {
        let ln = Arc::new(ln);
        self.logical_nodes.push(Arc::clone(&ln));
        ln
    }

    /// Returns the logical node with the given name (Go `LN`).
    pub fn logical_node(&self, name: &str) -> Option<Arc<LogicalNode>> {
        self.logical_nodes
            .iter()
            .find(|ln| ln.name == name)
            .cloned()
    }
}

/// The root of the model for a single IED.
///
/// It holds logical devices and provides the object-reference based access used
/// by the MMS layer.
#[derive(Debug)]
pub struct Server {
    /// IED name, used as the MMS domain prefix.
    pub ied_name: String,
    logical_devices: RwLock<Vec<Arc<LogicalDevice>>>,
    controls: RwLock<HashMap<String, Arc<ControlObject>>>,
}

impl Server {
    /// Creates an empty server model (Go `NewServer`).
    pub fn new(ied_name: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            ied_name: ied_name.into(),
            logical_devices: RwLock::new(Vec::new()),
            controls: RwLock::new(HashMap::new()),
        })
    }

    /// Registers a logical device and returns a shared handle to it
    /// (Go `AddLogicalDevice`).
    pub fn add_logical_device(&self, ld: LogicalDevice) -> Arc<LogicalDevice> {
        let ld = Arc::new(ld);
        self.logical_devices
            .write()
            .expect("server lock poisoned")
            .push(Arc::clone(&ld));
        ld
    }

    /// Returns the logical device with the given name (Go `LD`).
    pub fn logical_device(&self, name: &str) -> Option<Arc<LogicalDevice>> {
        self.logical_devices
            .read()
            .expect("server lock poisoned")
            .iter()
            .find(|ld| ld.name == name)
            .cloned()
    }

    /// Returns every registered logical device.
    pub fn logical_devices(&self) -> Vec<Arc<LogicalDevice>> {
        self.logical_devices
            .read()
            .expect("server lock poisoned")
            .clone()
    }

    /// Resolves a fully qualified IEC 61850 object reference of the form
    /// `LD/LN.DO[.DA...]` (Go `ObjectReference`).
    ///
    /// Examples:
    /// - `SENSORS/MMXU1.A.phsA.cVal.mag.f`
    /// - `SENSORS/XCBR1.Pos.stVal`
    ///
    /// A reference naming only a data object yields a synthetic structured
    /// attribute wrapping it.
    pub fn object_reference(&self, reference: &str) -> Option<AttrRef> {
        let (ld_name, rest) = reference.split_once('/')?;
        let ld = self.logical_device(ld_name)?;
        let mut parts = rest.split('.');
        let ln_name = parts.next()?;
        let do_name = parts.next()?;
        let ln = ld.logical_node(ln_name)?;
        let obj = ln.data_object(do_name)?;

        let da_name = match parts.next() {
            // Whole DO: wrap in a synthetic struct attribute.
            None => return Some(obj.as_attribute()),
            Some(n) => n,
        };
        let da = obj.attr(da_name)?;
        let tail: Vec<&str> = parts.collect();
        if tail.is_empty() {
            return Some(da);
        }
        da.find(&tail.join("."))
    }

    /// Registers a controllable object on the server (Go `AddControl`).
    pub fn add_control(&self, co: ControlObject) -> Arc<ControlObject> {
        // Keep the published ctlModel in step with how the object actually
        // behaves. A device whose configuration says direct-normal while it
        // demands a select misleads every client that reads it.
        let _ = self.write(
            &format!("{}.ctlModel", co.reference),
            crate::Value::Int(co.model.code() as i64),
        );
        let co = Arc::new(co);
        self.controls
            .write()
            .expect("server lock poisoned")
            .insert(co.reference.clone(), Arc::clone(&co));
        co
    }

    /// Returns the controllable object registered at `reference`
    /// (Go `Control`).
    pub fn control(&self, reference: &str) -> Option<Arc<ControlObject>> {
        self.controls
            .read()
            .expect("server lock poisoned")
            .get(reference)
            .cloned()
    }

    /// Returns every registered control reference.
    pub fn control_refs(&self) -> Vec<String> {
        let mut refs: Vec<String> = self
            .controls
            .read()
            .expect("server lock poisoned")
            .keys()
            .cloned()
            .collect();
        refs.sort();
        refs
    }

    /// Convenience: reads the value at an object reference.
    pub fn read(&self, reference: &str) -> Option<crate::value::Value> {
        self.object_reference(reference).map(|a| a.get())
    }

    /// Convenience: writes a value at an object reference.
    ///
    /// Returns [`ModelError::UnknownReference`](crate::ModelError::UnknownReference)
    /// when the reference does not resolve.
    pub fn write(
        &self,
        reference: &str,
        value: impl Into<crate::value::Value>,
    ) -> Result<(), crate::ModelError> {
        match self.object_reference(reference) {
            Some(a) => a.set(value),
            None => Err(crate::ModelError::UnknownReference {
                reference: reference.to_string(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdc;
    use crate::value::{BasicType, FunctionalConstraint as FC, Value};
    use std::sync::Arc;

    /// Port of `buildTestServer` from `model_test.go`.
    pub(crate) fn build_test_server() -> Arc<Server> {
        let srv = Server::new("IED1");
        let mmxu = LogicalNode::new("MMXU1", "MMXU")
            .with_do(cdc::cmv("A", 12.5, 0.1))
            .with_do(cdc::mv("Hz", 50.0));
        let xcbr = LogicalNode::new("XCBR1", "XCBR").with_do(cdc::dpc("Pos", 2));
        let ld = LogicalDevice::new("SENSORS").with_ln(mmxu).with_ln(xcbr);
        srv.add_logical_device(ld);
        srv
    }

    /// Port of `TestObjectReference`.
    #[test]
    fn object_reference() {
        let srv = build_test_server();

        let attr = srv
            .object_reference("SENSORS/MMXU1.A.cVal.mag.f")
            .expect("expected to resolve CMV magnitude");
        assert_eq!(attr.get(), Value::Float32(12.5));

        let pos = srv
            .object_reference("SENSORS/XCBR1.Pos.stVal")
            .expect("expected to resolve breaker position");
        assert_eq!(pos.get().as_i64(), Some(2));

        assert!(
            srv.object_reference("SENSORS/NOPE.x").is_none(),
            "expected missing reference to fail"
        );
        assert!(
            srv.object_reference("BADFORMAT").is_none(),
            "expected malformed reference to fail"
        );
        // A reference with no data attribute yields the whole data object.
        let whole = srv.object_reference("SENSORS/XCBR1.Pos").expect("whole DO");
        assert_eq!(whole.ty, BasicType::Struct);
        assert_eq!(whole.children.len(), 5); // stVal, q, t, ctlVal, ctlModel
    }

    #[test]
    fn read_write_helpers() {
        let srv = build_test_server();
        srv.write("SENSORS/MMXU1.Hz.mag.f", 49.98f32).unwrap();
        assert_eq!(
            srv.read("SENSORS/MMXU1.Hz.mag.f"),
            Some(Value::Float32(49.98))
        );
        assert!(srv.write("SENSORS/NOPE.x", 1i32).is_err());
        // A wrong type is still rejected through the convenience path.
        assert!(srv.write("SENSORS/MMXU1.Hz.mag.f", "abc").is_err());
    }

    #[test]
    fn logical_node_lookup() {
        let srv = build_test_server();
        let ld = srv.logical_device("SENSORS").unwrap();
        assert!(ld.logical_node("MMXU1").is_some());
        assert!(ld.logical_node("GGIO1").is_none());
        let ln = ld.logical_node("MMXU1").unwrap();
        assert!(ln.data_object("Hz").is_some());
        assert_eq!(ln.data_object("A").unwrap().cdc, "CMV");
        assert!(srv.logical_device("OTHER").is_none());
    }

    #[test]
    fn dataset_registration_is_late_bound() {
        let srv = build_test_server();
        let ld = srv.logical_device("SENSORS").unwrap();
        let ln = ld.logical_node("MMXU1").unwrap();
        let ds = DataSet::build(
            "DataSet1",
            &srv,
            &[("SENSORS/MMXU1.Hz.mag.f", FC::Measurand.into())],
        );
        ln.add_data_set(Arc::clone(&ds));
        assert!(ln.data_set("DataSet1").is_some());
        assert_eq!(ln.data_sets().len(), 1);
    }
}
