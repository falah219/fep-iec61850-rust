//! MMS Data values decoded together with their wire type.
//!
//! Ported from `pkg/mms/typed.go`. Reading an unknown third-party device
//! yields values whose meaning depends on the encoding — a byte string may be
//! a bit-string quality or an octet-string — so testing tools should use the
//! typed form.
//!
//! The Go `TypedData` was one struct with a `Kind` string plus `Value`, `Bits`
//! and `Children` fields, of which at most one was ever populated. Here it is
//! an enum, so the wire type and its payload cannot disagree.

use iec61850_ber as ber;
use iec61850_data as data;
use iec61850_model::{BitString, Timestamp, Value};

use crate::errors::data_access_error;
use crate::Result;

/// Builds a [`BitString`] of `n` bits from `v`, where bit `i` of the IEC 61850
/// bit string is `(v >> i) & 1` — bit 0 is the first, most significant bit on
/// the wire (Go `NewBitString`).
pub fn new_bit_string(v: u32, n: usize) -> BitString {
    BitString::new((0..n).map(|i| v & (1 << i) != 0).collect::<Vec<bool>>())
}

/// Encodes an MMS bit-string Data value from a slice of bools
/// (Go `bitStringField`).
pub fn bit_string_field(bits: &[bool]) -> Vec<u8> {
    BitString::new(bits.to_vec()).to_content_octets()
}

/// Returns the significant bits of an MMS bit-string value
/// (Go `decodeBitString`).
pub fn decode_bit_string(raw: &[u8]) -> Vec<bool> {
    if raw.is_empty() {
        return Vec::new();
    }
    BitString::from_content_octets(raw).bits
}

/// An MMS Data value with its wire type.
#[derive(Debug, Clone, PartialEq)]
pub enum TypedData {
    /// `boolean`.
    Boolean(bool),
    /// `integer`.
    Integer(i64),
    /// `unsigned`.
    Unsigned(u64),
    /// `floating-point`, single precision.
    Float32(f32),
    /// `floating-point`, double precision.
    Float64(f64),
    /// `bit-string`, with both the raw content octets and the decoded bits.
    BitString {
        /// The content octets, leading unused-bit count included.
        raw: Vec<u8>,
        /// The significant bits.
        bits: Vec<bool>,
    },
    /// `octet-string`.
    OctetString(Vec<u8>),
    /// `visible-string`.
    VisibleString(String),
    /// `mMSString`.
    MmsString(String),
    /// `utc-time`.
    UtcTime(Timestamp),
    /// `binary-time`.
    BinaryTime(Timestamp),
    /// `bcd`.
    Bcd(i64),
    /// `structure`.
    Structure(Vec<TypedData>),
    /// `array`.
    Array(Vec<TypedData>),
    /// An unrecognised tag, with its raw content.
    Unknown(Vec<u8>),
}

