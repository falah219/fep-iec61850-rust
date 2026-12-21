//! Data attributes and data objects.
//!
//! Ported from `pkg/model/model.go`. The Go code shared a graph of
//! `*DataAttribute` pointers and guarded each attribute's value with its own
//! `sync.RWMutex`; the Rust port shares [`AttrRef`] (an `Arc<DataAttribute>`)
//! and keeps the same per-attribute lock around the mutable value only, so the
//! tree structure is immutable once built and needs no locking to traverse.

use std::sync::{Arc, RwLock};

use crate::value::{BasicType, BitString, FunctionalConstraint, Quality, Timestamp, Value};
use crate::ModelError;

/// A shared handle to a data attribute.
///
/// Stands in for Go's `*DataAttribute`: cheap to clone, safe to share between
/// the MMS server, report manager, GOOSE publisher and application code.
pub type AttrRef = Arc<DataAttribute>;

/// Conversion helper so a functional constraint can be passed as an enum, an
/// `Option`, or a string (`""` meaning "no FC", as in the Go code).
pub trait IntoFc {
    /// Performs the conversion.
    fn into_fc(self) -> Option<FunctionalConstraint>;
}

impl IntoFc for FunctionalConstraint {
    fn into_fc(self) -> Option<FunctionalConstraint> {
        Some(self)
    }
}
impl IntoFc for Option<FunctionalConstraint> {
    fn into_fc(self) -> Option<FunctionalConstraint> {
        self
    }
}
impl IntoFc for &str {
    fn into_fc(self) -> Option<FunctionalConstraint> {
        if self.is_empty() {
            None
        } else {
            Some(FunctionalConstraint::parse(self))
        }
    }
}
impl IntoFc for () {
    fn into_fc(self) -> Option<FunctionalConstraint> {
        None
    }
}

/// A node in the Data Object tree.
///
/// A leaf attribute (no children) carries a value; a structured attribute
/// carries children.
#[derive(Debug)]
pub struct DataAttribute {
    /// Attribute name, e.g. `stVal`, `mag`, `f`.
    pub name: String,
    /// Declared basic type.
    pub ty: BasicType,
    /// Functional constraint, when the attribute declares one.
    pub fc: Option<FunctionalConstraint>,
    /// Child attributes of a structured attribute.
    pub children: Vec<AttrRef>,
    value: RwLock<Value>,
}

impl DataAttribute {
    /// Builds a leaf data attribute with the given basic type and functional
    /// constraint (Go `NewLeaf`).
    pub fn leaf(
        name: impl Into<String>,
        ty: BasicType,
        fc: impl IntoFc,
        value: impl Into<Value>,
    ) -> AttrRef {
        Arc::new(Self {
            name: name.into(),
            ty,
            fc: fc.into_fc(),
            children: Vec::new(),
            value: RwLock::new(value.into()),
        })
    }

    /// Builds a structured (non-leaf) data attribute (Go `NewStruct`).
    pub fn structure(
        name: impl Into<String>,
        fc: impl IntoFc,
        children: impl Into<Vec<AttrRef>>,
    ) -> AttrRef {
        Arc::new(Self {
            name: name.into(),
            ty: BasicType::Struct,
            fc: fc.into_fc(),
            children: children.into(),
            value: RwLock::new(Value::Null),
        })
    }

    /// Returns the current value (Go `Get`).
    pub fn get(&self) -> Value {
        self.value.read().expect("attribute lock poisoned").clone()
    }

    /// Updates the value, rejecting a value that does not fit the declared
    /// basic type (Go `Set`).
    pub fn set(&self, value: impl Into<Value>) -> Result<(), ModelError> {
        let value = value.into();
        if !value.fits(self.ty) {
            return Err(ModelError::TypeMismatch {
                name: self.name.clone(),
                value_type: value.type_name(),
                declared: self.ty,
            });
        }
        *self.value.write().expect("attribute lock poisoned") = value;
        Ok(())
    }

    /// Updates the value without checking the declared type.
    ///
    /// Used by decoders that have already validated the wire type.
    pub fn set_unchecked(&self, value: impl Into<Value>) {
        *self.value.write().expect("attribute lock poisoned") = value.into();
    }

