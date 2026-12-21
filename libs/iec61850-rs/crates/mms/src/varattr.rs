//! MMS `TypeDescription` (ISO 9506-2 §14.1), as returned by
//! GetVariableAccessAttributes.
//!
//! Ported from `pkg/mms/varattr.go`.

use iec61850_ber as ber;
use iec61850_model::{AttrRef, BasicType as T, FunctionalConstraint, Value};

use crate::{MmsError, Result};

/// Guards against deeply nested or cyclic type descriptions.
const MAX_TYPE_DEPTH: usize = 32;

/// The kind of an MMS type description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeKind {
    /// `boolean`.
    Boolean,
    /// `integer`.
    Integer,
    /// `unsigned`.
    Unsigned,
    /// `floating-point`.
    Float,
    /// `bit-string`.
    BitString,
    /// `octet-string`.
    OctetString,
    /// `visible-string`.
    VisibleString,
    /// `mMSString`.
    MmsString,
    /// `utc-time`.
    UtcTime,
    /// `binary-time`.
    BinaryTime,
    /// `bcd`.
    Bcd,
    /// `generalized-time`.
    GeneralizedTime,
    /// `objId`.
    ObjId,
    /// `structure`.
    Structure,
    /// `array`.
    Array,
    /// An unrecognised type.
    Unknown,
}

impl TypeKind {
    /// Returns the kind name the Go implementation exposed.
    pub fn as_str(self) -> &'static str {
        match self {
            TypeKind::Boolean => "boolean",
            TypeKind::Integer => "integer",
            TypeKind::Unsigned => "unsigned",
            TypeKind::Float => "float",
            TypeKind::BitString => "bit-string",
            TypeKind::OctetString => "octet-string",
            TypeKind::VisibleString => "visible-string",
            TypeKind::MmsString => "mms-string",
            TypeKind::UtcTime => "utc-time",
            TypeKind::BinaryTime => "binary-time",
            TypeKind::Bcd => "bcd",
            TypeKind::GeneralizedTime => "generalized-time",
            TypeKind::ObjId => "objId",
            TypeKind::Structure => "structure",
            TypeKind::Array => "array",
            TypeKind::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for TypeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An MMS type description: it names the components of a structured variable
/// and gives the wire type of each leaf.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeSpec {
    /// Component name, for structure members.
    pub name: String,
    /// The wire kind.
    pub kind: TypeKind,
    /// Bits for integer, unsigned and bit-string; octets or characters for
    /// strings, where a negative value means variable length; format width for
    /// floats.
    pub size: i32,
    /// Number of elements, for arrays.
    pub elements: u32,
    /// Members, for structures.
    pub components: Vec<TypeSpec>,
    /// Element type, for arrays.
    pub elem: Option<Box<TypeSpec>>,
}

impl Default for TypeSpec {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: TypeKind::Unknown,
            size: 0,
            elements: 0,
            components: Vec::new(),
            elem: None,
        }
    }
}

impl TypeSpec {
    /// Builds a leaf type description.
    pub fn leaf(kind: TypeKind, size: i32) -> Self {
        Self {
            kind,
            size,
            ..Default::default()
        }
    }

    /// Builds a structure type description.
    pub fn structure(components: Vec<TypeSpec>) -> Self {
        Self {
            kind: TypeKind::Structure,
            components,
            ..Default::default()
        }
    }

    /// Names the component, for use as a structure member.
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Returns the component with the given name.
    pub fn component(&self, name: &str) -> Option<&TypeSpec> {
        self.components.iter().find(|c| c.name == name)
    }

    /// Decodes an MMS `TypeDescription` (Go `decodeTypeSpec`).
    pub fn decode(tag: u8, v: &[u8]) -> Result<Self> {
        Self::decode_at(tag, v, 0)
    }

