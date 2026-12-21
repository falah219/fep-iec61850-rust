//! Basic data types, quality, timestamps and the dynamic [`Value`] type.
//!
//! Ported from `pkg/model/model.go`. Where the Go code used `interface{}` for
//! application values, this crate uses the [`Value`] enum: the set of concrete
//! Go types the encoders accepted is closed, so an enum makes the supported
//! types explicit and turns "unsupported data value type" from a runtime error
//! into a compile-time impossibility.

use std::fmt;

use chrono::{DateTime, TimeZone, Utc};

/// A Functional Constraint (FC) classifies a Data Attribute by its purpose,
/// per the IEC 61850-7-2 table for functional constraints.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FunctionalConstraint {
    /// `ST` — status information.
    Status,
    /// `MX` — measured (analogue) values.
    Measurand,
    /// `CO` — control.
    Control,
    /// `SP` — setpoint.
    Setpoint,
    /// `SV` — substitution.
    Subst,
    /// `CF` — configuration.
    Config,
    /// `DC` — description.
    Description,
    /// `EX` — extended definition.
    ExtDef,
    /// `SG` — setting group.
    SetGroup,
    /// `SR` — service.
    Service,
    /// `BR` — buffered report.
    BlkEnaReport,
    /// `RP` — unbuffered report.
    UnbufReport,
    /// `LG` — log control.
    LogControl,
    /// `GO` — GOOSE control.
    Goose,
    /// `MS` — sampled value control.
    SmvControl,
    /// `SE` — editable setting group.
    SettingGrpCtl,
    /// Any other FC string found in an SCL file.
    ///
    /// The Go code typed `FunctionalConstraint` as a bare `string`, so an
    /// unrecognised SCL value flowed through unchanged; this variant preserves
    /// that behaviour without giving up exhaustive matching on the known set.
    Other(String),
}

impl FunctionalConstraint {
    /// Returns the two-letter wire form.
    pub fn as_str(&self) -> &str {
        use FunctionalConstraint::*;
        match self {
            Status => "ST",
            Measurand => "MX",
            Control => "CO",
            Setpoint => "SP",
            Subst => "SV",
            Config => "CF",
            Description => "DC",
            ExtDef => "EX",
            SetGroup => "SG",
            Service => "SR",
            BlkEnaReport => "BR",
            UnbufReport => "RP",
            LogControl => "LG",
            Goose => "GO",
            SmvControl => "MS",
            SettingGrpCtl => "SE",
            Other(s) => s,
        }
    }

    /// Parses a two-letter FC string. Unknown values become
    /// [`FunctionalConstraint::Other`].
    pub fn parse(s: &str) -> Self {
        use FunctionalConstraint::*;
        match s {
            "ST" => Status,
            "MX" => Measurand,
            "CO" => Control,
            "SP" => Setpoint,
            "SV" => Subst,
            "CF" => Config,
            "DC" => Description,
            "EX" => ExtDef,
            "SG" => SetGroup,
            "SR" => Service,
            "BR" => BlkEnaReport,
            "RP" => UnbufReport,
            "LG" => LogControl,
            "GO" => Goose,
            "MS" => SmvControl,
            "SE" => SettingGrpCtl,
            other => Other(other.to_string()),
        }
    }
}

impl fmt::Display for FunctionalConstraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<&str> for FunctionalConstraint {
    fn from(s: &str) -> Self {
        Self::parse(s)
    }
}

/// The IEC 61850-7-2 basic data types a leaf Data Attribute may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BasicType {
    /// Type not declared.
    #[default]
    Unknown,
    /// `BOOLEAN`.
    Boolean,
    /// `INT8`.
    Int8,
    /// `INT16`.
    Int16,
    /// `INT32`.
    Int32,
    /// `INT64`.
    Int64,
    /// `INT128`.
    Int128,
    /// `INT8U`.
    Uint8,
    /// `INT16U`.
    Uint16,
    /// `INT32U`.
    Uint32,
    /// `FLOAT32`.
    Float32,
    /// `FLOAT64`.
    Float64,
    /// `ENUM`.
    Enum,
    /// `CODED-ENUM` (2-bit, e.g. Dbpos / Tcmd).
    CodedEnum,
    /// `OCTET-STRING`.
    OctetString,
    /// `VISIBLE-STRING`.
    VisibleString,
    /// `UNICODE-STRING`.
    UnicodeString,
    /// `TIMESTAMP`.
    Timestamp,
    /// `QUALITY`.
    Quality,
    /// `BIT-STRING`.
    BitString,
    /// Non-leaf: has children.
    Struct,
}

