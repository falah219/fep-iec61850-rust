//! `DataTypeTemplates`: reusable logical-node, data-object, data-attribute and
//! enumeration type definitions, and instantiation of data objects from them.
//!
//! Ported from `pkg/scl/scl.go` (the template types) and
//! `pkg/scl/template.go` (the builder).

use std::collections::HashMap;

use iec61850_model::{
    AttrRef, BasicType as T, DataAttribute, DataObject, FunctionalConstraint, LogicalNode, Quality,
    Timestamp, Value,
};
use serde::Deserialize;

use crate::{Doi, Ln, Scl, Sdi};

/// Guards against recursive or cyclic type definitions (Go `maxTemplateDepth`).
pub const MAX_TEMPLATE_DEPTH: usize = 12;

/// Holds reusable type definitions.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DataTypeTemplates {
    /// Logical node types.
    #[serde(rename = "LNodeType", default)]
    pub lnode_types: Vec<LNodeType>,
    /// Data object types.
    #[serde(rename = "DOType", default)]
    pub do_types: Vec<DoType>,
    /// Structured data attribute types.
    #[serde(rename = "DAType", default)]
    pub da_types: Vec<DaType>,
    /// Enumeration types.
    #[serde(rename = "EnumType", default)]
    pub enum_types: Vec<EnumType>,
}

/// A reference from an `LNodeType` to a `DOType`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LNodeTypeDo {
    /// Data object name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Referenced `DOType` identifier.
    #[serde(rename = "@type", default)]
    pub ty: String,
}

/// Defines the data objects of a logical node type.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LNodeType {
    /// Type identifier.
    #[serde(rename = "@id", default)]
    pub id: String,
    /// LN class this type serves.
    #[serde(rename = "@lnClass", default)]
    pub ln_class: String,
    /// The data objects.
    #[serde(rename = "DO", default)]
    pub dos: Vec<LNodeTypeDo>,
}

/// A default value carried by a DA/BDA template.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TypeVal {
    /// Setting group the value applies to.
    #[serde(rename = "@sGroup", default)]
    pub s_group: String,
    /// The literal.
    #[serde(rename = "$text", default)]
    pub value: String,
}

/// A data attribute of a `DOType`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DoTypeDa {
    /// Attribute name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Functional constraint.
    #[serde(rename = "@fc", default)]
    pub fc: String,
    /// Basic type.
    #[serde(rename = "@bType", default)]
    pub b_type: String,
    /// Referenced `DAType` or `EnumType`.
    #[serde(rename = "@type", default)]
    pub ty: String,
    /// Array length, when an array.
    #[serde(rename = "@count", default)]
    pub count: String,
    /// Default values.
    #[serde(rename = "Val", default)]
    pub vals: Vec<TypeVal>,
}

/// A sub data object of a `DOType`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DoTypeSdo {
    /// Sub data object name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Referenced `DOType`.
    #[serde(rename = "@type", default)]
    pub ty: String,
}

/// Defines the attributes of a data object type.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DoType {
    /// Type identifier.
    #[serde(rename = "@id", default)]
    pub id: String,
    /// Common Data Class.
    #[serde(rename = "@cdc", default)]
    pub cdc: String,
    /// The attributes.
    #[serde(rename = "DA", default)]
    pub das: Vec<DoTypeDa>,
    /// The sub data objects.
    #[serde(rename = "SDO", default)]
    pub sdos: Vec<DoTypeSdo>,
}

/// A basic data attribute of a `DAType`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DaTypeBda {
    /// Attribute name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Basic type.
    #[serde(rename = "@bType", default)]
    pub b_type: String,
    /// Referenced `DAType` or `EnumType`.
    #[serde(rename = "@type", default)]
    pub ty: String,
    /// Array length, when an array.
    #[serde(rename = "@count", default)]
    pub count: String,
    /// Default values.
    #[serde(rename = "Val", default)]
    pub vals: Vec<TypeVal>,
}

