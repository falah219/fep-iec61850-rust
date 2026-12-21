//! The IEC 61850-8-1 / ISO 9506-2 MMS `Data` CHOICE codec, plus the `UtcTime`
//! and `BinaryTime` encodings.
//!
//! # Why this is one crate
//!
//! The Go library carried three near-identical copies of this codec:
//! `pkg/mms/data.go`, `pkg/goose/data.go` and the value encoder inside
//! `pkg/sv/sv.go`. They had already drifted — the MMS `encodeUTC` dropped the
//! clock-failure and clock-not-synchronised bits of the time-quality octet that
//! the GOOSE `EncodeUTCTime` wrote, so the same timestamp encoded differently
//! depending on which profile sent it. This crate is the single implementation
//! all three profiles share, and it keeps the complete time-quality octet.
//!
//! # Encoding cannot fail
//!
//! Go's `EncodeData` returned an error for an unsupported `interface{}` type.
//! [`iec61850_model::Value`] is a closed enum, so every value has an
//! encoding and [`encode_data`] is infallible.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use chrono::{DateTime, Datelike, Duration, TimeZone, Utc};
use iec61850_ber as ber;
use iec61850_model::{BitString, Quality, Timestamp, Value};

/// MMS `Data` CHOICE context tags (IEC 61850-8-1 / ISO 9506-2).
pub mod tag {
    /// `array [1] IMPLICIT SEQUENCE OF Data`.
    pub const ARRAY: u8 = 0xA1;
    /// `structure [2] IMPLICIT SEQUENCE OF Data`.
    pub const STRUCTURE: u8 = 0xA2;
    /// `boolean [3] IMPLICIT BOOLEAN`.
    pub const BOOLEAN: u8 = 0x83;
    /// `bit-string [4] IMPLICIT BIT STRING`.
    pub const BIT_STRING: u8 = 0x84;
    /// `integer [5] IMPLICIT INTEGER`.
    pub const INTEGER: u8 = 0x85;
    /// `unsigned [6] IMPLICIT INTEGER`.
    pub const UNSIGNED: u8 = 0x86;
    /// `floating-point [7] IMPLICIT OCTET STRING`.
    pub const FLOATING_POINT: u8 = 0x87;
    /// `octet-string [9] IMPLICIT OCTET STRING`.
    pub const OCTET_STRING: u8 = 0x89;
    /// `visible-string [10] IMPLICIT VisibleString`.
    pub const VISIBLE_STRING: u8 = 0x8A;
    /// `binary-time [12] IMPLICIT TimeOfDay`.
    pub const BINARY_TIME: u8 = 0x8C;
    /// `bcd [13] IMPLICIT INTEGER`.
    pub const BCD: u8 = 0x8D;
    /// `mMSString [16] IMPLICIT MMSString`.
    pub const MMS_STRING: u8 = 0x90;
    /// `utc-time [17] IMPLICIT OCTET STRING`.
    pub const UTC_TIME: u8 = 0x91;
}

/// The MMS epoch for `BinaryTime` day counts: 1984-01-01 UTC.
pub fn mms_epoch() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(1984, 1, 1, 0, 0, 0)
        .single()
        .expect("1984-01-01T00:00:00Z is a valid instant")
}

// ---------------------------------------------------------------------------
// UtcTime
// ---------------------------------------------------------------------------

/// Encodes an IEC 61850-7-2 `UtcTime` as the 8-octet GOOSE/SV/MMS
/// representation: 4 octets of integer seconds since the Unix epoch, 3 octets
/// of fraction of second, and 1 octet of time quality.
///
/// The quality octet carries the accuracy in its low 5 bits plus the
/// leap-second-known, clock-failure and clock-not-synchronised flags. The Go
/// MMS copy omitted the latter two; they are written here.
pub fn encode_utc_time(ts: &Timestamp) -> [u8; 8] {
    let mut out = [0u8; 8];
    let secs = ts.unix_secs() as u32;
    out[0..4].copy_from_slice(&secs.to_be_bytes());
    // Fraction of second as a 24-bit binary fraction.
    let frac = ((ts.subsec_nanos() as u64 * (1u64 << 24)) / 1_000_000_000) as u32;
    out[4] = (frac >> 16) as u8;
    out[5] = (frac >> 8) as u8;
    out[6] = frac as u8;
    let mut quality = ts.accuracy & 0x1f;
    if ts.leap_second_known {
        quality |= 1 << 7;
    }
    if ts.clock_failure {
        quality |= 1 << 6;
    }
    if ts.clock_not_sync {
        quality |= 1 << 5;
    }
    out[7] = quality;
    out
}

