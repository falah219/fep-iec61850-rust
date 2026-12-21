//! MMS values prepared for display, and parsing of values typed by the user.
//!
//! Ported from `studio/values.go`.

use iec61850_mms::{TypeKind, TypeSpec, TypedData};
use iec61850_model::{BitString, Quality, Source, Timestamp, Validity, Value};
use serde::{Deserialize, Serialize};

/// An MMS value prepared for display in the frontend (Go `JValue`).
///
/// The JSON field names match the Go struct's tags, so the existing frontend
/// consumes it unchanged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct JValue {
    /// Component name, from the type description.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Declared MMS type, e.g. `integer(8)`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub r#type: String,
    /// The value's kind, as the frontend switches on.
    pub kind: String,
    /// The value, rendered for display.
    pub text: String,
    /// The value in a machine-usable form, for comparisons and charts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<serde_json::Value>,
    /// The decoded meaning: quality, Dbpos, an enumeration.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// Structure components or array elements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<JValue>,
}

impl JValue {
    /// Builds a value of the given kind and text.
    pub fn new(kind: &str, text: impl Into<String>) -> Self {
        Self {
            kind: kind.to_string(),
            text: text.into(),
            ..Default::default()
        }
    }

    fn with_raw(mut self, raw: serde_json::Value) -> Self {
        self.raw = Some(raw);
        self
    }

    fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    /// The value as a number, for the test runner's comparisons
    /// (Go `toNumber`).
    pub fn as_number(&self) -> Option<f64> {
        match &self.raw {
            Some(serde_json::Value::Number(n)) => return n.as_f64(),
            Some(serde_json::Value::Bool(b)) => return Some(*b as i64 as f64),
            _ => {}
        }
        // An AnalogueValue is a structure holding one number.
        if self.children.len() == 1 {
            return self.children[0].as_number();
        }
        self.text.trim().parse().ok()
    }

    /// The text with its hint, as the test report shows it
    /// (Go `displayValue`).
    pub fn display(&self) -> String {
        if !self.hint.is_empty() {
            format!("{} ({})", self.text, self.hint)
        } else {
            trunc(&self.text, 200)
        }
    }
}

/// Truncates long text for a log line (Go `trunc`).
pub fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        let kept: String = s.chars().take(n).collect();
        format!("{kept}…")
    } else {
        s.to_string()
    }
}

/// The last element of an item path, which drives the semantic hints
/// (Go `lastName`).
pub fn last_name(item: &str) -> &str {
    match item.rfind('$') {
        Some(i) => &item[i + 1..],
        None => item,
    }
}

fn kind_name(kind: TypeKind) -> &'static str {
    match kind {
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

fn float_raw(f: f64) -> serde_json::Value {
    match serde_json::Number::from_f64(f) {
        Some(n) => serde_json::Value::Number(n),
        // NaN and the infinities are not JSON numbers, so they go as text
        // rather than silently becoming null (Go `jsonFloat`).
        None => serde_json::Value::String(format!("{f}")),
    }
}

fn format_f32(f: f32) -> String {
    let s = format!("{:.7}", f);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s
    }
}