/// Defines a structured data attribute type.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DaType {
    /// Type identifier.
    #[serde(rename = "@id", default)]
    pub id: String,
    /// The member attributes.
    #[serde(rename = "BDA", default)]
    pub bdas: Vec<DaTypeBda>,
}

/// One literal of an enumeration.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct EnumVal {
    /// Ordinal value.
    #[serde(rename = "@ord", default)]
    pub ord: i64,
    /// Literal text.
    #[serde(rename = "$text", default)]
    pub text: String,
}

/// Defines an enumeration.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct EnumType {
    /// Type identifier.
    #[serde(rename = "@id", default)]
    pub id: String,
    /// The literals.
    #[serde(rename = "EnumVal", default)]
    pub vals: Vec<EnumVal>,
}

/// Maps an SCL `bType` to the model basic type (Go `BasicTypeOf`).
pub fn basic_type_of(b_type: &str) -> T {
    match b_type {
        "BOOLEAN" => T::Boolean,
        "INT8" => T::Int8,
        "INT16" => T::Int16,
        "INT24" | "INT32" => T::Int32,
        "INT64" => T::Int64,
        "INT128" => T::Int128,
        "INT8U" => T::Uint8,
        "INT16U" => T::Uint16,
        "INT24U" | "INT32U" => T::Uint32,
        "FLOAT32" => T::Float32,
        "FLOAT64" => T::Float64,
        "Enum" => T::Enum,
        "Dbpos" | "Tcmd" => T::CodedEnum,
        "Quality" => T::Quality,
        "Timestamp" | "EntryTime" => T::Timestamp,
        "Check" | "TrgOps" | "OptFlds" | "SvOptFlds" => T::BitString,
        "Octet64" | "Octet6" | "Octet8" | "Octet16" | "EntryID" => T::OctetString,
        "Unicode255" => T::UnicodeString,
        "Struct" => T::Struct,
        other => {
            if other.starts_with("VisString") || other == "ObjRef" || other == "Currency" {
                T::VisibleString
            } else if other.starts_with("Octet") {
                T::OctetString
            } else {
                T::VisibleString
            }
        }
    }
}

/// Returns the initial value for a basic type (Go `zeroValue`).
pub fn zero_value(t: T) -> Value {
    match t {
        T::Boolean => Value::Bool(false),
        // Dbpos ordinal 0 is the intermediate state.
        T::Int8 | T::Int16 | T::Int32 | T::Enum | T::CodedEnum => Value::Int(0),
        T::Int64 | T::Int128 => Value::Int(0),
        T::Uint8 | T::Uint16 | T::Uint32 => Value::Uint(0),
        T::Float32 => Value::Float32(0.0),
        T::Float64 => Value::Float64(0.0),
        T::Quality => Value::Quality(Quality::good()),
        T::Timestamp => Value::Timestamp(Timestamp::now()),
        T::BitString => Value::OctetString(vec![0]),
        T::OctetString => Value::OctetString(Vec::new()),
        _ => Value::VisibleString(String::new()),
    }
}

impl DataTypeTemplates {
    /// Returns the `LNodeType` with the given identifier.
    pub fn find_lnode_type(&self, id: &str) -> Option<&LNodeType> {
        self.lnode_types.iter().find(|t| t.id == id)
    }

    /// Returns the `DOType` with the given identifier.
    pub fn find_do_type(&self, id: &str) -> Option<&DoType> {
        self.do_types.iter().find(|t| t.id == id)
    }

    /// Returns the `DAType` with the given identifier.
    pub fn find_da_type(&self, id: &str) -> Option<&DaType> {
        self.da_types.iter().find(|t| t.id == id)
    }

    /// Returns the `EnumType` with the given identifier.
    pub fn find_enum_type(&self, id: &str) -> Option<&EnumType> {
        self.enum_types.iter().find(|t| t.id == id)
    }
}