/// Reverses [`encode_utc_time`]. A field of the wrong length yields the default
/// timestamp, as the Go decoders did.
pub fn decode_utc_time(b: &[u8]) -> Timestamp {
    if b.len() != 8 {
        return Timestamp::default();
    }
    let secs = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as i64;
    let frac = ((b[4] as u32) << 16) | ((b[5] as u32) << 8) | b[6] as u32;
    let nanos = ((frac as u64 * 1_000_000_000) / (1u64 << 24)) as u32;
    let q = b[7];
    Timestamp {
        time: Utc
            .timestamp_opt(secs, nanos)
            .single()
            .unwrap_or_else(mms_epoch),
        accuracy: q & 0x1f,
        leap_second_known: q & (1 << 7) != 0,
        clock_failure: q & (1 << 6) != 0,
        clock_not_sync: q & (1 << 5) != 0,
    }
}

// ---------------------------------------------------------------------------
// BinaryTime
// ---------------------------------------------------------------------------

/// Encodes a 6-octet `BinaryTime` (`EntryTime`): milliseconds since midnight
/// then days since the MMS epoch.
pub fn encode_binary_time(t: &DateTime<Utc>) -> [u8; 6] {
    let midnight = Utc
        .with_ymd_and_hms(t.year(), t.month(), t.day(), 0, 0, 0)
        .single()
        .unwrap_or_else(mms_epoch);
    let ms = (*t - midnight).num_milliseconds().max(0) as u32;
    let days = ((midnight - mms_epoch()).num_days().max(0)) as u16;
    let mut out = [0u8; 6];
    out[0..4].copy_from_slice(&ms.to_be_bytes());
    out[4..6].copy_from_slice(&days.to_be_bytes());
    out
}

/// Decodes a 4- or 6-octet `BinaryTime`.
///
/// A 4-octet field carries only milliseconds since midnight, so it is
/// interpreted against today's date, as the Go decoder did.
pub fn decode_binary_time(b: &[u8]) -> Timestamp {
    if b.len() != 4 && b.len() != 6 {
        return Timestamp::default();
    }
    let ms = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as i64;
    let day = if b.len() == 6 {
        let days = u16::from_be_bytes([b[4], b[5]]) as i64;
        mms_epoch() + Duration::days(days)
    } else {
        let now = Utc::now();
        Utc.with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
            .single()
            .unwrap_or_else(mms_epoch)
    };
    Timestamp {
        time: day + Duration::milliseconds(ms),
        ..Timestamp::default()
    }
}

// ---------------------------------------------------------------------------
// Data CHOICE
// ---------------------------------------------------------------------------

/// Encodes the 13-bit quality descriptor as BIT-STRING content octets: three
/// unused trailing bits, then the two significant octets.
pub fn quality_content_octets(q: &Quality) -> [u8; 3] {
    let bits = q.encode_bits();
    [3, (bits >> 8) as u8, bits as u8]
}

/// Encodes an application value as an MMS `Data` CHOICE TLV, appending to
/// `dst` (Go `EncodeData` / `encodeValue`).
pub fn encode_data(dst: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Bool(b) => ber::tlv(dst, tag::BOOLEAN, &[u8::from(*b)]),
        Value::Int(n) => ber::tlv(dst, tag::INTEGER, &ber::encode_int(*n)),
        Value::Uint(n) => ber::tlv(dst, tag::UNSIGNED, &ber::encode_uint(*n)),
        Value::Float32(f) => ber::tlv(dst, tag::FLOATING_POINT, &ber::encode_f32(*f)),
        Value::Float64(f) => ber::tlv(dst, tag::FLOATING_POINT, &ber::encode_f64(*f)),
        Value::VisibleString(s) => ber::tlv(dst, tag::VISIBLE_STRING, s.as_bytes()),
        Value::OctetString(b) => ber::tlv(dst, tag::OCTET_STRING, b),
        Value::BitString(bs) => ber::tlv(dst, tag::BIT_STRING, &bs.to_content_octets()),
        Value::RawBitString(b) => ber::tlv(dst, tag::BIT_STRING, b),
        Value::Quality(q) => ber::tlv(dst, tag::BIT_STRING, &quality_content_octets(q)),
        Value::Timestamp(t) => ber::tlv(dst, tag::UTC_TIME, &encode_utc_time(t)),
        Value::Structure(members) => {
            ber::tlv_with(dst, tag::STRUCTURE, |inner| {
                for m in members {
                    encode_data(inner, m);
                }
            });
        }
        Value::Array(elements) => {
            ber::tlv_with(dst, tag::ARRAY, |inner| {
                for e in elements {
                    encode_data(inner, e);
                }
            });
        }
        // An unresolved dataset member is written as an empty structure, the
        // placeholder the Go encoders emitted for `nil`.
        Value::Null => ber::tlv(dst, tag::STRUCTURE, &[]),
    }
}