fn hex_upper(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

fn is_printable(b: &[u8]) -> bool {
    !b.is_empty() && b.iter().all(|&c| (0x20..=0x7e).contains(&c))
}

/// Converts a typed MMS value for display. `name` is the last element of the
/// item path, e.g. `q` or `stVal` (Go `toJValue`).
pub fn to_jvalue(td: &TypedData, name: &str) -> JValue {
    match td {
        TypedData::Structure(children) | TypedData::Array(children) => {
            let mut v = JValue::new(
                kind_name(if matches!(td, TypedData::Array(_)) {
                    TypeKind::Array
                } else {
                    TypeKind::Structure
                }),
                "",
            );
            let mut parts = Vec::with_capacity(children.len());
            for c in children {
                let cv = to_jvalue(c, "");
                parts.push(cv.text.clone());
                v.children.push(cv);
            }
            v.text = format!("{{{}}}", parts.join(", "));
            v
        }
        TypedData::BitString { bits, .. } => {
            let text = BitString { bits: bits.clone() }.to_string();
            let mut v = JValue::new("bit-string", text.clone()).with_raw(text.into());
            if bits.len() == 13 || (name == "q" && bits.len() >= 13) {
                v.hint = quality_text(bits);
            } else if bits.len() == 2 && (name == "stVal" || name.is_empty()) {
                v.hint = dbpos_text(bits);
            }
            v
        }
        TypedData::UtcTime(ts) | TypedData::BinaryTime(ts) => {
            let mut v = JValue::new(
                if matches!(td, TypedData::UtcTime(_)) {
                    "utc-time"
                } else {
                    "binary-time"
                },
                format_local(ts),
            )
            .with_raw(ts.time.to_rfc3339().into());
            if matches!(td, TypedData::UtcTime(_)) {
                let mut flags = Vec::new();
                if ts.clock_not_sync {
                    flags.push("not-sync");
                }
                if ts.clock_failure {
                    flags.push("clock-failure");
                }
                if !flags.is_empty() {
                    v.hint = flags.join(",");
                }
            }
            v
        }
        TypedData::Float32(f) => {
            JValue::new("float", format_f32(*f)).with_raw(float_raw(*f as f64))
        }
        TypedData::Float64(f) => JValue::new("float", format!("{f}")).with_raw(float_raw(*f)),
        TypedData::OctetString(b) | TypedData::Unknown(b) => {
            let text = hex_upper(b);
            let mut v = JValue::new("octet-string", text.clone()).with_raw(text.into());
            if is_printable(b) {
                v.hint = String::from_utf8_lossy(b).into_owned();
            }
            v
        }
        TypedData::Integer(n) => {
            let mut v = JValue::new("integer", n.to_string()).with_raw((*n).into());
            if name == "stVal" || name == "ctlModel" {
                v.hint = int_hint(name, *n);
            }
            v
        }
        TypedData::Unsigned(n) => JValue::new("unsigned", n.to_string()).with_raw((*n).into()),
        TypedData::Boolean(b) => JValue::new("boolean", b.to_string()).with_raw((*b).into()),
        TypedData::VisibleString(s) => {
            JValue::new("visible-string", s.clone()).with_raw(s.clone().into())
        }
        TypedData::MmsString(s) => JValue::new("mms-string", s.clone()).with_raw(s.clone().into()),
        TypedData::Bcd(n) => JValue::new("bcd", n.to_string()).with_raw((*n).into()),
    }
}

fn format_local(ts: &Timestamp) -> String {
    ts.time
        .with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string()
}

/// Names a `ctlModel` or `stVal` code (Go `intHint`).
pub fn int_hint(name: &str, n: i64) -> String {
    if name == "ctlModel" {
        return match n {
            0 => "status-only",
            1 => "direct-normal",
            2 => "sbo-normal",
            3 => "direct-enhanced",
            4 => "sbo-enhanced",
            _ => "",
        }
        .to_string();
    }
    String::new()
}

/// Decodes a two-bit Dbpos (Go `dbposText`).
pub fn dbpos_text(b: &[bool]) -> String {
    let get = |i: usize| b.get(i).copied().unwrap_or(false);
    match (get(0), get(1)) {
        (false, false) => "intermediate",
        (false, true) => "off",
        (true, false) => "on",
        (true, true) => "bad-state",
    }
    .to_string()
}

/// Decodes the IEC 61850-7-3 quality bit string (Go `qualityText`).
pub fn quality_text(b: &[bool]) -> String {
    let get = |i: usize| b.get(i).copied().unwrap_or(false);
    let validity = match (get(0), get(1)) {
        (false, false) => "good",
        (false, true) => "invalid",
        (true, false) => "reserved",
        (true, true) => "questionable",
    };
    let mut parts = vec![validity.to_string()];
    const NAMES: [(usize, &str); 11] = [
        (2, "overflow"),
        (3, "outOfRange"),
        (4, "badReference"),
        (5, "oscillatory"),
        (6, "failure"),
        (7, "oldData"),
        (8, "inconsistent"),
        (9, "inaccurate"),
        (10, "substituted"),
        (11, "test"),
        (12, "operatorBlocked"),
    ];
    for (i, n) in NAMES {
        if get(i) {
            parts.push(n.to_string());
        }
    }
    parts.join(" ")
}

/// Renders a model quality value (Go `qualityFromModel`).
pub fn quality_from_model(q: &Quality) -> String {
    let mut parts = vec![match q.validity {
        Validity::Good => "good",
        Validity::Invalid => "invalid",
        Validity::Reserved => "reserved",
        Validity::Questionable => "questionable",
    }
    .to_string()];
    if q.source == Source::Substituted {
        parts.push("substituted".into());
    }
    if q.test {
        parts.push("test".into());
    }
    if q.old_data {
        parts.push("oldData".into());
    }
    if q.failure {
        parts.push("failure".into());
    }
    if q.operator_blk {
        parts.push("operatorBlocked".into());
    }
    parts.join(" ")
}

/// Converts an untyped model value, as GOOSE and the simulator carry them
/// (Go `plainToJValue`).
pub fn plain_to_jvalue(v: &Value) -> JValue {
    match v {
        Value::Null => JValue::new("null", "∅"),
        Value::Bool(b) => JValue::new("boolean", b.to_string()).with_raw((*b).into()),
        Value::Int(n) => JValue::new("integer", n.to_string()).with_raw((*n).into()),
        Value::Uint(n) => JValue::new("unsigned", n.to_string()).with_raw((*n).into()),
        Value::Float32(f) => JValue::new("float", format_f32(*f)).with_raw(float_raw(*f as f64)),
        Value::Float64(f) => JValue::new("float", format!("{f}")).with_raw(float_raw(*f)),
        Value::VisibleString(s) => {
            JValue::new("visible-string", s.clone()).with_raw(s.clone().into())
        }
        Value::BitString(bs) => bit_string_jvalue(&bs.bits),
        // GOOSE bit strings arrive as content octets {unused, bytes...}.
        Value::RawBitString(raw) => bit_string_jvalue(&BitString::from_content_octets(raw).bits),
        Value::OctetString(b) => {
            if b.len() >= 2 && b[0] < 8 {
                bit_string_jvalue(&BitString::from_content_octets(b).bits)
            } else {
                JValue::new("octet-string", hex_upper(b))
            }
        }
        Value::Quality(q) => JValue::new("quality", quality_from_model(q)),
        Value::Timestamp(t) => JValue::new("utc-time", format_local(t)),
        Value::Structure(items) | Value::Array(items) => {
            let mut jv = JValue::new("structure", "");
            let mut parts = Vec::with_capacity(items.len());
            for c in items {
                let cv = plain_to_jvalue(c);
                parts.push(cv.text.clone());
                jv.children.push(cv);
            }
            jv.text = format!("{{{}}}", parts.join(", "));
            jv
        }
    }
}

fn bit_string_jvalue(bits: &[bool]) -> JValue {
    let v = JValue::new(
        "bit-string",
        BitString {
            bits: bits.to_vec(),
        }
        .to_string(),
    );
    match bits.len() {
        13 => v.with_hint(quality_text(bits)),
        2 => v.with_hint(dbpos_text(bits)),
        _ => v,
    }
}

/// A value typed by the user could not be parsed.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ParseError(pub String);

/// Converts a value typed by the user into the model value the MMS encoder
/// sends (Go `parseValue`).
///
/// The messages stay in Indonesian, as the frontend shows them unchanged.
pub fn parse_value(kind: &str, text: &str) -> Result<Value, ParseError> {
    let text = text.trim();
    match kind {
        "boolean" | "bool" => match text.to_ascii_lowercase().as_str() {
            "true" | "1" | "on" | "ya" | "y" => Ok(Value::Bool(true)),
            "false" | "0" | "off" | "tidak" | "n" => Ok(Value::Bool(false)),
            _ => Err(ParseError(format!("nilai boolean tidak valid: {text:?}"))),
        },
        "integer" | "int" => parse_int(text)
            .map(|n| Value::Int(n as i32 as i64))
            .ok_or_else(|| ParseError(format!("integer tidak valid: {text:?}"))),
        "unsigned" | "uint" => parse_int(text)
            .and_then(|n| u32::try_from(n).ok())
            .map(|n| Value::Uint(n as u64))
            .ok_or_else(|| ParseError(format!("unsigned tidak valid: {text:?}"))),
        "float" | "float32" => text
            .parse::<f32>()
            .map(Value::Float32)
            .map_err(|_| ParseError(format!("float tidak valid: {text:?}"))),
        "double" | "float64" => text
            .parse::<f64>()
            .map(Value::Float64)
            .map_err(|_| ParseError(format!("double tidak valid: {text:?}"))),
        // An AnalogueValue is a structure holding the float.
        "analogue" => text
            .parse::<f32>()
            .map(|f| Value::Structure(vec![Value::Float32(f)]))
            .map_err(|_| ParseError(format!("float tidak valid: {text:?}"))),
        "visible-string" | "string" => Ok(Value::VisibleString(text.to_string())),
        "octet-string" | "hex" => {
            let clean: String = text.chars().filter(|c| *c != ' ' && *c != '-').collect();
            decode_hex(&clean)
                .map(Value::OctetString)
                .ok_or_else(|| ParseError(format!("hex tidak valid: {text:?}")))
        }
        "bit-string" | "bits" => {
            let mut bits = Vec::with_capacity(text.len());
            for c in text.chars() {
                match c {
                    '0' => bits.push(false),
                    '1' => bits.push(true),
                    ' ' | '_' => {}
                    _ => return Err(ParseError(format!("bit-string harus berisi 0/1: {text:?}"))),
                }
            }
            Ok(Value::BitString(BitString { bits }))
        }
        "utc-time" | "time" => {
            if text.is_empty() || text.eq_ignore_ascii_case("now") {
                return Ok(Value::Timestamp(Timestamp::now()));
            }
            match chrono::DateTime::parse_from_rfc3339(text) {
                Ok(t) => Ok(Value::Timestamp(Timestamp {
                    time: t.with_timezone(&chrono::Utc),
                    accuracy: 24,
                    ..Default::default()
                })),
                Err(_) => Err(ParseError(format!(
                    "waktu harus RFC3339 atau 'now': {text:?}"
                ))),
            }
        }
        _ => Err(ParseError(format!("tipe nilai tidak dikenal: {kind}"))),
    }
}

/// Parses a decimal, hex (`0x`), octal (`0o`) or binary (`0b`) integer, as
/// Go's `ParseInt` with base 0 did.
fn parse_int(s: &str) -> Option<i64> {
    let (neg, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let n = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()?
    } else if let Some(o) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        i64::from_str_radix(o, 8).ok()?
    } else if let Some(b) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        i64::from_str_radix(b, 2).ok()?
    } else {
        s.parse().ok()?
    };
    Some(if neg { -n } else { n })
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// A type description prepared for the frontend.
///
/// `TypeSpec` belongs to the protocol crate, which carries no serialisation
/// dependency; this mirror keeps serde out of there while still sending the
/// UI the same tree the Go version did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JTypeSpec {
    /// Component name, for structure members.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The wire kind.
    pub kind: String,
    /// Bits, octets or characters, depending on the kind.
    pub size: i32,
    /// Number of elements, for arrays.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub elements: u32,
    /// Members, for structures.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<JTypeSpec>,
    /// Element type, for arrays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elem: Option<Box<JTypeSpec>>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl From<&TypeSpec> for JTypeSpec {
    fn from(ts: &TypeSpec) -> Self {
        Self {
            name: ts.name.clone(),
            kind: kind_name(ts.kind).to_string(),
            size: ts.size,
            elements: ts.elements,
            components: ts.components.iter().map(JTypeSpec::from).collect(),
            elem: ts.elem.as_deref().map(|e| Box::new(JTypeSpec::from(e))),
        }
    }
}