impl Scl {
    /// Returns the `LNodeType` with the given identifier (Go `findLNodeType`).
    pub fn find_lnode_type(&self, id: &str) -> Option<&LNodeType> {
        self.data_type_templates.find_lnode_type(id)
    }

    /// Returns the `DOType` with the given identifier (Go `findDOType`).
    pub fn find_do_type(&self, id: &str) -> Option<&DoType> {
        self.data_type_templates.find_do_type(id)
    }

    /// Returns the `DAType` with the given identifier (Go `findDAType`).
    pub fn find_da_type(&self, id: &str) -> Option<&DaType> {
        self.data_type_templates.find_da_type(id)
    }

    /// Returns the `EnumType` with the given identifier (Go `findEnumType`).
    pub fn find_enum_type(&self, id: &str) -> Option<&EnumType> {
        self.data_type_templates.find_enum_type(id)
    }

    /// Resolves an enumeration literal (e.g. `sbo-with-enhanced-security`) of
    /// `EnumType` `id` to its ordinal (Go `EnumOrd`).
    ///
    /// Numeric literals are accepted as-is.
    pub fn enum_ord(&self, id: &str, text: &str) -> Option<i64> {
        let text = text.trim();
        if let Ok(n) = text.parse::<i64>() {
            return Some(n);
        }
        self.find_enum_type(id)?
            .vals
            .iter()
            .find(|v| v.text.trim() == text)
            .map(|v| v.ord)
    }

    /// Resolves an ordinal of `EnumType` `id` to its literal (Go `EnumText`).
    pub fn enum_text(&self, id: &str, ord: i64) -> Option<String> {
        self.find_enum_type(id)?
            .vals
            .iter()
            .find(|v| v.ord == ord)
            .map(|v| v.text.trim().to_string())
    }
}

/// Instantiates data objects from `DataTypeTemplates`.
///
/// The Go builder kept `enumOf map[*model.DataAttribute]string`, keyed by
/// attribute pointer. Here the enumeration type of an attribute is keyed by its
/// dotted path inside the data object, which is stable, needs no pointer
/// identity, and is the same key the DOI/SDI/DAI walk already has in hand.
#[derive(Debug, Default)]
pub struct TemplateBuilder<'a> {
    scl: Option<&'a Scl>,
    /// Attribute path inside the current DO → `EnumType` identifier.
    enum_of: HashMap<String, String>,
    /// Set when a referenced type was not found.
    missing: bool,
}

impl<'a> TemplateBuilder<'a> {
    /// Builds a template builder over a document.
    pub fn new(scl: &'a Scl) -> Self {
        Self {
            scl: Some(scl),
            enum_of: HashMap::new(),
            missing: false,
        }
    }

