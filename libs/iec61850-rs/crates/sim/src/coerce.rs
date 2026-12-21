//! Loose-value coercion and model writes used by the simulators and the
//! Studio UI.
//!
//! Ported from the helpers at the end of `pkg/sim/sclied.go`.

use iec61850_model::{
    AttrRef, BasicType as T, Quality, Server, Source, Timestamp, Validity, Value,
};

use crate::SimError;

/// A loosely typed value, as a UI or script supplies it.
///
/// The Go helpers took `interface{}` and sniffed the dynamic type, including
/// parsing numeric and boolean strings. This enum names the inputs they
/// actually accepted.
#[derive(Debug, Clone, PartialEq)]
pub enum LooseValue {
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A float.
    Float(f64),
    /// Text, which may still parse as a number, a boolean or a quality name.
    Text(String),
    /// An already-typed model value.
    Typed(Value),
}

impl From<bool> for LooseValue {
    fn from(v: bool) -> Self {
        LooseValue::Bool(v)
    }
}
impl From<i64> for LooseValue {
    fn from(v: i64) -> Self {
        LooseValue::Int(v)
    }
}
impl From<i32> for LooseValue {
    fn from(v: i32) -> Self {
        LooseValue::Int(v as i64)
    }
}
impl From<f64> for LooseValue {
    fn from(v: f64) -> Self {
        LooseValue::Float(v)
    }
}
impl From<f32> for LooseValue {
    fn from(v: f32) -> Self {
        LooseValue::Float(v as f64)
    }
}
impl From<&str> for LooseValue {
    fn from(v: &str) -> Self {
        LooseValue::Text(v.to_string())
    }
}
impl From<String> for LooseValue {
    fn from(v: String) -> Self {
        LooseValue::Text(v)
    }
}
impl From<Value> for LooseValue {
    fn from(v: Value) -> Self {
        LooseValue::Typed(v)
    }
}

impl LooseValue {
    /// The value as a float, where that is meaningful.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            LooseValue::Bool(b) => Some(*b as i64 as f64),
            LooseValue::Int(n) => Some(*n as f64),
            LooseValue::Float(f) => Some(*f),
            LooseValue::Text(s) => s.trim().parse().ok(),
            LooseValue::Typed(v) => v.as_f64(),
        }
    }

    /// The value as a boolean, where that is meaningful.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            LooseValue::Bool(b) => Some(*b),
            LooseValue::Int(n) => Some(*n != 0),
            LooseValue::Float(f) => Some(*f != 0.0),
            LooseValue::Text(s) => {
                let s = s.trim();
                if s.eq_ignore_ascii_case("true") || s == "1" || s.eq_ignore_ascii_case("on") {
                    Some(true)
                } else if s.eq_ignore_ascii_case("false")
                    || s == "0"
                    || s.eq_ignore_ascii_case("off")
                {
                    Some(false)
                } else {
                    None
                }
            }
            LooseValue::Typed(v) => v.as_bool(),
        }
    }

    /// The value as text.
    pub fn to_text(&self) -> String {
        match self {
            LooseValue::Bool(b) => b.to_string(),
            LooseValue::Int(n) => n.to_string(),
            LooseValue::Float(f) => f.to_string(),
            LooseValue::Text(s) => s.clone(),
            LooseValue::Typed(v) => v.to_string(),
        }
    }
}

/// Parses a quality name, as the Go coercion accepted
/// (`invalid`, `questionable`, `reserved`, `test`, `substituted`, `oldData`).
pub fn quality_from_text(s: &str) -> Quality {
    let mut q = Quality::good();
    match s.trim().to_ascii_lowercase().as_str() {
        "invalid" => q.validity = Validity::Invalid,
        "questionable" => q.validity = Validity::Questionable,
        "reserved" => q.validity = Validity::Reserved,
        "test" => q.test = true,
        "substituted" => q.source = Source::Substituted,
        "olddata" => q.old_data = true,
        _ => {}
    }
    q
}