/// Renders a type description compactly, e.g. `integer(8)`
/// (Go `typeLabel`).
pub fn type_label(ts: &TypeSpec) -> String {
    match ts.kind {
        TypeKind::Structure => format!("structure[{}]", ts.components.len()),
        TypeKind::Array => format!("array[{}]", ts.elements),
        TypeKind::Boolean | TypeKind::UtcTime | TypeKind::BinaryTime => {
            kind_name(ts.kind).to_string()
        }
        _ if ts.size != 0 => format!("{}({})", kind_name(ts.kind), ts.size),
        _ => kind_name(ts.kind).to_string(),
    }
}

/// The `parse_value` kind that suits a leaf type (Go `writeKind`).
pub fn write_kind(ts: &TypeSpec) -> &'static str {
    match ts.kind {
        TypeKind::Boolean => "boolean",
        TypeKind::Integer => "integer",
        TypeKind::Unsigned => "unsigned",
        TypeKind::Float if ts.size == 64 => "double",
        TypeKind::Float => "float",
        TypeKind::BitString => "bit-string",
        TypeKind::OctetString => "octet-string",
        TypeKind::UtcTime => "utc-time",
        _ => "visible-string",
    }
}

/// Merges the names and declared types of a type description into a value
/// (Go `annotate`).
pub fn annotate(v: &mut JValue, ts: &TypeSpec) {
    if v.name.is_empty() {
        v.name = ts.name.clone();
    }
    v.r#type = type_label(ts);
    match ts.kind {
        TypeKind::Structure => {
            for (i, child) in v.children.iter_mut().enumerate() {
                let Some(c) = ts.components.get(i) else { break };
                annotate(child, c);
                // The semantic hint can only be derived once the component's
                // name is known.
                if child.hint.is_empty() && child.kind == "integer" && c.name == "ctlModel" {
                    if let Some(n) = child.as_number() {
                        child.hint = int_hint(&c.name, n as i64);
                    }
                }
            }
        }
        TypeKind::Array => {
            for (i, child) in v.children.iter_mut().enumerate() {
                if let Some(elem) = ts.elem.as_deref() {
                    annotate(child, elem);
                }
                child.name = format!("[{i}]");
            }
        }
        _ => {}
    }
}