    fn scl(&self) -> &'a Scl {
        self.scl.expect("TemplateBuilder was built with a document")
    }

    /// Reports whether the last instantiation hit a missing type.
    pub fn missing(&self) -> bool {
        self.missing
    }

    /// Converts an SCL literal to a value of basic type `t`; `enum_id`
    /// resolves enumeration literals (Go `coerceValue`).
    pub fn coerce_value(&self, t: T, enum_id: Option<&str>, val: &str) -> Option<Value> {
        let val = val.trim();
        match t {
            T::Enum | T::CodedEnum => {
                if let Some(n) = self.scl().enum_ord(enum_id.unwrap_or(""), val) {
                    return Some(Value::Int(n));
                }
                // Dbpos literals.
                match val {
                    "intermediate" => Some(Value::Int(0)),
                    "off" => Some(Value::Int(1)),
                    "on" => Some(Value::Int(2)),
                    "bad" => Some(Value::Int(3)),
                    _ => None,
                }
            }
            T::Boolean => Some(Value::Bool(val == "true" || val == "1")),
            T::Int8 | T::Int16 | T::Int32 => val.parse::<i32>().ok().map(|n| Value::Int(n as i64)),
            T::Int64 | T::Int128 => val.parse::<i64>().ok().map(Value::Int),
            T::Uint8 | T::Uint16 | T::Uint32 => {
                val.parse::<u32>().ok().map(|n| Value::Uint(n as u64))
            }
            T::Float32 => val.parse::<f32>().ok().map(Value::Float32),
            T::Float64 => val.parse::<f64>().ok().map(Value::Float64),
            T::VisibleString | T::UnicodeString => Some(Value::VisibleString(val.to_string())),
            _ => None,
        }
    }

    /// Writes a literal into an attribute, ignoring values that do not parse
    /// (Go `setLiteral`).
    fn set_literal(&self, attr: &AttrRef, path: &str, val: &str) {
        let enum_id = self.enum_of.get(path).map(|s| s.as_str());
        if let Some(v) = self.coerce_value(attr.ty, enum_id, val) {
            let _ = attr.set(v);
        }
    }

    /// Builds a data object (or sub data object) from a `DOType`
    /// (Go `instDO`).
    pub fn inst_do(&mut self, name: &str, type_id: &str, depth: usize) -> DataObject {
        let Some(dot) = self.scl().find_do_type(type_id) else {
            self.missing = true;
            return DataObject::new(name, "");
        };
        if depth > MAX_TEMPLATE_DEPTH {
            self.missing = true;
            return DataObject::new(name, "");
        }
        // Clone the pieces needed so `self` can be borrowed mutably below.
        let cdc = dot.cdc.clone();
        let sdos = dot.sdos.clone();
        let das = dot.das.clone();

        let mut attributes: Vec<AttrRef> = Vec::with_capacity(sdos.len() + das.len());
        for sdo in &sdos {
            let sub = self.inst_do(&sdo.name, &sdo.ty, depth + 1);
            // A sub data object carries no FC of its own, so `has_fc` descends
            // into its children, as in Go.
            attributes.push(DataAttribute::structure(&sdo.name, (), sub.attributes));
        }
        for da in &das {
            let fc = if da.fc.is_empty() {
                None
            } else {
                Some(FunctionalConstraint::parse(&da.fc))
            };
            let attr = self.inst_da(&da.name, &da.name, fc, &da.b_type, &da.ty, depth + 1);
            if let Some(v) = da.vals.first() {
                self.set_literal(&attr, &da.name, &v.value);
            }
            attributes.push(attr);
        }
        DataObject::with_attributes(name, cdc, attributes)
    }

    /// Builds a data attribute, possibly structured, from a DA/BDA template
    /// (Go `instDA`).
    ///
    /// `path` is the dotted path of the attribute inside its data object, used
    /// to remember which `EnumType` it belongs to.
    fn inst_da(
        &mut self,
        name: &str,
        path: &str,
        fc: Option<FunctionalConstraint>,
        b_type: &str,
        type_id: &str,
        depth: usize,
    ) -> AttrRef {
        let t = basic_type_of(b_type);
        if t != T::Struct {
            if t == T::Enum && !type_id.is_empty() {
                self.enum_of.insert(path.to_string(), type_id.to_string());
            }
            return DataAttribute::leaf(name, t, fc, zero_value(t));
        }
        let bdas = match self.scl().find_da_type(type_id) {
            Some(dat) if depth <= MAX_TEMPLATE_DEPTH => dat.bdas.clone(),
            _ => {
                self.missing = true;
                return DataAttribute::structure(name, fc, Vec::new());
            }
        };
        let mut children = Vec::with_capacity(bdas.len());
        for bda in &bdas {
            let child_path = format!("{path}.{}", bda.name);
            let child = self.inst_da(
                &bda.name,
                &child_path,
                fc.clone(),
                &bda.b_type,
                &bda.ty,
                depth + 1,
            );
            if let Some(v) = bda.vals.first() {
                self.set_literal(&child, &child_path, &v.value);
            }
            children.push(child);
        }
        DataAttribute::structure(name, fc, children)
    }

    /// Writes DOI/SDI/DAI instance values with enumeration awareness
    /// (Go `templateBuilder.applyDOI`).
    pub fn apply_doi(&self, obj: &DataObject, doi: &Doi) {
        for dai in &doi.dais {
            if dai.val.is_empty() {
                continue;
            }
            if let Some(attr) = obj.attr(&dai.name) {
                self.set_literal(&attr, &dai.name, &dai.val);
            }
        }
        for sdi in &doi.sdis {
            if let Some(attr) = obj.attr(&sdi.name) {
                self.apply_sdi(&attr, &sdi.name, sdi);
            }
        }
    }

    fn apply_sdi(&self, attr: &AttrRef, path: &str, sdi: &Sdi) {
        for dai in &sdi.dais {
            if dai.val.is_empty() {
                continue;
            }
            if let Some(child) = attr.child(&dai.name) {
                self.set_literal(&child, &format!("{path}.{}", dai.name), &dai.val);
            }
        }
        for sub in &sdi.sdis {
            if let Some(child) = attr.child(&sub.name) {
                self.apply_sdi(&child, &format!("{path}.{}", sub.name), sub);
            }
        }
    }
}