/// Encodes one value to a fresh buffer.
pub fn encode_data_vec(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    encode_data(&mut out, value);
    out
}

/// Encodes a list of values back to back, with no enclosing TLV.
pub fn encode_data_list(values: &[Value]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in values {
        encode_data(&mut out, v);
    }
    out
}

/// Decodes a single MMS `Data` CHOICE TLV, given its tag and content
/// (Go `DecodeData` / `decodeValue`).
///
/// An unrecognised tag yields the raw content as [`Value::OctetString`], as the
/// Go default branch did.
pub fn decode_data(tag: u8, val: &[u8]) -> Result<Value, ber::BerError> {
    Ok(match tag {
        tag::BOOLEAN => Value::Bool(!val.is_empty() && val[0] != 0),
        tag::INTEGER => Value::Int(ber::decode_int(val)),
        tag::UNSIGNED => Value::Uint(ber::decode_uint(val)),
        tag::FLOATING_POINT => {
            if val.len() == 9 {
                Value::Float64(ber::decode_f64(val))
            } else {
                Value::Float32(ber::decode_f32(val))
            }
        }
        tag::VISIBLE_STRING | tag::MMS_STRING => {
            Value::VisibleString(String::from_utf8_lossy(val).into_owned())
        }
        tag::OCTET_STRING => Value::OctetString(val.to_vec()),
        tag::BIT_STRING => Value::RawBitString(val.to_vec()),
        tag::UTC_TIME => Value::Timestamp(decode_utc_time(val)),
        tag::BINARY_TIME => Value::Timestamp(decode_binary_time(val)),
        tag::BCD => Value::Int(ber::decode_int(val)),
        tag::STRUCTURE => Value::Structure(decode_data_list(val)?),
        tag::ARRAY => Value::Array(decode_data_list(val)?),
        _ => Value::OctetString(val.to_vec()),
    })
}

/// Decodes a sequence of `Data` CHOICE TLVs laid out back to back.
pub fn decode_data_list(buf: &[u8]) -> Result<Vec<Value>, ber::BerError> {
    let mut r = ber::Reader::new(buf);
    let mut out = Vec::new();
    while r.remaining() > 0 {
        let (t, v) = r.read_tlv()?;
        out.push(decode_data(t, v)?);
    }
    Ok(out)
}

/// Interprets raw BIT-STRING content octets as a [`BitString`].
///
/// A decoded bit string arrives as [`Value::RawBitString`]; this turns it into
/// the structured form when the caller knows the attribute is a bit string.
pub fn bit_string_from_value(value: &Value) -> Option<BitString> {
    match value {
        Value::BitString(bs) => Some(bs.clone()),
        Value::RawBitString(b) | Value::OctetString(b) => Some(BitString::from_content_octets(b)),
        _ => None,
    }
}