    /// Returns the value in the form it is encoded on the wire: a coded
    /// enumeration (Dbpos, Tcmd) stored as an integer becomes a 2-bit bit
    /// string (Go `WireValue`).
    pub fn wire_value(&self) -> Value {
        let v = self.get();
        if self.ty == BasicType::CodedEnum {
            if let Some(n) = v.as_i64() {
                if !matches!(v, Value::BitString(_)) {
                    return Value::BitString(BitString::from_coded_enum(n));
                }
            }
        }
        v
    }

    /// Returns the current value: the leaf value, or for a structure a
    /// [`Value::Structure`] of its members' snapshots (Go `Snapshot`).
    ///
    /// When `fc` is `Some`, members of a structure that carry a different
    /// functional constraint are omitted.
    pub fn snapshot(&self, fc: Option<&FunctionalConstraint>) -> Value {
        if self.ty != BasicType::Struct {
            return self.wire_value();
        }
        // Once the subtree is known to sit inside `fc`, stop filtering.
        let mut fc = fc;
        if let (Some(own), Some(want)) = (self.fc.as_ref(), fc) {
            if own == want {
                fc = None;
            }
        }
        let mut out = Vec::with_capacity(self.children.len());
        for c in &self.children {
            if let Some(want) = fc {
                if !c.has_fc(want) {
                    continue;
                }
            }
            out.push(c.snapshot(fc));
        }
        Value::Structure(out)
    }

    /// Reports whether the attribute (or, for an attribute without its own FC
    /// such as a sub data object, any descendant) carries functional
    /// constraint `fc` (Go `HasFC`).
    pub fn has_fc(&self, fc: &FunctionalConstraint) -> bool {
        if let Some(own) = &self.fc {
            return own == fc;
        }
        self.children.iter().any(|c| c.has_fc(fc))
    }

    /// Returns the direct child attribute with the given name (Go `Child`).
    pub fn child(&self, name: &str) -> Option<AttrRef> {
        self.children.iter().find(|c| c.name == name).cloned()
    }

    /// Resolves a dotted attribute path (e.g. `mag.f`) relative to this
    /// attribute (Go `Find`).
    ///
    /// An empty path resolves to `self`, so the caller passes the handle it
    /// already holds.
    pub fn find(self: &AttrRef, path: &str) -> Option<AttrRef> {
        if path.is_empty() {
            return Some(Arc::clone(self));
        }
        let mut cur = Arc::clone(self);
        for part in path.split('.') {
            cur = cur.child(part)?;
        }
        Some(cur)
    }

    /// Reports whether this attribute is a leaf.
    pub fn is_leaf(&self) -> bool {
        self.children.is_empty()
    }

    /// Walks the subtree, calling `f` with each attribute and its dotted path
    /// relative to this attribute.
    pub fn walk(self: &AttrRef, f: &mut impl FnMut(&str, &AttrRef)) {
        fn rec(a: &AttrRef, prefix: &str, f: &mut impl FnMut(&str, &AttrRef)) {
            f(prefix, a);
            for c in &a.children {
                let path = if prefix.is_empty() {
                    c.name.clone()
                } else {
                    format!("{prefix}.{}", c.name)
                };
                rec(c, &path, f);
            }
        }
        rec(self, "", f);
    }
}

/// A named instance of a Common Data Class (e.g. an `MMXU.A` of CDC `WYE`).
///
/// It owns a tree of data attributes.
#[derive(Debug, Default)]
pub struct DataObject {
    /// Data object name, e.g. `Pos`, `A`, `Hz`.
    pub name: String,
    /// Common Data Class, e.g. `MV`, `SPS`, `DPC`.
    pub cdc: String,
    /// Top-level attributes.
    pub attributes: Vec<AttrRef>,
}