/// Converts a loosely typed value to the model value an attribute expects
/// (Go `CoerceToAttr`).
pub fn coerce_to_attr(attr: &AttrRef, v: &LooseValue) -> Value {
    // Text gets the string-specific treatment first.
    if let LooseValue::Text(s) = v {
        let s = s.trim();
        match attr.ty {
            T::Boolean => {
                return Value::Bool(
                    s.eq_ignore_ascii_case("true") || s == "1" || s.eq_ignore_ascii_case("on"),
                )
            }
            T::VisibleString | T::UnicodeString => return Value::VisibleString(s.to_string()),
            T::Quality => return Value::Quality(quality_from_text(s)),
            T::Timestamp => return Value::Timestamp(Timestamp::now()),
            T::OctetString | T::BitString => return Value::OctetString(s.as_bytes().to_vec()),
            _ => {}
        }
    }

    match attr.ty {
        T::Boolean => match v.as_bool() {
            Some(b) => Value::Bool(b),
            None => v
                .as_f64()
                .map(|f| Value::Bool(f != 0.0))
                .unwrap_or(Value::Null),
        },
        T::Int8 | T::Int16 | T::Int32 | T::Enum | T::CodedEnum => match v.as_f64() {
            Some(f) => Value::Int(f as i64),
            None => match v.as_bool() {
                Some(b) => Value::Int(b as i64),
                None => Value::Null,
            },
        },
        T::Int64 | T::Int128 => v
            .as_f64()
            .map(|f| Value::Int(f as i64))
            .unwrap_or(Value::Null),
        T::Uint8 | T::Uint16 | T::Uint32 => v
            .as_f64()
            .map(|f| Value::Uint(f.max(0.0) as u64))
            .unwrap_or(Value::Null),
        T::Float32 => v
            .as_f64()
            .map(|f| Value::Float32(f as f32))
            .unwrap_or(Value::Null),
        T::Float64 => v.as_f64().map(Value::Float64).unwrap_or(Value::Null),
        T::VisibleString | T::UnicodeString => Value::VisibleString(v.to_text()),
        T::Quality => match v {
            LooseValue::Typed(Value::Quality(q)) => Value::Quality(*q),
            other => Value::Quality(quality_from_text(&other.to_text())),
        },
        T::Timestamp => match v {
            LooseValue::Typed(Value::Timestamp(t)) => Value::Timestamp(*t),
            _ => Value::Timestamp(Timestamp::now()),
        },
        _ => match v {
            LooseValue::Typed(val) => val.clone(),
            other => Value::VisibleString(other.to_text()),
        },
    }
}

/// Refreshes the timestamp of a data object (Go `touch`).
pub fn touch(obj: &iec61850_model::DataObject) {
    if let Some(t) = obj.attr("t") {
        if t.ty == T::Timestamp {
            let _ = t.set(Value::Timestamp(Timestamp::now()));
        }
    }
}