impl TypedData {
    /// Returns the kind name the Go implementation exposed, for log and UI
    /// compatibility.
    pub fn kind(&self) -> &'static str {
        match self {
            TypedData::Boolean(_) => "boolean",
            TypedData::Integer(_) => "integer",
            TypedData::Unsigned(_) => "unsigned",
            TypedData::Float32(_) | TypedData::Float64(_) => "float",
            TypedData::BitString { .. } => "bit-string",
            TypedData::OctetString(_) => "octet-string",
            TypedData::VisibleString(_) => "visible-string",
            TypedData::MmsString(_) => "mms-string",
            TypedData::UtcTime(_) => "utc-time",
            TypedData::BinaryTime(_) => "binary-time",
            TypedData::Bcd(_) => "bcd",
            TypedData::Structure(_) => "structure",
            TypedData::Array(_) => "array",
            TypedData::Unknown(_) => "unknown",
        }
    }

    /// The members of a structure or array.
    pub fn children(&self) -> &[TypedData] {
        match self {
            TypedData::Structure(c) | TypedData::Array(c) => c,
            _ => &[],
        }
    }

    /// The significant bits of a bit-string.
    pub fn bits(&self) -> &[bool] {
        match self {
            TypedData::BitString { bits, .. } => bits,
            _ => &[],
        }
    }

    /// Decodes one MMS Data TLV, keeping its wire type (Go `DecodeTyped`).
    pub fn decode(tag: u8, val: &[u8]) -> Result<Self> {
        use data::tag as t;
        Ok(match tag {
            t::STRUCTURE | t::ARRAY => {
                let mut children = Vec::new();
                let mut r = ber::Reader::new(val);
                while r.remaining() > 0 {
                    let (ct, cv) = r.read_tlv()?;
                    children.push(Self::decode(ct, cv)?);
                }
                if tag == t::ARRAY {
                    TypedData::Array(children)
                } else {
                    TypedData::Structure(children)
                }
            }
            t::BIT_STRING => TypedData::BitString {
                raw: val.to_vec(),
                bits: decode_bit_string(val),
            },
            t::BOOLEAN => TypedData::Boolean(!val.is_empty() && val[0] != 0),
            t::INTEGER => TypedData::Integer(ber::decode_int(val)),
            t::UNSIGNED => TypedData::Unsigned(ber::decode_uint(val)),
            t::FLOATING_POINT => {
                if val.len() == 9 {
                    TypedData::Float64(ber::decode_f64(val))
                } else {
                    TypedData::Float32(ber::decode_f32(val))
                }
            }
            t::OCTET_STRING => TypedData::OctetString(val.to_vec()),
            t::VISIBLE_STRING => {
                TypedData::VisibleString(String::from_utf8_lossy(val).into_owned())
            }
            t::MMS_STRING => TypedData::MmsString(String::from_utf8_lossy(val).into_owned()),
            t::UTC_TIME => TypedData::UtcTime(data::decode_utc_time(val)),
            t::BINARY_TIME => TypedData::BinaryTime(data::decode_binary_time(val)),
            t::BCD => TypedData::Bcd(ber::decode_int(val)),
            _ => TypedData::Unknown(val.to_vec()),
        })
    }

    /// Converts back to the untyped [`Value`] form (Go `Plain`).
    pub fn plain(&self) -> Value {
        match self {
            TypedData::Boolean(b) => Value::Bool(*b),
            TypedData::Integer(n) | TypedData::Bcd(n) => Value::Int(*n),
            TypedData::Unsigned(n) => Value::Uint(*n),
            TypedData::Float32(f) => Value::Float32(*f),
            TypedData::Float64(f) => Value::Float64(*f),
            TypedData::BitString { raw, .. } => Value::RawBitString(raw.clone()),
            TypedData::OctetString(b) | TypedData::Unknown(b) => Value::OctetString(b.clone()),
            TypedData::VisibleString(s) | TypedData::MmsString(s) => {
                Value::VisibleString(s.clone())
            }
            TypedData::UtcTime(t) | TypedData::BinaryTime(t) => Value::Timestamp(*t),
            TypedData::Structure(c) => Value::Structure(c.iter().map(|x| x.plain()).collect()),
            TypedData::Array(c) => Value::Array(c.iter().map(|x| x.plain()).collect()),
        }
    }

    /// The value as a signed integer, where that is meaningful
    /// (Go `toInt64`).
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            TypedData::Integer(n) | TypedData::Bcd(n) => Some(*n),
            TypedData::Unsigned(n) => i64::try_from(*n).ok(),
            TypedData::Boolean(b) => Some(*b as i64),
            TypedData::Float32(f) => Some(*f as i64),
            TypedData::Float64(f) => Some(*f as i64),
            _ => None,
        }
    }

    /// The value as a string, where that is meaningful.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            TypedData::VisibleString(s) | TypedData::MmsString(s) => Some(s),
            _ => None,
        }
    }

    /// The value as a byte string, where that is meaningful.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            TypedData::OctetString(b) | TypedData::Unknown(b) => Some(b),
            TypedData::BitString { raw, .. } => Some(raw),
            _ => None,
        }
    }

    /// The value as a timestamp, where that is meaningful.
    pub fn as_timestamp(&self) -> Option<Timestamp> {
        match self {
            TypedData::UtcTime(t) | TypedData::BinaryTime(t) => Some(*t),
            _ => None,
        }
    }
}