/// Names the trigger options of a bit string (Go `trgOpsText`).
pub fn trg_ops_text(b: &[bool]) -> String {
    named_bits(b, &["reserved", "dchg", "qchg", "dupd", "period", "gi"]).join(" ")
}

/// Names the optional fields of a bit string (Go `optFldsText`).
pub fn opt_flds_text(b: &[bool]) -> Vec<String> {
    named_bits(
        b,
        &[
            "reserved",
            "seqNum",
            "timeStamp",
            "reasonCode",
            "dataSet",
            "dataRef",
            "bufOvfl",
            "entryID",
            "confRev",
            "segmentation",
        ],
    )
}

/// Collects the names of the set bits, skipping the reserved bit 0.
fn named_bits(b: &[bool], names: &[&str]) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(i, _)| b.get(*i).copied().unwrap_or(false))
        .map(|(_, n)| n.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_decoding() {
        let good = vec![false; 13];
        assert_eq!(quality_text(&good), "good");

        let mut invalid = vec![false; 13];
        invalid[1] = true;
        assert_eq!(quality_text(&invalid), "invalid");

        let mut questionable = vec![false; 13];
        questionable[0] = true;
        questionable[1] = true;
        questionable[7] = true; // oldData
        questionable[11] = true; // test
        assert_eq!(quality_text(&questionable), "questionable oldData test");

        // A short bit string must not panic.
        assert_eq!(quality_text(&[]), "good");
    }

    #[test]
    fn dbpos_decoding() {
        assert_eq!(dbpos_text(&[false, false]), "intermediate");
        assert_eq!(dbpos_text(&[false, true]), "off");
        assert_eq!(dbpos_text(&[true, false]), "on");
        assert_eq!(dbpos_text(&[true, true]), "bad-state");
    }

    #[test]
    fn typed_values_become_display_values() {
        let v = to_jvalue(&TypedData::Integer(2), "stVal");
        assert_eq!(v.text, "2");
        assert_eq!(v.raw, Some(2.into()));

        let v = to_jvalue(&TypedData::Integer(4), "ctlModel");
        assert_eq!(v.hint, "sbo-enhanced");

        let v = to_jvalue(&TypedData::Float32(50.25), "f");
        assert_eq!(v.text, "50.25");
        assert_eq!(v.as_number(), Some(50.25));

        let v = to_jvalue(&TypedData::Boolean(true), "stVal");
        assert_eq!((v.kind.as_str(), v.text.as_str()), ("boolean", "true"));

        let v = to_jvalue(&TypedData::OctetString(b"IED1".to_vec()), "d");
        assert_eq!(v.text, "49454431");
        assert_eq!(v.hint, "IED1", "printable octets are shown as text");

        let q = to_jvalue(
            &TypedData::BitString {
                raw: Vec::new(),
                bits: vec![
                    false, true, false, false, false, false, false, false, false, false, false,
                    false, false,
                ],
            },
            "q",
        );
        assert_eq!(q.text, "0100000000000");
        assert_eq!(q.hint, "invalid");
    }

    #[test]
    fn structures_are_rendered_and_annotated() {
        let td = TypedData::Structure(vec![TypedData::Float32(230.5), TypedData::Integer(4)]);
        let mut v = to_jvalue(&td, "");
        assert_eq!(v.text, "{230.5, 4}");
        assert_eq!(v.children.len(), 2);

        let ts = TypeSpec {
            name: "Pos".into(),
            kind: TypeKind::Structure,
            components: vec![
                TypeSpec::leaf(TypeKind::Float, 32).named("mag"),
                TypeSpec::leaf(TypeKind::Integer, 8).named("ctlModel"),
            ],
            ..Default::default()
        };
        annotate(&mut v, &ts);
        assert_eq!(v.name, "Pos");
        assert_eq!(v.r#type, "structure[2]");
        assert_eq!(v.children[0].name, "mag");
        assert_eq!(v.children[0].r#type, "float(32)");
        assert_eq!(v.children[1].name, "ctlModel");
        assert_eq!(
            v.children[1].hint, "sbo-enhanced",
            "the hint is derived once the component name is known"
        );
    }

    #[test]
    fn nan_and_infinity_stay_valid_json() {
        let v = to_jvalue(&TypedData::Float32(f32::NAN), "f");
        assert_eq!(v.raw, Some("NaN".into()));
        let v = to_jvalue(&TypedData::Float64(f64::INFINITY), "f");
        assert_eq!(v.raw, Some("inf".into()));
        assert!(serde_json::to_string(&v).is_ok());
    }

    #[test]
    fn plain_values_cover_goose_payloads() {
        assert_eq!(plain_to_jvalue(&Value::Bool(true)).text, "true");
        assert_eq!(plain_to_jvalue(&Value::Null).text, "∅");
        assert_eq!(
            plain_to_jvalue(&Value::Quality(Quality::good())).text,
            "good"
        );
        // A Dbpos as raw content octets: 6 unused bits, "10" = on.
        let v = plain_to_jvalue(&Value::RawBitString(vec![6, 0x80]));
        assert_eq!((v.text.as_str(), v.hint.as_str()), ("10", "on"));
        // A 13-bit quality as content octets.
        let v = plain_to_jvalue(&Value::OctetString(vec![3, 0x40, 0x00]));
        assert_eq!(v.hint, "invalid");

        let v = plain_to_jvalue(&Value::Structure(vec![
            Value::Bool(false),
            Value::Float32(12.5),
        ]));
        assert_eq!(v.text, "{false, 12.5}");
    }

    #[test]
    fn user_values_are_parsed() {
        assert_eq!(parse_value("boolean", "ya").unwrap(), Value::Bool(true));
        assert_eq!(parse_value("boolean", "OFF").unwrap(), Value::Bool(false));
        assert!(parse_value("boolean", "mungkin").is_err());

        assert_eq!(parse_value("integer", "-12").unwrap(), Value::Int(-12));
        assert_eq!(parse_value("integer", "0x10").unwrap(), Value::Int(16));
        assert_eq!(parse_value("unsigned", "42").unwrap(), Value::Uint(42));
        assert!(parse_value("unsigned", "-1").is_err());

        assert_eq!(parse_value("float", "50.5").unwrap(), Value::Float32(50.5));
        assert_eq!(
            parse_value("analogue", "1.5").unwrap(),
            Value::Structure(vec![Value::Float32(1.5)])
        );
        assert_eq!(
            parse_value("octet-string", "01-0C CD").unwrap(),
            Value::OctetString(vec![0x01, 0x0C, 0xCD])
        );
        assert!(parse_value("octet-string", "0g").is_err());

        let Value::BitString(bs) = parse_value("bit-string", "1 0 1").unwrap() else {
            panic!("expected a bit string");
        };
        assert_eq!(bs.bits, vec![true, false, true]);
        assert!(parse_value("bit-string", "102").is_err());

        assert!(matches!(
            parse_value("utc-time", "now").unwrap(),
            Value::Timestamp(_)
        ));
        let Value::Timestamp(ts) = parse_value("utc-time", "2026-01-02T03:04:05Z").unwrap() else {
            panic!("expected a timestamp");
        };
        assert_eq!(ts.time.to_rfc3339(), "2026-01-02T03:04:05+00:00");
        assert!(parse_value("utc-time", "kemarin").is_err());
        assert!(parse_value("nonsense", "x").is_err());
    }

    #[test]
    fn write_kinds_round_trip_through_parse_value() {
        for (kind, size, text) in [
            (TypeKind::Boolean, 0, "true"),
            (TypeKind::Integer, 8, "5"),
            (TypeKind::Unsigned, 16, "5"),
            (TypeKind::Float, 32, "1.5"),
            (TypeKind::Float, 64, "1.5"),
            (TypeKind::BitString, 13, "0101"),
            (TypeKind::OctetString, 4, "AABB"),
            (TypeKind::UtcTime, 0, "now"),
            (TypeKind::VisibleString, 32, "text"),
        ] {
            let ts = TypeSpec::leaf(kind, size);
            let wk = write_kind(&ts);
            assert!(
                parse_value(wk, text).is_ok(),
                "{wk} should parse {text:?} for {kind:?}"
            );
        }
    }

    #[test]
    fn bit_field_names() {
        // bit 1 = dchg, bit 5 = gi.
        let b = [false, true, false, false, false, true];
        assert_eq!(trg_ops_text(&b), "dchg gi");
        let mut opt = vec![false; 10];
        opt[1] = true; // seqNum
        opt[9] = true; // segmentation
        assert_eq!(opt_flds_text(&opt), vec!["seqNum", "segmentation"]);
    }

    #[test]
    fn item_path_helpers() {
        assert_eq!(last_name("MMXU1$MX$Hz$mag$f"), "f");
        assert_eq!(last_name("MMXU1"), "MMXU1");
        assert_eq!(trunc("abcdef", 3), "abc…");
        assert_eq!(trunc("abc", 3), "abc");
    }

    #[test]
    fn json_field_names_match_the_go_struct() {
        let v = JValue {
            name: "f".into(),
            r#type: "float(32)".into(),
            kind: "float".into(),
            text: "50".into(),
            raw: Some(50.into()),
            hint: "good".into(),
            children: Vec::new(),
        };
        let json = serde_json::to_string(&v).unwrap();
        assert!(json.contains("\"type\":\"float(32)\""), "{json}");
        assert!(json.contains("\"kind\":\"float\""), "{json}");
        assert!(
            !json.contains("children"),
            "empty fields are omitted: {json}"
        );
    }
}