/// Writes a value, converted to the attribute's type, at `reference` and
/// refreshes the owning data object's timestamp (Go `SetModelValue`).
pub fn set_model_value(
    srv: &Server,
    reference: &str,
    v: impl Into<LooseValue>,
) -> Result<(), SimError> {
    let v = v.into();
    let attr = srv
        .object_reference(reference)
        .ok_or_else(|| SimError::UnknownReference(reference.to_string()))?;
    if attr.ty == T::Struct {
        return Err(SimError::NotALeaf(reference.to_string()));
    }
    attr.set(coerce_to_attr(&attr, &v))?;

    // Refresh the data object's timestamp, unless the write was the timestamp.
    if attr.name != "t" {
        if let Some((ld_name, rest)) = reference.split_once('/') {
            let parts: Vec<&str> = rest.split('.').collect();
            if parts.len() >= 2 {
                if let Some(ld) = srv.logical_device(ld_name) {
                    if let Some(ln) = ld.logical_node(parts[0]) {
                        if let Some(obj) = ln.data_object(parts[1]) {
                            touch(&obj);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_model::{
        cdc, DataAttribute, FunctionalConstraint as FC, LogicalDevice, LogicalNode,
    };

    fn attr(ty: T) -> AttrRef {
        DataAttribute::leaf("x", ty, FC::Status, Value::Null)
    }

    #[test]
    fn numeric_text_is_parsed() {
        assert_eq!(
            coerce_to_attr(&attr(T::Float32), &LooseValue::Text("230.5".into())),
            Value::Float32(230.5)
        );
        assert_eq!(
            coerce_to_attr(&attr(T::Int32), &LooseValue::Text("42".into())),
            Value::Int(42)
        );
        assert_eq!(
            coerce_to_attr(&attr(T::Uint32), &LooseValue::Text("7".into())),
            Value::Uint(7)
        );
    }

    #[test]
    fn boolean_text_forms() {
        for s in ["true", "1", "on", "ON", "True"] {
            assert_eq!(
                coerce_to_attr(&attr(T::Boolean), &LooseValue::Text(s.into())),
                Value::Bool(true),
                "{s}"
            );
        }
        for s in ["false", "0", "off", "nonsense"] {
            assert_eq!(
                coerce_to_attr(&attr(T::Boolean), &LooseValue::Text(s.into())),
                Value::Bool(false),
                "{s}"
            );
        }
        // A number coerces to a boolean by zero/non-zero.
        assert_eq!(
            coerce_to_attr(&attr(T::Boolean), &LooseValue::Int(5)),
            Value::Bool(true)
        );
        assert_eq!(
            coerce_to_attr(&attr(T::Boolean), &LooseValue::Int(0)),
            Value::Bool(false)
        );
    }

    #[test]
    fn quality_text_forms() {
        assert_eq!(quality_from_text("invalid").validity, Validity::Invalid);
        assert_eq!(
            quality_from_text("questionable").validity,
            Validity::Questionable
        );
        assert!(quality_from_text("test").test);
        assert_eq!(quality_from_text("substituted").source, Source::Substituted);
        assert!(quality_from_text("oldData").old_data);
        assert_eq!(quality_from_text("good"), Quality::good());

        let v = coerce_to_attr(&attr(T::Quality), &LooseValue::Text("invalid".into()));
        assert_eq!(v.as_quality().map(|q| q.validity), Some(Validity::Invalid));
    }

    #[test]
    fn booleans_and_floats_cross_convert() {
        assert_eq!(
            coerce_to_attr(&attr(T::Int32), &LooseValue::Bool(true)),
            Value::Int(1)
        );
        assert_eq!(
            coerce_to_attr(&attr(T::Float32), &LooseValue::Int(3)),
            Value::Float32(3.0)
        );
        assert_eq!(
            coerce_to_attr(&attr(T::Float64), &LooseValue::Float(1.5)),
            Value::Float64(1.5)
        );
    }

    #[test]
    fn timestamp_attribute_always_takes_now() {
        let v = coerce_to_attr(&attr(T::Timestamp), &LooseValue::Text("whatever".into()));
        assert!(matches!(v, Value::Timestamp(_)));
    }

    #[test]
    fn set_model_value_updates_and_touches() {
        let srv = iec61850_model::Server::new("IED1");
        let ln = LogicalNode::new("MMXU1", "MMXU").with_do(cdc::mv("Hz", 50.0));
        srv.add_logical_device(LogicalDevice::new("LD0").with_ln(ln));

        let before = srv
            .read("LD0/MMXU1.Hz.t")
            .and_then(|v| v.as_timestamp())
            .expect("a timestamp");
        std::thread::sleep(std::time::Duration::from_millis(2));
        set_model_value(&srv, "LD0/MMXU1.Hz.mag.f", 49.5f32).expect("set");
        assert_eq!(srv.read("LD0/MMXU1.Hz.mag.f"), Some(Value::Float32(49.5)));
        let after = srv
            .read("LD0/MMXU1.Hz.t")
            .and_then(|v| v.as_timestamp())
            .unwrap();
        assert!(
            after.time > before.time,
            "the timestamp should be refreshed"
        );

        // Text is coerced to the attribute's type.
        set_model_value(&srv, "LD0/MMXU1.Hz.mag.f", "48.25").expect("set from text");
        assert_eq!(srv.read("LD0/MMXU1.Hz.mag.f"), Some(Value::Float32(48.25)));
    }

    #[test]
    fn set_model_value_rejects_structures_and_unknown_refs() {
        let srv = iec61850_model::Server::new("IED1");
        let ln = LogicalNode::new("MMXU1", "MMXU").with_do(cdc::mv("Hz", 50.0));
        srv.add_logical_device(LogicalDevice::new("LD0").with_ln(ln));

        let err = set_model_value(&srv, "LD0/MMXU1.Hz.mag", 1.0f32).unwrap_err();
        assert!(err.to_string().contains("structure"), "got {err}");
        let err = set_model_value(&srv, "LD0/NOPE.x", 1.0f32).unwrap_err();
        assert!(err.to_string().contains("unknown"), "got {err}");
    }
}