impl std::fmt::Display for TypedData {
    /// Renders the value compactly for logs and UIs (Go `String`).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TypedData::Structure(c) | TypedData::Array(c) => {
                f.write_str("{")?;
                for (i, child) in c.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{child}")?;
                }
                f.write_str("}")
            }
            TypedData::BitString { bits, .. } => {
                write!(f, "{}", BitString::new(bits.clone()))
            }
            TypedData::OctetString(b) | TypedData::Unknown(b) => {
                for byte in b {
                    write!(f, "{byte:02X}")?;
                }
                Ok(())
            }
            TypedData::UtcTime(t) | TypedData::BinaryTime(t) => {
                write!(f, "{}", t.time.format("%Y-%m-%d %H:%M:%S%.3f%:z"))
            }
            TypedData::Boolean(b) => write!(f, "{b}"),
            TypedData::Integer(n) | TypedData::Bcd(n) => write!(f, "{n}"),
            TypedData::Unsigned(n) => write!(f, "{n}"),
            TypedData::Float32(x) => write!(f, "{x}"),
            TypedData::Float64(x) => write!(f, "{x}"),
            TypedData::VisibleString(s) | TypedData::MmsString(s) => f.write_str(s),
        }
    }
}

/// One element of a typed read response.
#[derive(Debug, Clone, PartialEq)]
pub enum TypedResult {
    /// The read succeeded.
    Success(TypedData),
    /// The read failed with a `DataAccessError` code.
    Failure(i32),
}

impl TypedResult {
    /// The decoded value of a successful result.
    pub fn data(&self) -> Option<&TypedData> {
        match self {
            TypedResult::Success(d) => Some(d),
            TypedResult::Failure(_) => None,
        }
    }

    /// The error code of a failed result.
    pub fn error(&self) -> Option<i32> {
        match self {
            TypedResult::Failure(c) => Some(*c),
            TypedResult::Success(_) => None,
        }
    }

    /// Reports whether the result is a failure.
    pub fn is_failure(&self) -> bool {
        matches!(self, TypedResult::Failure(_))
    }

    /// The `DataAccessError` name for a failed result (Go `ErrorText`).
    pub fn error_text(&self) -> String {
        match self {
            TypedResult::Failure(c) => data_access_error::name(*c).to_string(),
            TypedResult::Success(_) => String::new(),
        }
    }
}

/// Parses a read response keeping the wire types
/// (Go `parseReadResponseTyped`).
pub fn parse_read_response_typed(service: &[u8]) -> Result<Vec<TypedResult>> {
    let mut r = ber::Reader::new(service);
    let mut results = Vec::new();
    while r.remaining() > 0 {
        let (tag, v) = r.read_tlv()?;
        if tag != 0xA1 {
            continue;
        }
        let mut lr = ber::Reader::new(v);
        while lr.remaining() > 0 {
            let (at, av) = lr.read_tlv()?;
            if at == 0x80 {
                results.push(TypedResult::Failure(ber::decode_int(av) as i32));
                continue;
            }
            results.push(TypedResult::Success(TypedData::decode(at, av)?));
        }
    }
    Ok(results)
}