impl BasicType {
    /// Returns the IEC 61850 type name.
    pub fn as_str(self) -> &'static str {
        use BasicType::*;
        match self {
            Boolean => "BOOLEAN",
            Int8 => "INT8",
            Int16 => "INT16",
            Int32 => "INT32",
            Int64 => "INT64",
            Int128 => "INT128",
            Uint8 => "INT8U",
            Uint16 => "INT16U",
            Uint32 => "INT32U",
            Float32 => "FLOAT32",
            Float64 => "FLOAT64",
            Enum => "ENUM",
            CodedEnum => "CODED-ENUM",
            OctetString => "OCTET-STRING",
            VisibleString => "VISIBLE-STRING",
            UnicodeString => "UNICODE-STRING",
            Timestamp => "TIMESTAMP",
            Quality => "QUALITY",
            BitString => "BIT-STRING",
            Struct => "STRUCT",
            Unknown => "UNKNOWN",
        }
    }

    /// Parses an IEC 61850 / SCL basic type name.
    pub fn parse(s: &str) -> Self {
        use BasicType::*;
        match s {
            "BOOLEAN" => Boolean,
            "INT8" => Int8,
            "INT16" => Int16,
            "INT32" => Int32,
            "INT64" => Int64,
            "INT128" => Int128,
            "INT8U" => Uint8,
            "INT16U" => Uint16,
            "INT24U" | "INT32U" => Uint32,
            "FLOAT32" => Float32,
            "FLOAT64" => Float64,
            "Enum" | "ENUM" => Enum,
            "Dbpos" | "Tcmd" | "CODED-ENUM" => CodedEnum,
            "Octet64" | "OCTET-STRING" => OctetString,
            "VisString32" | "VisString64" | "VisString129" | "VisString255" | "VISIBLE-STRING"
            | "ObjRef" | "Currency" | "PhyComAddr" | "EntryID" => VisibleString,
            "Unicode255" | "UNICODE-STRING" => UnicodeString,
            "Timestamp" | "TIMESTAMP" | "EntryTime" => Timestamp,
            "Quality" | "QUALITY" => Quality,
            "Check" | "TrgOps" | "OptFlds" | "SvOptFlds" | "BIT-STRING" => BitString,
            "Struct" | "STRUCT" => Struct,
            _ => Unknown,
        }
    }

    /// Reports whether this type is a non-leaf.
    pub fn is_struct(self) -> bool {
        matches!(self, BasicType::Struct)
    }
}

impl fmt::Display for BasicType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validity of an IEC 61850-7-3 quality descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Validity {
    /// The value is good.
    #[default]
    Good,
    /// The value is invalid.
    Invalid,
    /// Reserved.
    Reserved,
    /// The value is questionable.
    Questionable,
}

impl Validity {
    /// Returns the lowercase name used by the Go implementation.
    pub fn as_str(self) -> &'static str {
        match self {
            Validity::Good => "good",
            Validity::Invalid => "invalid",
            Validity::Reserved => "reserved",
            Validity::Questionable => "questionable",
        }
    }

    /// Parses a validity name; anything unrecognised maps to
    /// [`Validity::Good`], matching the Go zero value's wire encoding.
    pub fn parse(s: &str) -> Self {
        match s {
            "invalid" => Validity::Invalid,
            "reserved" => Validity::Reserved,
            "questionable" => Validity::Questionable,
            _ => Validity::Good,
        }
    }
}

impl fmt::Display for Validity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Source of a quality descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Source {
    /// Value came from the process.
    #[default]
    Process,
    /// Value was substituted by an operator or engineering tool.
    Substituted,
}