impl DataObject {
    /// Builds an empty data object.
    pub fn new(name: impl Into<String>, cdc: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cdc: cdc.into(),
            attributes: Vec::new(),
        }
    }

    /// Builds a data object with the given attributes.
    pub fn with_attributes(
        name: impl Into<String>,
        cdc: impl Into<String>,
        attributes: impl Into<Vec<AttrRef>>,
    ) -> Self {
        Self {
            name: name.into(),
            cdc: cdc.into(),
            attributes: attributes.into(),
        }
    }

    /// Appends an attribute, for use while building.
    pub fn push(&mut self, attr: AttrRef) -> &mut Self {
        self.attributes.push(attr);
        self
    }

    /// Returns the top-level data attribute with the given name (Go `Attr`).
    pub fn attr(&self, name: &str) -> Option<AttrRef> {
        self.attributes.iter().find(|a| a.name == name).cloned()
    }

    /// Returns a synthetic structured attribute wrapping the whole data
    /// object, as the Go `ObjectReference` did for a `LD/LN.DO` reference.
    pub fn as_attribute(&self) -> AttrRef {
        Arc::new(DataAttribute {
            name: self.name.clone(),
            ty: BasicType::Struct,
            fc: None,
            children: self.attributes.clone(),
            value: RwLock::new(Value::Null),
        })
    }

    /// Convenience: sets the object's quality attribute `q`, if present.
    pub fn set_quality(&self, q: Quality) {
        if let Some(a) = self.attr("q") {
            a.set_unchecked(Value::Quality(q));
        }
    }

    /// Convenience: sets the object's timestamp attribute `t`, if present.
    pub fn set_time(&self, t: Timestamp) {
        if let Some(a) = self.attr("t") {
            a.set_unchecked(Value::Timestamp(t));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::FunctionalConstraint as FC;

    /// Port of `TestSetTypeChecking`.
    #[test]
    fn set_type_checking() {
        let a = DataAttribute::leaf("f", BasicType::Float32, FC::Measurand, 1.0f32);
        a.set(2.0f32).expect("valid set failed");
        assert_eq!(a.get(), Value::Float32(2.0));
        assert!(a.set("not a float").is_err(), "expected type mismatch");
        // The rejected set left the previous value in place.
        assert_eq!(a.get(), Value::Float32(2.0));
    }

    #[test]
    fn find_dotted_path() {
        let f = DataAttribute::leaf("f", BasicType::Float32, FC::Measurand, 12.5f32);
        let mag = DataAttribute::structure("mag", FC::Measurand, vec![f]);
        let cval = DataAttribute::structure("cVal", FC::Measurand, vec![mag]);
        assert_eq!(
            cval.find("mag.f").map(|a| a.get()),
            Some(Value::Float32(12.5))
        );
        assert!(cval.find("mag.nope").is_none());
        assert_eq!(cval.find("").unwrap().name, "cVal");
    }

    #[test]
    fn snapshot_filters_by_fc() {
        let st = DataAttribute::leaf("stVal", BasicType::Boolean, FC::Status, true);
        let co = DataAttribute::leaf("ctlVal", BasicType::Boolean, FC::Control, false);
        let obj = DataAttribute::structure("Pos", (), vec![st, co]);

        // Unfiltered: both members.
        let all = obj.snapshot(None);
        assert_eq!(all.as_slice().map(|s| s.len()), Some(2));

        // Filtered to ST: only stVal.
        let only_st = obj.snapshot(Some(&FC::Status));
        assert_eq!(
            only_st,
            Value::Structure(vec![Value::Bool(true)]),
            "ST snapshot should hold stVal alone"
        );
    }

    #[test]
    fn coded_enum_wire_value() {
        let a = DataAttribute::leaf("stVal", BasicType::CodedEnum, FC::Status, 2i32);
        assert_eq!(
            a.wire_value(),
            Value::BitString(BitString::from_coded_enum(2))
        );
        // A non-coded attribute is untouched.
        let b = DataAttribute::leaf("stVal", BasicType::Int32, FC::Status, 2i32);
        assert_eq!(b.wire_value(), Value::Int(2));
    }

    #[test]
    fn has_fc_descends() {
        let leaf = DataAttribute::leaf("f", BasicType::Float32, FC::Measurand, 0.0f32);
        let wrapper = DataAttribute::structure("mag", (), vec![leaf]);
        assert!(wrapper.has_fc(&FC::Measurand));
        assert!(!wrapper.has_fc(&FC::Status));
    }

    #[test]
    fn walk_visits_every_node() {
        let f = DataAttribute::leaf("f", BasicType::Float32, FC::Measurand, 1.0f32);
        let mag = DataAttribute::structure("mag", FC::Measurand, vec![f]);
        let mut seen = Vec::new();
        mag.walk(&mut |path, a| seen.push(format!("{path}:{}", a.name)));
        assert_eq!(seen, vec![":mag".to_string(), "f:f".to_string()]);
    }
}