    fn decode_at(tag: u8, v: &[u8], depth: usize) -> Result<Self> {
        if depth > MAX_TYPE_DEPTH {
            return Err(MmsError::Protocol("type description too deep".into()));
        }
        let num = || ber::decode_int(v) as i32;
        Ok(match tag {
            // array [1]
            0xA1 => {
                let mut ts = TypeSpec {
                    kind: TypeKind::Array,
                    ..Default::default()
                };
                let mut r = ber::Reader::new(v);
                while r.remaining() > 0 {
                    let (t, val) = r.read_tlv()?;
                    match t {
                        0x81 => ts.elements = ber::decode_uint(val) as u32,
                        0xA2 => {
                            let mut er = ber::Reader::new(val);
                            let (et, ev) = er.read_tlv()?;
                            ts.elem = Some(Box::new(Self::decode_at(et, ev, depth + 1)?));
                        }
                        _ => {}
                    }
                }
                ts
            }
            // structure [2]
            0xA2 => {
                let mut ts = TypeSpec {
                    kind: TypeKind::Structure,
                    ..Default::default()
                };
                let mut r = ber::Reader::new(v);
                while r.remaining() > 0 {
                    let (t, val) = r.read_tlv()?;
                    if t != 0xA1 {
                        continue; // components [1]
                    }
                    let mut cr = ber::Reader::new(val);
                    while cr.remaining() > 0 {
                        let (_, comp) = cr.read_tlv()?; // SEQUENCE
                        let mut name = String::new();
                        let mut spec = TypeSpec::default();
                        let mut pr = ber::Reader::new(comp);
                        while pr.remaining() > 0 {
                            let (pt, pv) = pr.read_tlv()?;
                            match pt {
                                0x80 => name = String::from_utf8_lossy(pv).into_owned(),
                                0xA1 => {
                                    let mut sr = ber::Reader::new(pv);
                                    let (st, sv) = sr.read_tlv()?;
                                    spec = Self::decode_at(st, sv, depth + 1)?;
                                }
                                _ => {}
                            }
                        }
                        ts.components.push(spec.named(name));
                    }
                }
                ts
            }
            0x83 => TypeSpec::leaf(TypeKind::Boolean, 0),
            0x84 => TypeSpec::leaf(TypeKind::BitString, num()),
            0x85 => TypeSpec::leaf(TypeKind::Integer, num()),
            0x86 => TypeSpec::leaf(TypeKind::Unsigned, num()),
            0xA7 => {
                let mut ts = TypeSpec::leaf(TypeKind::Float, 0);
                let mut r = ber::Reader::new(v);
                if let Ok((_, fw)) = r.read_tlv() {
                    ts.size = ber::decode_uint(fw) as i32;
                }
                ts
            }
            0x89 => TypeSpec::leaf(TypeKind::OctetString, num()),
            0x8A => TypeSpec::leaf(TypeKind::VisibleString, num()),
            0x8B => TypeSpec::leaf(TypeKind::GeneralizedTime, 0),
            0x8C => TypeSpec::leaf(TypeKind::BinaryTime, 0),
            0x8D => TypeSpec::leaf(TypeKind::Bcd, num()),
            0x8F => TypeSpec::leaf(TypeKind::ObjId, 0),
            0x90 => TypeSpec::leaf(TypeKind::MmsString, num()),
            0x91 => TypeSpec::leaf(TypeKind::UtcTime, 0),
            _ => TypeSpec::leaf(TypeKind::Unknown, 0),
        })
    }