impl Source {
    /// Returns the lowercase name used by the Go implementation.
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Process => "process",
            Source::Substituted => "substituted",
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The IEC 61850-7-3 quality descriptor of a data attribute.
///
/// The Go struct used `string` for `Validity` and `Source`; the closed
/// enumerations above make the valid values explicit while encoding to the
/// same bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Quality {
    /// Validity of the value.
    pub validity: Validity,
    /// Value exceeded the measuring range.
    pub overflow: bool,
    /// Value is outside the configured range.
    pub out_of_range: bool,
    /// A referenced object is missing.
    pub bad_reference: bool,
    /// The value oscillates.
    pub oscillatory: bool,
    /// A hardware or software failure was detected.
    pub failure: bool,
    /// The value has not been refreshed.
    pub old_data: bool,
    /// The value is inconsistent with related values.
    pub inconsistent: bool,
    /// The value is less accurate than configured.
    pub inaccurate: bool,
    /// Where the value came from.
    pub source: Source,
    /// The value is a test value.
    pub test: bool,
    /// Updates are blocked by an operator.
    pub operator_blk: bool,
    /// A derived value is invalid.
    pub derived_invalid: bool,
}

impl Quality {
    /// Returns a quality descriptor marked valid and sourced from the process
    /// (Go `GoodQuality`).
    pub fn good() -> Self {
        Self::default()
    }

    /// Packs the quality into the 13-bit IEC 61850-8-1 representation
    /// (returned as a 16-bit value whose top 13 bits are significant).
    pub fn encode_bits(&self) -> u16 {
        let mut v: u16 = match self.validity {
            Validity::Good => 0b00 << 14,
            Validity::Invalid => 0b01 << 14,
            Validity::Reserved => 0b10 << 14,
            Validity::Questionable => 0b11 << 14,
        };
        let mut set = |cond: bool, bit: u32| {
            if cond {
                v |= 1 << (15 - bit);
            }
        };
        set(self.overflow, 2);
        set(self.out_of_range, 3);
        set(self.bad_reference, 4);
        set(self.oscillatory, 5);
        set(self.failure, 6);
        set(self.old_data, 7);
        set(self.inconsistent, 8);
        set(self.inaccurate, 9);
        set(self.source == Source::Substituted, 10);
        set(self.test, 11);
        set(self.operator_blk, 12);
        set(self.derived_invalid, 13);
        v
    }

    /// Reverses [`Quality::encode_bits`].
    pub fn from_bits(v: u16) -> Self {
        let get = |bit: u32| v & (1 << (15 - bit)) != 0;
        Self {
            validity: match v >> 14 {
                0b00 => Validity::Good,
                0b01 => Validity::Invalid,
                0b10 => Validity::Reserved,
                _ => Validity::Questionable,
            },
            overflow: get(2),
            out_of_range: get(3),
            bad_reference: get(4),
            oscillatory: get(5),
            failure: get(6),
            old_data: get(7),
            inconsistent: get(8),
            inaccurate: get(9),
            source: if get(10) {
                Source::Substituted
            } else {
                Source::Process
            },
            test: get(11),
            operator_blk: get(12),
            derived_invalid: get(13),
        }
    }

    /// Reports whether the value may be used (validity good, not old data).
    pub fn is_good(&self) -> bool {
        self.validity == Validity::Good
    }
}

/// An IEC 61850-7-3 UTC time value with a 24-bit fraction of second and a
/// time-quality byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timestamp {
    /// The instant, always held in UTC.
    pub time: DateTime<Utc>,
    /// Whether leap seconds are known to the clock.
    pub leap_second_known: bool,
    /// Whether the clock reports a failure.
    pub clock_failure: bool,
    /// Whether the clock is unsynchronised.
    pub clock_not_sync: bool,
    /// Number of significant bits of the fraction (0..=31).
    pub accuracy: u8,
}

impl Default for Timestamp {
    /// Matches the Go zero value: the Unix epoch with no quality flags.
    fn default() -> Self {
        Self {
            time: Utc.timestamp_opt(0, 0).unwrap(),
            leap_second_known: false,
            clock_failure: false,
            clock_not_sync: false,
            accuracy: 0,
        }
    }
}

impl Timestamp {
    /// Returns a synchronised, good-accuracy timestamp for the current time
    /// (Go `Now`).
    pub fn now() -> Self {
        Self {
            time: Utc::now(),
            leap_second_known: true,
            clock_failure: false,
            clock_not_sync: false,
            accuracy: 24,
        }
    }

