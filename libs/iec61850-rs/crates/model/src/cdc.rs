//! Constructors for the most common IEC 61850-7-3 Common Data Classes (CDCs).
//!
//! Ported from `pkg/model/cdc.go`. They build the standard attribute layout so
//! applications do not have to assemble data attribute trees by hand.

use crate::attribute::{DataAttribute, DataObject};
use crate::value::{BasicType as T, FunctionalConstraint as FC, Quality, Timestamp, Value};

/// Builds a Single Point Status (CDC `SPS`) data object: `stVal` (BOOLEAN),
/// `q` (Quality) and `t` (Timestamp).
pub fn sps(name: impl Into<String>, value: bool) -> DataObject {
    DataObject::with_attributes(
        name,
        "SPS",
        vec![
            DataAttribute::leaf("stVal", T::Boolean, FC::Status, value),
            DataAttribute::leaf("q", T::Quality, FC::Status, Quality::good()),
            DataAttribute::leaf("t", T::Timestamp, FC::Status, Timestamp::now()),
        ],
    )
}

/// Builds a Double Point Controllable status (CDC `DPC`): `stVal` is a coded
/// enum (0 = intermediate, 1 = off, 2 = on, 3 = bad).
pub fn dpc(name: impl Into<String>, state: i64) -> DataObject {
    DataObject::with_attributes(
        name,
        "DPC",
        vec![
            DataAttribute::leaf("stVal", T::CodedEnum, FC::Status, Value::Int(state)),
            DataAttribute::leaf("q", T::Quality, FC::Status, Quality::good()),
            DataAttribute::leaf("t", T::Timestamp, FC::Status, Timestamp::now()),
            DataAttribute::leaf("ctlVal", T::Boolean, FC::Control, false),
            // A client reads ctlModel to learn whether it must select first
            // and whether to expect a command termination. Registering a
            // control object for this data object updates it.
            DataAttribute::leaf("ctlModel", T::Enum, FC::Config, Value::Int(1)),
        ],
    )
}

/// Builds a Single Point Controllable status (CDC `SPC`): `stVal` (BOOLEAN),
/// `q`, `t` and a controllable `ctlVal`.
pub fn spc(name: impl Into<String>, value: bool) -> DataObject {
    DataObject::with_attributes(
        name,
        "SPC",
        vec![
            DataAttribute::leaf("stVal", T::Boolean, FC::Status, value),
            DataAttribute::leaf("q", T::Quality, FC::Status, Quality::good()),
            DataAttribute::leaf("t", T::Timestamp, FC::Status, Timestamp::now()),
            DataAttribute::leaf("ctlVal", T::Boolean, FC::Control, false),
            DataAttribute::leaf("ctlModel", T::Enum, FC::Config, Value::Int(1)),
        ],
    )
}

/// Builds a Measured Value (CDC `MV`): `mag.f` (FLOAT32), `q` and `t`.
pub fn mv(name: impl Into<String>, value: f32) -> DataObject {
    DataObject::with_attributes(
        name,
        "MV",
        vec![
            DataAttribute::structure(
                "mag",
                FC::Measurand,
                vec![DataAttribute::leaf("f", T::Float32, FC::Measurand, value)],
            ),
            DataAttribute::leaf("q", T::Quality, FC::Measurand, Quality::good()),
            DataAttribute::leaf("t", T::Timestamp, FC::Measurand, Timestamp::now()),
        ],
    )
}

/// Builds a Complex Measured Value (CDC `CMV`) with `cVal.mag.f` and
/// `cVal.ang.f` (magnitude/angle), `q` and `t`.
pub fn cmv(name: impl Into<String>, mag: f32, ang: f32) -> DataObject {
    DataObject::with_attributes(
        name,
        "CMV",
        vec![
            DataAttribute::structure(
                "cVal",
                FC::Measurand,
                vec![
                    DataAttribute::structure(
                        "mag",
                        FC::Measurand,
                        vec![DataAttribute::leaf("f", T::Float32, FC::Measurand, mag)],
                    ),
                    DataAttribute::structure(
                        "ang",
                        FC::Measurand,
                        vec![DataAttribute::leaf("f", T::Float32, FC::Measurand, ang)],
                    ),
                ],
            ),
            DataAttribute::leaf("q", T::Quality, FC::Measurand, Quality::good()),
            DataAttribute::leaf("t", T::Timestamp, FC::Measurand, Timestamp::now()),
        ],
    )
}

/// Builds an Integer Status (CDC `INS`): `stVal` (INT32), `q`, `t`.
pub fn ins(name: impl Into<String>, value: i32) -> DataObject {
    DataObject::with_attributes(
        name,
        "INS",
        vec![
            DataAttribute::leaf("stVal", T::Int32, FC::Status, value),
            DataAttribute::leaf("q", T::Quality, FC::Status, Quality::good()),
            DataAttribute::leaf("t", T::Timestamp, FC::Status, Timestamp::now()),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdc_layouts() {
        let o = sps("Ind1", true);
        assert_eq!(o.cdc, "SPS");
        assert_eq!(
            o.attributes
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            vec!["stVal", "q", "t"]
        );
        assert_eq!(o.attr("stVal").unwrap().get(), Value::Bool(true));

        let o = dpc("Pos", 2);
        assert_eq!(o.cdc, "DPC");
        assert_eq!(o.attr("stVal").unwrap().ty, T::CodedEnum);
        assert_eq!(o.attr("ctlVal").unwrap().fc, Some(FC::Control));

        let o = mv("Hz", 50.0);
        assert_eq!(
            o.attr("mag").and_then(|m| m.child("f")).map(|f| f.get()),
            Some(Value::Float32(50.0))
        );

        let o = cmv("A", 12.5, 0.1);
        let cval = o.attr("cVal").unwrap();
        assert_eq!(
            cval.find("mag.f").map(|a| a.get()),
            Some(Value::Float32(12.5))
        );
        assert_eq!(
            cval.find("ang.f").map(|a| a.get()),
            Some(Value::Float32(0.1))
        );

        let o = ins("Cnt", 7);
        assert_eq!(o.attr("stVal").unwrap().get(), Value::Int(7));
    }

    #[test]
    fn quality_and_time_helpers() {
        let o = mv("Hz", 50.0);
        let q = Quality {
            validity: crate::value::Validity::Questionable,
            ..Default::default()
        };
        o.set_quality(q);
        assert_eq!(o.attr("q").unwrap().get().as_quality(), Some(q));
        let t = Timestamp::now();
        o.set_time(t);
        assert_eq!(o.attr("t").unwrap().get().as_timestamp(), Some(t));
    }
}