    /// Encodes an MMS `TypeDescription` (Go `encodeTypeSpec`).
    pub fn encode(&self) -> Vec<u8> {
        match self.kind {
            TypeKind::Structure => {
                let mut comps = Vec::new();
                for c in &self.components {
                    let mut e = Vec::new();
                    ber::tlv(&mut e, 0x80, c.name.as_bytes());
                    ber::tlv(&mut e, 0xA1, &c.encode());
                    ber::tlv(&mut comps, 0x30, &e);
                }
                ber::tlv_vec(0xA2, &ber::tlv_vec(0xA1, &comps))
            }
            TypeKind::Array => {
                let mut body = Vec::new();
                ber::tlv(&mut body, 0x81, &ber::encode_uint(self.elements as u64));
                if let Some(elem) = &self.elem {
                    ber::tlv(&mut body, 0xA2, &elem.encode());
                }
                ber::tlv_vec(0xA1, &body)
            }
            TypeKind::Boolean => ber::tlv_vec(0x83, &[]),
            TypeKind::BitString => ber::tlv_vec(0x84, &ber::encode_int(self.size as i64)),
            TypeKind::Integer => ber::tlv_vec(0x85, &ber::encode_uint(self.size as u64)),
            TypeKind::Unsigned => ber::tlv_vec(0x86, &ber::encode_uint(self.size as u64)),
            TypeKind::Float => {
                let exp = if self.size == 64 { 11u64 } else { 8 };
                let mut body = Vec::new();
                ber::tlv(&mut body, 0x02, &ber::encode_uint(self.size as u64));
                ber::tlv(&mut body, 0x02, &ber::encode_uint(exp));
                ber::tlv_vec(0xA7, &body)
            }
            TypeKind::OctetString => ber::tlv_vec(0x89, &ber::encode_int(self.size as i64)),
            TypeKind::VisibleString => ber::tlv_vec(0x8A, &ber::encode_int(self.size as i64)),
            TypeKind::MmsString => ber::tlv_vec(0x90, &ber::encode_int(self.size as i64)),
            TypeKind::BinaryTime => ber::tlv_vec(0x8C, &[0xFF]),
            TypeKind::UtcTime => ber::tlv_vec(0x91, &[]),
            // Anything else falls back to a variable-length visible string, as
            // the Go default branch did.
            _ => ber::tlv_vec(0x8A, &ber::encode_int(-255)),
        }
    }
}

/// Derives the type description of a model attribute as this server encodes
/// it, keeping only members with functional constraint `fc`
/// (Go `typeSpecOf`).
pub fn type_spec_of(attr: &AttrRef, fc: Option<&FunctionalConstraint>) -> TypeSpec {
    let mut ts = TypeSpec {
        name: attr.name.clone(),
        ..Default::default()
    };
    match attr.ty {
        T::Struct => {
            ts.kind = TypeKind::Structure;
            let inherit = match (fc, attr.fc.as_ref()) {
                (None, _) => true,
                (Some(want), Some(own)) => own == want,
                (Some(_), None) => false,
            };
            for c in &attr.children {
                if !inherit {
                    match fc {
                        Some(want) if !c.has_fc(want) => continue,
                        _ => {}
                    }
                }
                let sub = if inherit { None } else { fc };
                ts.components.push(type_spec_of(c, sub));
            }
        }
        T::Boolean => ts.kind = TypeKind::Boolean,
        T::Int8 | T::Enum => {
            ts.kind = TypeKind::Integer;
            ts.size = 8;
        }
        T::CodedEnum => {
            ts.kind = TypeKind::BitString;
            ts.size = 2;
        }
        T::Int16 => {
            ts.kind = TypeKind::Integer;
            ts.size = 16;
        }
        T::Int32 => {
            ts.kind = TypeKind::Integer;
            ts.size = 32;
        }
        T::Int64 | T::Int128 => {
            ts.kind = TypeKind::Integer;
            ts.size = 64;
        }
        T::Uint8 => {
            ts.kind = TypeKind::Unsigned;
            ts.size = 8;
        }
        T::Uint16 => {
            ts.kind = TypeKind::Unsigned;
            ts.size = 16;
        }
        T::Uint32 => {
            ts.kind = TypeKind::Unsigned;
            ts.size = 32;
        }
        T::Float32 => {
            ts.kind = TypeKind::Float;
            ts.size = 32;
        }
        T::Float64 => {
            ts.kind = TypeKind::Float;
            ts.size = 64;
        }
        T::Quality => {
            ts.kind = TypeKind::BitString;
            ts.size = 13;
        }
        T::Timestamp => ts.kind = TypeKind::UtcTime,
        T::BitString => {
            ts.kind = TypeKind::BitString;
            if let Some(b) = attr.get().as_bytes() {
                if !b.is_empty() {
                    ts.size = ((b.len() - 1) * 8) as i32 - b[0] as i32;
                }
            }
        }
        T::OctetString => {
            ts.kind = TypeKind::OctetString;
            ts.size = -64;
        }
        T::UnicodeString => {
            ts.kind = TypeKind::MmsString;
            ts.size = -255;
        }
        _ => {
            ts.kind = TypeKind::VisibleString;
            ts.size = -255;
        }
    }
    ts
}