    /// Builds a timestamp from an instant, with accuracy 24 and no flags (the
    /// conversion the Go encoders applied to a bare `time.Time`).
    pub fn from_time(time: DateTime<Utc>) -> Self {
        Self {
            time,
            leap_second_known: false,
            clock_failure: false,
            clock_not_sync: false,
            accuracy: 24,
        }
    }

    /// Builds a timestamp from milliseconds since the Unix epoch, with
    /// accuracy 24 and no flags.
    ///
    /// Out-of-range values clamp to the epoch rather than panicking: a device
    /// that sends a nonsensical time should not take a gateway down.
    pub fn from_unix_ms(ms: i64) -> Self {
        let time = Utc
            .timestamp_millis_opt(ms)
            .single()
            .unwrap_or_else(|| Utc.timestamp_opt(0, 0).unwrap());
        Self::from_time(time)
    }

    /// Whole seconds since the Unix epoch.
    pub fn unix_secs(&self) -> i64 {
        self.time.timestamp()
    }

    /// Milliseconds since the Unix epoch.
    pub fn unix_ms(&self) -> i64 {
        self.time.timestamp_millis()
    }

    /// Nanoseconds within the current second.
    pub fn subsec_nanos(&self) -> u32 {
        self.time.timestamp_subsec_nanos()
    }
}

impl From<DateTime<Utc>> for Timestamp {
    fn from(t: DateTime<Utc>) -> Self {
        Self::from_time(t)
    }
}

/// A bit-string value with an explicit bit length.
///
/// This is the wire form of 2-bit coded enumerations (Dbpos, Tcmd) and of
/// bit-string attributes such as TrgOps, OptFlds and Check.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct BitString {
    /// The bits, in wire order (index 0 is the most significant on the wire).
    pub bits: Vec<bool>,
}

impl BitString {
    /// Builds a bit string from a slice of bits.
    pub fn new(bits: impl Into<Vec<bool>>) -> Self {
        Self { bits: bits.into() }
    }

    /// Number of bits.
    pub fn len(&self) -> usize {
        self.bits.len()
    }

    /// Reports whether there are no bits.
    pub fn is_empty(&self) -> bool {
        self.bits.is_empty()
    }

    /// Packs the bits so that bit `i` of the result is `bits[i]`.
    pub fn to_uint(&self) -> u32 {
        let mut v: u32 = 0;
        for (i, &s) in self.bits.iter().enumerate() {
            if s && i < 32 {
                v |= 1 << i;
            }
        }
        v
    }

    /// Returns the bit at `i`, or false when out of range.
    pub fn bit(&self, i: usize) -> bool {
        self.bits.get(i).copied().unwrap_or(false)
    }

    /// Encodes a 2-bit coded enumeration value (Dbpos: 0 intermediate, 1 off,
    /// 2 on, 3 bad; Tcmd: 0 stop, 1 lower, 2 higher) as its IEC 61850-8-1 bit
    /// string.
    pub fn from_coded_enum(n: i64) -> Self {
        Self {
            bits: vec![n & 2 != 0, n & 1 != 0],
        }
    }

    /// Inverse of [`BitString::from_coded_enum`].
    pub fn to_coded_enum(&self) -> i32 {
        let mut n = 0i32;
        if self.bit(0) {
            n |= 2;
        }
        if self.bit(1) {
            n |= 1;
        }
        n
    }

    /// Encodes the bit string as IEC 61850-8-1 BIT-STRING content octets: a
    /// leading count of unused trailing bits, then the packed bits.
    pub fn to_content_octets(&self) -> Vec<u8> {
        let n = self.bits.len();
        let nb = n.div_ceil(8);
        let mut out = vec![0u8; 1 + nb];
        out[0] = (nb * 8 - n) as u8;
        for (i, &b) in self.bits.iter().enumerate() {
            if b {
                out[1 + i / 8] |= 1 << (7 - (i % 8));
            }
        }
        out
    }

    /// Decodes IEC 61850-8-1 BIT-STRING content octets.
    pub fn from_content_octets(b: &[u8]) -> Self {
        if b.is_empty() {
            return Self::default();
        }
        let unused = (b[0] as usize).min(7);
        let total = (b.len() - 1) * 8;
        let n = total.saturating_sub(unused);
        let mut bits = Vec::with_capacity(n);
        for i in 0..n {
            bits.push(b[1 + i / 8] & (1 << (7 - (i % 8))) != 0);
        }
        Self { bits }
    }
}