/// Maps a `DataAccessError` code to its ISO 9506 name
/// (Go `DataAccessErrorText`).
pub fn data_access_error_text(code: i32) -> String {
    data_access_error::name(code).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdu::{self, AccessResult};

    #[test]
    fn new_bit_string_bit_order() {
        let bs = new_bit_string(0b101, 3);
        assert_eq!(bs.bits, vec![true, false, true]);
        assert_eq!(bs.to_uint(), 0b101);
        assert_eq!(new_bit_string(0, 4).bits, vec![false; 4]);
    }

    #[test]
    fn bit_string_field_round_trip() {
        for n in [1usize, 2, 7, 8, 9, 13] {
            let bits: Vec<bool> = (0..n).map(|i| i % 2 == 0).collect();
            let field = bit_string_field(&bits);
            assert_eq!(decode_bit_string(&field), bits, "{n} bits");
        }
        assert!(decode_bit_string(&[]).is_empty());
    }

    #[test]
    fn decode_keeps_the_wire_type() {
        use iec61850_data::tag as t;
        assert_eq!(
            TypedData::decode(t::BOOLEAN, &[1]).unwrap(),
            TypedData::Boolean(true)
        );
        assert_eq!(
            TypedData::decode(t::INTEGER, &ber::encode_int(-5)).unwrap(),
            TypedData::Integer(-5)
        );
        assert_eq!(
            TypedData::decode(t::UNSIGNED, &ber::encode_uint(5)).unwrap(),
            TypedData::Unsigned(5)
        );
        assert_eq!(
            TypedData::decode(t::FLOATING_POINT, &ber::encode_f32(1.5)).unwrap(),
            TypedData::Float32(1.5)
        );
        assert_eq!(
            TypedData::decode(t::FLOATING_POINT, &ber::encode_f64(1.5)).unwrap(),
            TypedData::Float64(1.5)
        );
        assert_eq!(
            TypedData::decode(t::VISIBLE_STRING, b"x").unwrap(),
            TypedData::VisibleString("x".into())
        );
        assert_eq!(
            TypedData::decode(t::MMS_STRING, b"x").unwrap().kind(),
            "mms-string"
        );
        assert_eq!(
            TypedData::decode(t::OCTET_STRING, &[1, 2]).unwrap(),
            TypedData::OctetString(vec![1, 2])
        );
        assert_eq!(
            TypedData::decode(t::BCD, &ber::encode_int(7))
                .unwrap()
                .kind(),
            "bcd"
        );
        assert_eq!(
            TypedData::decode(0x9F, &[9]).unwrap(),
            TypedData::Unknown(vec![9])
        );
    }

    #[test]
    fn bit_string_carries_raw_and_bits() {
        // Dbpos "on" is 2 bits: 10, encoded as {6 unused, 0x80}.
        let field = bit_string_field(&[true, false]);
        let td = TypedData::decode(iec61850_data::tag::BIT_STRING, &field).unwrap();
        assert_eq!(td.kind(), "bit-string");
        assert_eq!(td.bits(), &[true, false]);
        assert_eq!(td.as_bytes(), Some(&field[..]));
        assert_eq!(td.to_string(), "10");
    }

    #[test]
    fn structures_nest_and_render() {
        let mut inner = Vec::new();
        ber::tlv(&mut inner, iec61850_data::tag::BOOLEAN, &[1]);
        ber::tlv(&mut inner, iec61850_data::tag::VISIBLE_STRING, b"text");
        let td = TypedData::decode(iec61850_data::tag::STRUCTURE, &inner).unwrap();
        assert_eq!(td.kind(), "structure");
        assert_eq!(td.children().len(), 2);
        assert_eq!(td.to_string(), "{true, text}");
        assert_eq!(
            td.plain(),
            Value::Structure(vec![Value::Bool(true), Value::VisibleString("text".into())])
        );

        let arr = TypedData::decode(iec61850_data::tag::ARRAY, &inner).unwrap();
        assert_eq!(arr.kind(), "array");
        assert!(matches!(arr.plain(), Value::Array(_)));
    }

    #[test]
    fn accessors() {
        assert_eq!(TypedData::Integer(7).as_i64(), Some(7));
        assert_eq!(TypedData::Unsigned(7).as_i64(), Some(7));
        assert_eq!(TypedData::Boolean(true).as_i64(), Some(1));
        assert_eq!(TypedData::Float32(2.9).as_i64(), Some(2));
        assert_eq!(TypedData::VisibleString("x".into()).as_i64(), None);
        assert_eq!(TypedData::VisibleString("x".into()).as_str(), Some("x"));
        assert_eq!(
            TypedData::UtcTime(Timestamp::default()).as_timestamp(),
            Some(Timestamp::default())
        );
        assert!(TypedData::Boolean(true).children().is_empty());
        assert!(TypedData::Boolean(true).bits().is_empty());
    }

    #[test]
    fn typed_read_response_round_trip() {
        let results = vec![
            AccessResult::Success(Value::Float32(230.0)),
            AccessResult::Failure(10),
        ];
        let raw = pdu::build_read_response(1, &results);
        let env = pdu::Envelope::decode(&raw).unwrap();
        let typed = parse_read_response_typed(&env.service).unwrap();
        assert_eq!(typed.len(), 2);
        assert_eq!(typed[0].data(), Some(&TypedData::Float32(230.0)));
        assert!(typed[1].is_failure());
        assert_eq!(typed[1].error(), Some(10));
        assert_eq!(typed[1].error_text(), "object-non-existent");
        assert_eq!(typed[0].error_text(), "");
    }

    #[test]
    fn data_access_error_text_matches_the_table() {
        assert_eq!(data_access_error_text(3), "object-access-denied");
        assert_eq!(data_access_error_text(42), "unknown");
    }
}