/// Infers a type description from a value (Go `plainTypeSpec`).
pub fn plain_type_spec(v: &Value) -> TypeSpec {
    match v {
        Value::Bool(_) => TypeSpec::leaf(TypeKind::Boolean, 0),
        Value::Int(_) => TypeSpec::leaf(TypeKind::Integer, 32),
        Value::Uint(n) if *n <= u8::MAX as u64 => TypeSpec::leaf(TypeKind::Unsigned, 8),
        Value::Uint(_) => TypeSpec::leaf(TypeKind::Unsigned, 32),
        Value::Float32(_) => TypeSpec::leaf(TypeKind::Float, 32),
        Value::Float64(_) => TypeSpec::leaf(TypeKind::Float, 64),
        Value::VisibleString(_) => TypeSpec::leaf(TypeKind::VisibleString, -129),
        Value::OctetString(b) | Value::RawBitString(b) => {
            TypeSpec::leaf(TypeKind::OctetString, b.len() as i32)
        }
        Value::BitString(bs) => TypeSpec::leaf(TypeKind::BitString, bs.len() as i32),
        Value::Timestamp(_) => TypeSpec::leaf(TypeKind::UtcTime, 0),
        Value::Quality(_) => TypeSpec::leaf(TypeKind::BitString, 13),
        Value::Structure(members) | Value::Array(members) => {
            TypeSpec::structure(members.iter().map(plain_type_spec).collect())
        }
        Value::Null => TypeSpec::leaf(TypeKind::VisibleString, -255),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_model::{cdc, DataAttribute, FunctionalConstraint as FC};

    fn round_trip(ts: &TypeSpec) -> TypeSpec {
        let encoded = ts.encode();
        let mut r = ber::Reader::new(&encoded);
        let (tag, v) = r.read_tlv().unwrap();
        TypeSpec::decode(tag, v).unwrap()
    }

    #[test]
    fn leaf_types_round_trip() {
        for ts in [
            TypeSpec::leaf(TypeKind::Boolean, 0),
            TypeSpec::leaf(TypeKind::Integer, 32),
            TypeSpec::leaf(TypeKind::Unsigned, 16),
            TypeSpec::leaf(TypeKind::BitString, 13),
            TypeSpec::leaf(TypeKind::OctetString, -64),
            TypeSpec::leaf(TypeKind::VisibleString, -255),
            TypeSpec::leaf(TypeKind::MmsString, -255),
            TypeSpec::leaf(TypeKind::UtcTime, 0),
        ] {
            let got = round_trip(&ts);
            assert_eq!(got.kind, ts.kind, "kind of {}", ts.kind);
            assert_eq!(got.size, ts.size, "size of {}", ts.kind);
        }
    }

    #[test]
    fn float_round_trip_keeps_width() {
        for width in [32, 64] {
            let got = round_trip(&TypeSpec::leaf(TypeKind::Float, width));
            assert_eq!(got.kind, TypeKind::Float);
            assert_eq!(got.size, width);
        }
    }

    #[test]
    fn structure_round_trip() {
        let ts = TypeSpec::structure(vec![
            TypeSpec::leaf(TypeKind::Float, 32).named("f"),
            TypeSpec::leaf(TypeKind::BitString, 13).named("q"),
            TypeSpec::leaf(TypeKind::UtcTime, 0).named("t"),
        ]);
        let got = round_trip(&ts);
        assert_eq!(got.kind, TypeKind::Structure);
        assert_eq!(got.components.len(), 3);
        assert_eq!(got.components[0].name, "f");
        assert_eq!(
            got.component("q").map(|c| c.kind),
            Some(TypeKind::BitString)
        );
        assert_eq!(got.component("nope"), None);
    }

    #[test]
    fn array_round_trip() {
        let ts = TypeSpec {
            kind: TypeKind::Array,
            elements: 4,
            elem: Some(Box::new(TypeSpec::leaf(TypeKind::Integer, 32))),
            ..Default::default()
        };
        let got = round_trip(&ts);
        assert_eq!(got.kind, TypeKind::Array);
        assert_eq!(got.elements, 4);
        assert_eq!(got.elem.map(|e| e.kind), Some(TypeKind::Integer));
    }

    #[test]
    fn nested_structures_round_trip() {
        let ts = TypeSpec::structure(vec![TypeSpec::structure(vec![TypeSpec::leaf(
            TypeKind::Float,
            32,
        )
        .named("f")])
        .named("mag")]);
        let got = round_trip(&ts);
        assert_eq!(
            got.component("mag")
                .and_then(|m| m.component("f"))
                .map(|f| f.kind),
            Some(TypeKind::Float)
        );
    }

    #[test]
    fn model_attribute_type_specs() {
        let mv = cdc::mv("Hz", 50.0);
        let whole = mv.as_attribute();
        let ts = type_spec_of(&whole, Some(&FC::Measurand));
        assert_eq!(ts.kind, TypeKind::Structure);
        // mag (struct), q (bit-string 13), t (utc-time) all carry MX.
        assert_eq!(ts.components.len(), 3);
        assert_eq!(ts.component("q").map(|c| c.size), Some(13));
        assert_eq!(
            ts.component("mag")
                .and_then(|m| m.component("f"))
                .map(|f| f.kind),
            Some(TypeKind::Float)
        );

        // Filtering a DPC to ST drops ctlVal, which is CO.
        let dpc = cdc::dpc("Pos", 2);
        let ts = type_spec_of(&dpc.as_attribute(), Some(&FC::Status));
        assert_eq!(ts.components.len(), 3);
        assert!(ts.component("ctlVal").is_none());
        // stVal is a Dbpos coded enum: a 2-bit bit string.
        assert_eq!(
            ts.component("stVal").map(|c| (c.kind, c.size)),
            Some((TypeKind::BitString, 2))
        );
    }

    #[test]
    fn bit_string_size_comes_from_the_value() {
        let a = DataAttribute::leaf(
            "TrgOps",
            T::BitString,
            FC::Config,
            Value::OctetString(vec![2, 0xFC]), // 6 significant bits
        );
        assert_eq!(type_spec_of(&a, None).size, 6);
    }

    #[test]
    fn plain_type_specs() {
        assert_eq!(plain_type_spec(&Value::Bool(true)).kind, TypeKind::Boolean);
        assert_eq!(plain_type_spec(&Value::Int(1)).size, 32);
        assert_eq!(plain_type_spec(&Value::Uint(1)).size, 8);
        assert_eq!(plain_type_spec(&Value::Uint(1000)).size, 32);
        assert_eq!(
            plain_type_spec(&Value::VisibleString("x".into())).kind,
            TypeKind::VisibleString
        );
        assert_eq!(plain_type_spec(&Value::OctetString(vec![1, 2, 3])).size, 3);
        assert_eq!(
            plain_type_spec(&Value::Structure(vec![Value::Bool(true)]))
                .components
                .len(),
            1
        );
        assert_eq!(plain_type_spec(&Value::Null).kind, TypeKind::VisibleString);
    }

    #[test]
    fn deep_nesting_is_rejected() {
        // Build a structure nested past the depth limit.
        let mut encoded = TypeSpec::leaf(TypeKind::Boolean, 0).encode();
        for _ in 0..(MAX_TYPE_DEPTH + 2) {
            let mut e = Vec::new();
            ber::tlv(&mut e, 0x80, b"c");
            ber::tlv(&mut e, 0xA1, &encoded);
            let comps = ber::tlv_vec(0x30, &e);
            encoded = ber::tlv_vec(0xA2, &ber::tlv_vec(0xA1, &comps));
        }
        let mut r = ber::Reader::new(&encoded);
        let (tag, v) = r.read_tlv().unwrap();
        assert!(TypeSpec::decode(tag, v).is_err());
    }
}