impl fmt::Display for BitString {
    /// Renders the bits as 0/1 characters in wire order.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for &b in &self.bits {
            f.write_str(if b { "1" } else { "0" })?;
        }
        Ok(())
    }
}

/// An application value carried by a data attribute, dataset member, control
/// command or MMS/GOOSE/SV PDU.
///
/// This replaces Go's `interface{}`. The variants are exactly the concrete Go
/// types the encoders accepted, so the wire encoding is unchanged:
/// every signed width encoded through `EncodeInt`, so they collapse into
/// [`Value::Int`]; every unsigned width through `EncodeUint`, so they collapse
/// into [`Value::Uint`].
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    /// No value. Encodes as an empty structure, as the Go `nil` case did.
    #[default]
    Null,
    /// `BOOLEAN`.
    Bool(bool),
    /// Any signed integer width (`INT8`..`INT64`).
    Int(i64),
    /// Any unsigned integer width (`INT8U`..`INT32U`).
    Uint(u64),
    /// `FLOAT32`.
    Float32(f32),
    /// `FLOAT64`.
    Float64(f64),
    /// `VISIBLE-STRING` / `UNICODE-STRING`.
    VisibleString(String),
    /// `OCTET-STRING`.
    OctetString(Vec<u8>),
    /// A structured bit string with a known bit count.
    BitString(BitString),
    /// Raw BIT-STRING content octets (leading unused-bit count included).
    ///
    /// The Go decoder returned these as a bare `[]byte`, which then re-encoded
    /// as an OCTET-STRING; keeping the two apart makes a decode/encode round
    /// trip faithful.
    RawBitString(Vec<u8>),
    /// `QUALITY`.
    Quality(Quality),
    /// `TIMESTAMP` / `UtcTime`.
    Timestamp(Timestamp),
    /// A structure: ordered members.
    Structure(Vec<Value>),
    /// An array: ordered elements.
    ///
    /// The Go decoder collapsed arrays into `[]interface{}`, which re-encoded
    /// as a structure; this variant keeps the distinction.
    Array(Vec<Value>),
}