/// Interprets a decoded value as a quality descriptor.
pub fn quality_from_value(value: &Value) -> Option<Quality> {
    match value {
        Value::Quality(q) => Some(*q),
        Value::RawBitString(b) | Value::OctetString(b) if b.len() >= 3 => {
            Some(Quality::from_bits(((b[1] as u16) << 8) | b[2] as u16))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_model::{Source, Validity};

    #[test]
    fn utc_time_round_trip() {
        let ts = Timestamp {
            time: Utc.timestamp_opt(1_700_000_000, 123_456_789).unwrap(),
            leap_second_known: true,
            clock_failure: false,
            clock_not_sync: true,
            accuracy: 24,
        };
        let enc = encode_utc_time(&ts);
        let back = decode_utc_time(&enc);
        assert_eq!(back.unix_secs(), ts.unix_secs());
        assert_eq!(back.accuracy, 24);
        assert!(back.leap_second_known);
        assert!(
            back.clock_not_sync,
            "clock-not-sync must survive the round trip"
        );
        assert!(!back.clock_failure);
        // The 24-bit fraction is lossy; agreement to ~60 ns is expected.
        let delta = (back.subsec_nanos() as i64 - ts.subsec_nanos() as i64).abs();
        assert!(delta < 100, "fraction drifted by {delta} ns");
    }

    #[test]
    fn utc_time_quality_bits() {
        let ts = Timestamp {
            clock_failure: true,
            ..Timestamp::default()
        };
        assert_eq!(encode_utc_time(&ts)[7] & (1 << 6), 1 << 6);
        assert_eq!(decode_utc_time(&[0; 8]).accuracy, 0);
        // A field of the wrong length yields the default.
        assert_eq!(decode_utc_time(&[1, 2, 3]), Timestamp::default());
    }

    #[test]
    fn binary_time_round_trip() {
        let t = Utc.with_ymd_and_hms(2026, 3, 14, 15, 9, 26).unwrap();
        let enc = encode_binary_time(&t);
        let back = decode_binary_time(&enc);
        assert_eq!(back.time, t);
        assert_eq!(decode_binary_time(&[1, 2, 3]), Timestamp::default());
    }

    #[test]
    fn scalar_round_trips() {
        let cases = vec![
            Value::Bool(true),
            Value::Bool(false),
            Value::Int(-42),
            Value::Int(0),
            Value::Uint(230),
            Value::Float32(49.98),
            Value::Float64(-1.5e-10),
            Value::VisibleString("phsA".into()),
            Value::OctetString(vec![1, 2, 3]),
        ];
        for v in cases {
            let enc = encode_data_vec(&v);
            let mut r = ber::Reader::new(&enc);
            let (t, content) = r.read_tlv().unwrap();
            let back = decode_data(t, content).unwrap();
            assert_eq!(back, v, "round-trip of {v:?}");
            assert_eq!(r.remaining(), 0);
        }
    }

    #[test]
    fn quality_encodes_as_bit_string() {
        let q = Quality {
            validity: Validity::Invalid,
            failure: true,
            source: Source::Substituted,
            ..Default::default()
        };
        let enc = encode_data_vec(&Value::Quality(q));
        assert_eq!(enc[0], tag::BIT_STRING);
        let mut r = ber::Reader::new(&enc);
        let (t, content) = r.read_tlv().unwrap();
        assert_eq!(content[0], 3, "13 significant bits leave 3 unused");
        let back = decode_data(t, content).unwrap();
        assert_eq!(quality_from_value(&back), Some(q));
    }

    #[test]
    fn bit_string_round_trips_as_bit_string() {
        let bs = BitString::from_coded_enum(2);
        let enc = encode_data_vec(&Value::BitString(bs.clone()));
        let mut r = ber::Reader::new(&enc);
        let (t, content) = r.read_tlv().unwrap();
        assert_eq!(
            t,
            tag::BIT_STRING,
            "a bit string must not become an octet string"
        );
        let back = decode_data(t, content).unwrap();
        assert_eq!(bit_string_from_value(&back), Some(bs));
    }

    #[test]
    fn structures_nest() {
        let v = Value::Structure(vec![
            Value::Bool(true),
            Value::Structure(vec![Value::Float32(1.5), Value::Null]),
            Value::Uint(7),
        ]);
        let enc = encode_data_vec(&v);
        let mut r = ber::Reader::new(&enc);
        let (t, content) = r.read_tlv().unwrap();
        assert_eq!(t, tag::STRUCTURE);
        let back = decode_data(t, content).unwrap();
        // Null round-trips as an empty structure, the Go placeholder.
        assert_eq!(
            back,
            Value::Structure(vec![
                Value::Bool(true),
                Value::Structure(vec![Value::Float32(1.5), Value::Structure(vec![])]),
                Value::Uint(7),
            ])
        );
    }

    #[test]
    fn arrays_stay_arrays() {
        let v = Value::Array(vec![Value::Int(1), Value::Int(2)]);
        let enc = encode_data_vec(&v);
        let mut r = ber::Reader::new(&enc);
        let (t, content) = r.read_tlv().unwrap();
        assert_eq!(t, tag::ARRAY);
        assert_eq!(decode_data(t, content).unwrap(), v);
    }

    #[test]
    fn data_list_round_trip() {
        let values = vec![
            Value::Bool(true),
            Value::Int(-1),
            Value::VisibleString("x".into()),
        ];
        let enc = encode_data_list(&values);
        assert_eq!(decode_data_list(&enc).unwrap(), values);
    }

    #[test]
    fn unknown_tag_falls_back_to_raw_octets() {
        assert_eq!(
            decode_data(0x9F, &[0xde, 0xad]).unwrap(),
            Value::OctetString(vec![0xde, 0xad])
        );
    }

    #[test]
    fn long_structure_uses_long_form_length() {
        // 60 members of 3 bytes each exceeds the 127-byte short form.
        let v = Value::Structure((0..60).map(|i| Value::Int(i as i64)).collect());
        let enc = encode_data_vec(&v);
        let mut r = ber::Reader::new(&enc);
        let (t, content) = r.read_tlv().unwrap();
        assert_eq!(t, tag::STRUCTURE);
        assert!(content.len() > 127);
        assert_eq!(decode_data(t, content).unwrap(), v);
    }
}