impl Scl {
    /// Instantiates every data object of the LN's `LNodeType`
    /// (Go `buildLNFromTemplate`).
    ///
    /// Returns `None` when the type is not available, so callers fall back to
    /// CDC guessing.
    pub fn build_ln_from_template(
        &self,
        ln: &Ln,
        builder: &mut TemplateBuilder<'_>,
    ) -> Option<LogicalNode> {
        let lnt = self.find_lnode_type(&ln.ln_type)?;
        if lnt.dos.is_empty() {
            return None;
        }
        let dos = lnt.dos.clone();
        let mut mln = LogicalNode::new(ln.name(), &ln.ln_class);
        for d in &dos {
            builder.missing = false;
            builder.enum_of.clear();
            let obj = builder.inst_do(&d.name, &d.ty, 0);
            if builder.missing {
                // Incomplete templates: fall back to the CDC layout for this DO.
                let cdc = self
                    .find_do_type(&d.ty)
                    .map(|t| t.cdc.clone())
                    .unwrap_or_default();
                let obj = crate::build::build_do_from_cdc(&d.name, &cdc);
                for doi in &ln.dois {
                    if doi.name == d.name {
                        crate::build::apply_doi(&obj, doi);
                    }
                }
                mln.push_do(obj);
            } else {
                for doi in &ln.dois {
                    if doi.name == d.name {
                        builder.apply_doi(&obj, doi);
                    }
                }
                mln.push_do(obj);
            }
        }
        Some(mln)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::testdata;

    #[test]
    fn basic_types() {
        assert_eq!(basic_type_of("BOOLEAN"), T::Boolean);
        assert_eq!(basic_type_of("INT32U"), T::Uint32);
        assert_eq!(basic_type_of("Dbpos"), T::CodedEnum);
        assert_eq!(basic_type_of("Quality"), T::Quality);
        assert_eq!(basic_type_of("Timestamp"), T::Timestamp);
        assert_eq!(basic_type_of("VisString255"), T::VisibleString);
        assert_eq!(basic_type_of("Octet999"), T::OctetString);
        assert_eq!(basic_type_of("Struct"), T::Struct);
        // Anything unrecognised falls back to a visible string, as in Go.
        assert_eq!(basic_type_of("SomethingNew"), T::VisibleString);
    }

    #[test]
    fn zero_values_match_declared_types() {
        for t in [
            T::Boolean,
            T::Int32,
            T::Uint32,
            T::Float32,
            T::Float64,
            T::Quality,
            T::Timestamp,
            T::OctetString,
            T::VisibleString,
        ] {
            let v = zero_value(t);
            assert!(v.fits(t), "zero value {v:?} must fit {t}");
        }
    }

    #[test]
    fn enum_resolution() {
        let s = Scl::parse_file(testdata("bay_controller.icd")).expect("parse");
        // Numeric literals pass through even for an unknown type id.
        assert_eq!(s.enum_ord("nope", "4"), Some(4));
        // A real enumeration resolves both ways.
        if let Some(et) = s.data_type_templates.enum_types.first() {
            if let Some(v) = et.vals.first() {
                let text = v.text.trim().to_string();
                assert_eq!(s.enum_ord(&et.id, &text), Some(v.ord));
                assert_eq!(s.enum_text(&et.id, v.ord).as_deref(), Some(text.as_str()));
            }
        }
        assert!(s.enum_ord("nope", "not-a-literal").is_none());
    }

    #[test]
    fn coerce_literals() {
        let s = Scl::default();
        let b = TemplateBuilder::new(&s);
        assert_eq!(
            b.coerce_value(T::Boolean, None, "true"),
            Some(Value::Bool(true))
        );
        assert_eq!(
            b.coerce_value(T::Boolean, None, "1"),
            Some(Value::Bool(true))
        );
        assert_eq!(
            b.coerce_value(T::Boolean, None, "0"),
            Some(Value::Bool(false))
        );
        assert_eq!(b.coerce_value(T::Int32, None, "-7"), Some(Value::Int(-7)));
        assert_eq!(b.coerce_value(T::Uint32, None, "7"), Some(Value::Uint(7)));
        assert_eq!(
            b.coerce_value(T::Float32, None, "230.5"),
            Some(Value::Float32(230.5))
        );
        assert_eq!(
            b.coerce_value(T::VisibleString, None, " text "),
            Some(Value::VisibleString("text".into()))
        );
        // Dbpos literals are understood without an EnumType.
        assert_eq!(
            b.coerce_value(T::CodedEnum, None, "on"),
            Some(Value::Int(2))
        );
        assert_eq!(
            b.coerce_value(T::CodedEnum, None, "bad"),
            Some(Value::Int(3))
        );
        assert!(b.coerce_value(T::Int32, None, "not a number").is_none());
    }

    #[test]
    fn instantiates_a_data_object_from_templates() {
        let s = Scl::parse_file(testdata("bay_controller.icd")).expect("parse");
        // Find any LNodeType with data objects and instantiate its first DO.
        let lnt = s
            .data_type_templates
            .lnode_types
            .iter()
            .find(|t| !t.dos.is_empty())
            .expect("the ICD declares LNodeTypes");
        let d = &lnt.dos[0];
        let mut b = TemplateBuilder::new(&s);
        let obj = b.inst_do(&d.name, &d.ty, 0);
        assert_eq!(obj.name, d.name);
        assert!(
            !obj.attributes.is_empty(),
            "a templated DO should have attributes"
        );
    }

    #[test]
    fn recursion_is_bounded() {
        // A DOType whose SDO points back at itself must not recurse for ever.
        let xml = r#"<SCL>
          <DataTypeTemplates>
            <DOType id="LOOP" cdc="SPS">
              <SDO name="self" type="LOOP"/>
            </DOType>
          </DataTypeTemplates>
        </SCL>"#;
        let s = Scl::parse(xml).expect("parse");
        let mut b = TemplateBuilder::new(&s);
        let obj = b.inst_do("Root", "LOOP", 0);
        // It terminates, and the depth guard marks the type incomplete.
        assert_eq!(obj.name, "Root");
        assert!(b.missing(), "the depth guard should report a missing type");
    }

    #[test]
    fn missing_type_is_reported() {
        let s = Scl::default();
        let mut b = TemplateBuilder::new(&s);
        let obj = b.inst_do("X", "NoSuchType", 0);
        assert!(b.missing());
        assert!(obj.attributes.is_empty());
    }
}