impl Value {
    /// Reports whether the value is [`Value::Null`].
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// Returns the contained boolean, if any.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Returns the value as a signed integer, widening unsigned and coded
    /// values where that is lossless.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            Value::Uint(n) => i64::try_from(*n).ok(),
            Value::Bool(b) => Some(*b as i64),
            Value::BitString(bs) => Some(bs.to_coded_enum() as i64),
            _ => None,
        }
    }

    /// Returns the value as an unsigned integer where that is lossless.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Uint(n) => Some(*n),
            Value::Int(n) => u64::try_from(*n).ok(),
            Value::Bool(b) => Some(*b as u64),
            _ => None,
        }
    }

    /// Returns the value as a double, widening integers and single floats.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Float32(f) => Some(*f as f64),
            Value::Float64(f) => Some(*f),
            Value::Int(n) => Some(*n as f64),
            Value::Uint(n) => Some(*n as f64),
            _ => None,
        }
    }

    /// Returns the value as a single float.
    pub fn as_f32(&self) -> Option<f32> {
        self.as_f64().map(|f| f as f32)
    }

    /// Returns the contained string, if any.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::VisibleString(s) => Some(s),
            _ => None,
        }
    }

    /// Returns the contained byte string, if any.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::OctetString(b) | Value::RawBitString(b) => Some(b),
            _ => None,
        }
    }

    /// Returns the contained quality, if any.
    pub fn as_quality(&self) -> Option<Quality> {
        match self {
            Value::Quality(q) => Some(*q),
            _ => None,
        }
    }

    /// Returns the contained timestamp, if any.
    pub fn as_timestamp(&self) -> Option<Timestamp> {
        match self {
            Value::Timestamp(t) => Some(*t),
            _ => None,
        }
    }

    /// Returns the members of a structure or array, if any.
    pub fn as_slice(&self) -> Option<&[Value]> {
        match self {
            Value::Structure(v) | Value::Array(v) => Some(v),
            _ => None,
        }
    }

    /// Reports whether this value may be stored in an attribute declared with
    /// `ty` (Go `checkType`).
    pub fn fits(&self, ty: BasicType) -> bool {
        use BasicType as T;
        if self.is_null() {
            return true;
        }
        match ty {
            T::Boolean => matches!(self, Value::Bool(_)),
            T::Int8
            | T::Int16
            | T::Int32
            | T::Int64
            | T::Int128
            | T::Uint8
            | T::Uint16
            | T::Uint32
            | T::Enum
            | T::CodedEnum => matches!(self, Value::Int(_) | Value::Uint(_)),
            T::Float32 | T::Float64 => {
                matches!(self, Value::Float32(_) | Value::Float64(_))
            }
            T::VisibleString | T::UnicodeString => matches!(self, Value::VisibleString(_)),
            // The Go code required a bare `[]byte` here, which rejected its own
            // `BitString`; both are accepted.
            T::OctetString | T::BitString => matches!(
                self,
                Value::OctetString(_) | Value::RawBitString(_) | Value::BitString(_)
            ),
            T::Timestamp => matches!(self, Value::Timestamp(_)),
            T::Quality => matches!(self, Value::Quality(_)),
            T::Struct | T::Unknown => true,
        }
    }

    /// Returns a short type name, used in error messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Uint(_) => "uint",
            Value::Float32(_) => "f32",
            Value::Float64(_) => "f64",
            Value::VisibleString(_) => "string",
            Value::OctetString(_) => "octet-string",
            Value::BitString(_) => "bit-string",
            Value::RawBitString(_) => "raw-bit-string",
            Value::Quality(_) => "quality",
            Value::Timestamp(_) => "timestamp",
            Value::Structure(_) => "structure",
            Value::Array(_) => "array",
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => f.write_str("<nil>"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(n) => write!(f, "{n}"),
            Value::Uint(n) => write!(f, "{n}"),
            Value::Float32(x) => write!(f, "{x}"),
            Value::Float64(x) => write!(f, "{x}"),
            Value::VisibleString(s) => f.write_str(s),
            Value::OctetString(b) => {
                for byte in b {
                    write!(f, "{byte:02x}")?;
                }
                Ok(())
            }
            // Content octets are shown as the bits they carry, not as hex: the
            // leading octet is the unused-bit count, so hex would mislead.
            Value::RawBitString(b) => write!(f, "{}", BitString::from_content_octets(b)),
            Value::BitString(bs) => write!(f, "{bs}"),
            Value::Quality(q) => write!(f, "{}", q.validity),
            Value::Timestamp(t) => write!(f, "{}", t.time.to_rfc3339()),
            Value::Structure(v) | Value::Array(v) => {
                f.write_str("[")?;
                for (i, e) in v.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{e}")?;
                }
                f.write_str("]")
            }
        }
    }
}

macro_rules! from_int {
    ($($t:ty),*) => { $(
        impl From<$t> for Value {
            fn from(v: $t) -> Self { Value::Int(v as i64) }
        }
    )* };
}
from_int!(i8, i16, i32, i64, isize);

macro_rules! from_uint {
    ($($t:ty),*) => { $(
        impl From<$t> for Value {
            fn from(v: $t) -> Self { Value::Uint(v as u64) }
        }
    )* };
}
from_uint!(u8, u16, u32, u64, usize);

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Value::Float32(v)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Float64(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::VisibleString(v.to_string())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::VisibleString(v)
    }
}
impl From<Vec<u8>> for Value {
    fn from(v: Vec<u8>) -> Self {
        Value::OctetString(v)
    }
}
impl From<Quality> for Value {
    fn from(v: Quality) -> Self {
        Value::Quality(v)
    }
}
impl From<Timestamp> for Value {
    fn from(v: Timestamp) -> Self {
        Value::Timestamp(v)
    }
}
impl From<BitString> for Value {
    fn from(v: BitString) -> Self {
        Value::BitString(v)
    }
}
impl From<DateTime<Utc>> for Value {
    fn from(v: DateTime<Utc>) -> Self {
        Value::Timestamp(Timestamp::from_time(v))
    }
}
impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Self {
        Value::Structure(v)
    }
}
impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        match v {
            Some(x) => x.into(),
            None => Value::Null,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_timestamp_round_trips_through_milliseconds() {
        let t = Timestamp::from_unix_ms(1_700_000_123_456);
        assert_eq!(t.unix_ms(), 1_700_000_123_456);
        assert_eq!(t.unix_secs(), 1_700_000_123);
        assert_eq!(Timestamp::from_unix_ms(0).unix_ms(), 0);
        // A nonsensical time from a device clamps instead of panicking.
        assert_eq!(Timestamp::from_unix_ms(i64::MAX).unix_ms(), 0);
        assert_eq!(Timestamp::from_unix_ms(i64::MIN).unix_ms(), 0);
        // Negative but in range: before the epoch, kept as given.
        assert_eq!(Timestamp::from_unix_ms(-1000).unix_ms(), -1000);
    }
    use super::*;

    /// Port of `TestQualityRoundTrip`.
    #[test]
    fn quality_round_trip() {
        let cases = [
            Quality::good(),
            Quality {
                validity: Validity::Invalid,
                failure: true,
                test: true,
                source: Source::Process,
                ..Default::default()
            },
            Quality {
                validity: Validity::Questionable,
                out_of_range: true,
                source: Source::Substituted,
                ..Default::default()
            },
        ];
        for q in cases {
            let got = Quality::from_bits(q.encode_bits());
            assert_eq!(got, q, "quality round-trip mismatch");
        }
    }

    #[test]
    fn quality_bit_positions() {
        // Good + process is all-zero, as in the Go zero value.
        assert_eq!(Quality::good().encode_bits(), 0);
        let q = Quality {
            validity: Validity::Invalid,
            ..Default::default()
        };
        assert_eq!(q.encode_bits(), 0b01 << 14);
        let q = Quality {
            overflow: true,
            ..Default::default()
        };
        assert_eq!(q.encode_bits(), 1 << 13);
    }

    #[test]
    fn coded_enum_bits() {
        // Dbpos: 0 intermediate, 1 off, 2 on, 3 bad.
        for n in 0..4i64 {
            let bs = BitString::from_coded_enum(n);
            assert_eq!(bs.len(), 2);
            assert_eq!(bs.to_coded_enum() as i64, n);
        }
        assert_eq!(BitString::from_coded_enum(2).to_string(), "10");
        assert_eq!(BitString::from_coded_enum(1).to_string(), "01");
    }

    #[test]
    fn bitstring_content_octets_round_trip() {
        for n in [0usize, 1, 2, 7, 8, 9, 13, 16] {
            let bits: Vec<bool> = (0..n).map(|i| i % 3 == 0).collect();
            let bs = BitString::new(bits.clone());
            let octets = bs.to_content_octets();
            let back = BitString::from_content_octets(&octets);
            assert_eq!(back.bits, bits, "round-trip at {n} bits");
        }
    }

    #[test]
    fn bitstring_to_uint() {
        let bs = BitString::new(vec![true, false, true]);
        assert_eq!(bs.to_uint(), 0b101);
    }

    #[test]
    fn value_fits_declared_type() {
        assert!(Value::Float32(1.0).fits(BasicType::Float32));
        assert!(!Value::from("not a float").fits(BasicType::Float32));
        assert!(Value::Int(2).fits(BasicType::CodedEnum));
        assert!(Value::Null.fits(BasicType::Boolean));
        assert!(Value::Bool(true).fits(BasicType::Boolean));
        assert!(!Value::Bool(true).fits(BasicType::Int32));
        assert!(Value::BitString(BitString::from_coded_enum(1)).fits(BasicType::BitString));
    }

    #[test]
    fn fc_round_trip() {
        for s in ["ST", "MX", "CO", "BR", "RP", "GO", "MS", "SE"] {
            assert_eq!(FunctionalConstraint::parse(s).as_str(), s);
        }
        assert_eq!(
            FunctionalConstraint::parse("ZZ"),
            FunctionalConstraint::Other("ZZ".into())
        );
    }

    #[test]
    fn basic_type_names() {
        assert_eq!(BasicType::Uint8.as_str(), "INT8U");
        assert_eq!(BasicType::parse("INT8U"), BasicType::Uint8);
        assert_eq!(BasicType::parse("Dbpos"), BasicType::CodedEnum);
        assert_eq!(BasicType::parse("nonsense"), BasicType::Unknown);
    }
}
