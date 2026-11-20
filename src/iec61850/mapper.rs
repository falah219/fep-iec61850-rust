//! Mapper IEC 61850 -> field Kafka: nilai (per CDC), quality, flag, reason code.
//!
//! Quality dan waktu dipakai dalam bentuk terstruktur (`Quality`, `Timestamp`) dan bukan bitmask
//! mentah. Itu penting: urutan bit quality di kabel (IEC 61850-7-3) terbalik dibanding nomor bit
//! yang dipakai libIEC61850, jadi angka seperti "INVALID = 2" hanya benar dalam satu penomoran.
//! Dengan field bernama, pertanyaannya tidak muncul lagi.

use iec61850_model::{Quality, Source, Timestamp, Validity};
use iec61850_mms::report::{opt, reason};
use iec61850_mms::typed::TypedData;
use serde_json::Value;

/// Satu bit detail quality: cara membacanya dari `Quality` dan namanya di kolom.
type DetailFlag = (fn(&Quality) -> bool, &'static str);

/// Flag detail quality, urutan tetap karena masuk ke kolom `quality_flag`.
const DETAIL_FLAGS: [DetailFlag; 11] = [
    (|q| q.overflow, "OVERFLOW"),
    (|q| q.out_of_range, "OUT_OF_RANGE"),
    (|q| q.bad_reference, "BAD_REFERENCE"),
    (|q| q.oscillatory, "OSCILLATORY"),
    (|q| q.failure, "FAILURE"),
    (|q| q.old_data, "OLD_DATA"),
    (|q| q.inconsistent, "INCONSISTENT"),
    (|q| q.inaccurate, "INACCURATE"),
    (|q| q.source == Source::Substituted, "SUBSTITUTED"),
    (|q| q.test, "TEST"),
    (|q| q.operator_blk, "OPERATOR_BLOCKED"),
];

/// Grup quality, urutan disamakan dengan FEP IEC 104:
/// INVALID > SUBSTITUTED > QUESTIONABLE > GOOD.
/// Detail yang setara NON_TOPICAL/BLOCKED/OVERFLOW di IEC 104 (OLD_DATA, OPERATOR_BLOCKED,
/// OVERFLOW) juga dihitung QUESTIONABLE.
pub fn quality_group(q: Option<&Quality>) -> &'static str {
    let Some(q) = q else { return "GOOD" };
    if q.validity == Validity::Invalid {
        "INVALID"
    } else if q.source == Source::Substituted {
        "SUBSTITUTED"
    } else if matches!(q.validity, Validity::Questionable | Validity::Reserved)
        || q.old_data
        || q.operator_blk
        || q.overflow
    {
        "QUESTIONABLE"
    } else {
        "GOOD"
    }
}

/// Flag detail dipisah `|` (format sama dengan IEC 104). Kosong = "GOOD".
pub fn quality_flag(q: Option<&Quality>, t: Option<&Timestamp>) -> String {
    let mut flags: Vec<&str> = Vec::new();
    if let Some(q) = q {
        match q.validity {
            Validity::Invalid => flags.push("INVALID"),
            Validity::Questionable => flags.push("QUESTIONABLE"),
            Validity::Good | Validity::Reserved => {}
        }
        flags.extend(DETAIL_FLAGS.iter().filter(|(get, _)| get(q)).map(|(_, n)| *n));
    }
    if t.is_some_and(|t| t.clock_failure || t.clock_not_sync) {
        flags.push("CLOCK_NOT_SYNC");
    }
    if flags.is_empty() {
        "GOOD".into()
    } else {
        flags.join("|")
    }
}

/// Reason-for-inclusion (bitmask) -> `action`. Prioritas:
/// GI > INTEGRITY > DATA_CHANGE > QUALITY_CHANGE > DATA_UPDATE.
pub fn reason_action(r: u8) -> Option<&'static str> {
    [
        (reason::GI, "GENERAL_INTERROGATION"),
        (reason::INTEGRITY, "INTEGRITY"),
        (reason::DATA_CHANGE, "DATA_CHANGE"),
        (reason::QUALITY_CHANGE, "QUALITY_CHANGE"),
        (reason::DATA_UPDATE, "DATA_UPDATE"),
    ]
    .into_iter()
    .find(|(bit, _)| r & bit != 0)
    .map(|(_, a)| a)
}

/// Urutan prioritas action (untuk menggabung beberapa anggota dataset milik satu titik).
pub fn action_rank(action: &str) -> u8 {
    match action {
        "GENERAL_INTERROGATION" => 6,
        "INTEGRITY" => 5,
        "DATA_CHANGE" => 4,
        "QUALITY_CHANGE" => 3,
        "DATA_UPDATE" => 2,
        "POLLING" => 1,
        _ => 0,
    }
}

/// Teks TrgOps (`dchg,qchg,dupd,integrity,gi`) -> bitmask. Kosong = None (tidak ditulis ke IED).
///
/// Bitmask di sini memakai penomoran `reason::` library, bukan nilai kolom DB: kolom `trg_ops`
/// berisi teks, jadi angkanya tidak pernah keluar dari proses ini.
pub fn parse_trg_ops(s: &str) -> Result<Option<u8>, String> {
    let mut bits = 0u8;
    for p in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        bits |= match p {
            "dchg" => reason::DATA_CHANGE,
            "qchg" => reason::QUALITY_CHANGE,
            "dupd" => reason::DATA_UPDATE,
            "integrity" | "period" => reason::INTEGRITY,
            "gi" => reason::GI,
            _ => return Err(format!("trg_ops tidak dikenal: {p}")),
        };
    }
    Ok((bits != 0).then_some(bits))
}

/// Bitmask TrgOps -> teks format kolom `trg_ops` (`dchg,qchg,dupd,integrity,gi`). Kebalikan `parse_trg_ops`.
pub fn trg_ops_text(bits: u8) -> String {
    [
        (reason::DATA_CHANGE, "dchg"),
        (reason::QUALITY_CHANGE, "qchg"),
        (reason::DATA_UPDATE, "dupd"),
        (reason::INTEGRITY, "integrity"),
        (reason::GI, "gi"),
    ]
    .into_iter()
    .filter(|(b, _)| bits & b != 0)
    .map(|(_, n)| n)
    .collect::<Vec<_>>()
    .join(",")
}

/// Bit OptFlds (`iec61850_mms::report::opt`, BUKAN bit libiec61850) -> nama atribut SCL `OptFields`,
/// urutan = urutan teks (sama dengan `scl::opt_flds_text`).
pub const OPT_FLDS: [(u16, &str); 9] = [
    (opt::SEQ_NUM, "seqNum"),
    (opt::TIME_STAMP, "timeStamp"),
    (opt::DATA_SET, "dataSet"),
    (opt::REASON, "reasonCode"),
    (opt::DATA_REF, "dataRef"),
    (opt::BUF_OVFL, "bufOvfl"),
    (opt::ENTRY_ID, "entryID"),
    (opt::CONF_REV, "configRef"),
    (opt::SEGMENTATION, "segmentation"),
];

/// Bitmask OptFlds -> `seqNum,timeStamp,...` (format sama dengan SCL_IMPORT). Bit tidak dikenal diabaikan.
pub fn opt_flds_text(bits: u16) -> String {
    OPT_FLDS.iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| *n).collect::<Vec<_>>().join(",")
}

pub fn float_value(v: f64) -> Value {
    serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number)
}

/// Dbpos dari bit-string 2 bit: intermediate=0, off=1, on=2, bad=3
/// (angka sama dengan DPI IEC 104).
fn dbpos(bits: &[bool]) -> i64 {
    let bit = |i: usize| i64::from(bits.get(i).copied().unwrap_or(false));
    (bit(0) << 1) | bit(1)
}

/// Nilai dari IED -> JSON, mengikuti tipe di IEC 104: boolean jadi angka 0/1, DPS jadi 0..3.
pub fn value_to_json(v: &TypedData, cdc: &str) -> Value {
    match v {
        TypedData::Boolean(b) => Value::from(i32::from(*b)),
        TypedData::Integer(i) => Value::from(*i),
        TypedData::Unsigned(u) => Value::from(*u),
        TypedData::Float32(f) => float_value(f64::from(*f)),
        TypedData::Float64(f) => float_value(*f),
        TypedData::BitString { bits, .. } if matches!(cdc, "DPS" | "DPC") => {
            Value::from(dbpos(bits))
        }
        // Bit-string lain (mis. Tcmd, stVal ENS berbasis bit) jadi angka.
        TypedData::BitString { bits, .. } => Value::from(bits_as_integer(bits)),
        TypedData::Bcd(i) => Value::from(*i),
        _ => Value::Null,
    }
}

/// Bit-string sebagai bilangan, bit pertama di kabel adalah bit paling berarti
/// (sama dengan `MmsValue_getBitStringAsInteger`).
fn bits_as_integer(bits: &[bool]) -> i64 {
    bits.iter().fold(0i64, |acc, b| (acc << 1) | i64::from(*b))
}

/// Quality dari atribut `q`.
pub fn value_quality(v: &TypedData) -> Option<Quality> {
    match v {
        TypedData::BitString { bits, .. } => Some(Quality::from_bits(pack_bits(bits))),
        _ => None,
    }
}

/// Bit quality dari kabel -> u16 dengan bit pertama di posisi 15, bentuk yang
/// dipakai `Quality::from_bits`.
fn pack_bits(bits: &[bool]) -> u16 {
    bits.iter()
        .take(16)
        .enumerate()
        .fold(0u16, |acc, (i, b)| {
            if *b {
                acc | 1 << (15 - i)
            } else {
                acc
            }
        })
}

/// Waktu dari atribut `t`. Waktu 0 (1970) dianggap tidak ada, sama seperti
/// sebelumnya: IED yang belum punya jam mengirim epoch.
pub fn value_time(v: &TypedData) -> Option<Timestamp> {
    let t = match v {
        TypedData::UtcTime(t) | TypedData::BinaryTime(t) => *t,
        _ => return None,
    };
    (t.time.timestamp_millis() > 0).then_some(t)
}

/// Waktu dalam ms epoch UTC.
pub fn time_ms(t: &Timestamp) -> i64 {
    t.unix_ms()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(f: impl FnOnce(&mut Quality)) -> Quality {
        let mut q = Quality::good();
        f(&mut q);
        q
    }

    #[test]
    fn grup_quality() {
        assert_eq!(quality_group(None), "GOOD");
        assert_eq!(quality_group(Some(&Quality::good())), "GOOD");
        assert_eq!(
            quality_group(Some(&q(|q| q.validity = Validity::Invalid))),
            "INVALID"
        );
        assert_eq!(
            quality_group(Some(&q(|q| q.validity = Validity::Questionable))),
            "QUESTIONABLE"
        );
        assert_eq!(
            quality_group(Some(&q(|q| q.source = Source::Substituted))),
            "SUBSTITUTED"
        );
        // INVALID menang atas SUBSTITUTED.
        assert_eq!(
            quality_group(Some(&q(|q| {
                q.validity = Validity::Invalid;
                q.source = Source::Substituted;
            }))),
            "INVALID"
        );
        // Urutan IEC 104: SUBSTITUTED di atas QUESTIONABLE.
        assert_eq!(
            quality_group(Some(&q(|q| {
                q.validity = Validity::Questionable;
                q.source = Source::Substituted;
            }))),
            "SUBSTITUTED"
        );
        assert_eq!(
            quality_group(Some(&q(|q| q.old_data = true))),
            "QUESTIONABLE"
        );
        assert_eq!(
            quality_group(Some(&q(|q| q.operator_blk = true))),
            "QUESTIONABLE"
        );
        assert_eq!(quality_group(Some(&q(|q| q.test = true))), "GOOD");
    }

    #[test]
    fn flag_quality() {
        let good_time = Timestamp::now();
        assert_eq!(quality_flag(None, None), "GOOD");
        assert_eq!(quality_flag(Some(&Quality::good()), Some(&good_time)), "GOOD");
        assert_eq!(
            quality_flag(
                Some(&q(|q| {
                    q.validity = Validity::Invalid;
                    q.failure = true;
                })),
                None
            ),
            "INVALID|FAILURE"
        );
        assert_eq!(
            quality_flag(
                Some(&q(|q| {
                    q.source = Source::Substituted;
                    q.test = true;
                })),
                None
            ),
            "SUBSTITUTED|TEST"
        );
        let unsynced = Timestamp {
            clock_not_sync: true,
            ..Timestamp::now()
        };
        assert_eq!(
            quality_flag(Some(&Quality::good()), Some(&unsynced)),
            "CLOCK_NOT_SYNC"
        );
        let failed_clock = Timestamp {
            clock_failure: true,
            ..Timestamp::now()
        };
        assert_eq!(
            quality_flag(
                Some(&q(|q| {
                    q.validity = Validity::Questionable;
                    q.old_data = true;
                })),
                Some(&failed_clock)
            ),
            "QUESTIONABLE|OLD_DATA|CLOCK_NOT_SYNC"
        );
    }

    #[test]
    fn quality_dari_bit_kabel() {
        // Bit kabel: dua bit pertama validity. "01" = invalid.
        let invalid = value_quality(&TypedData::BitString {
            raw: vec![],
            bits: vec![false, true],
        })
        .expect("bit-string adalah quality");
        assert_eq!(invalid.validity, Validity::Invalid);
        // "11" = questionable.
        let questionable = value_quality(&TypedData::BitString {
            raw: vec![],
            bits: vec![true, true],
        })
        .unwrap();
        assert_eq!(questionable.validity, Validity::Questionable);
        // Bit 10 = source substituted.
        let mut bits = vec![false; 13];
        bits[10] = true;
        let subst = value_quality(&TypedData::BitString {
            raw: vec![],
            bits,
        })
        .unwrap();
        assert_eq!(subst.source, Source::Substituted);
        assert_eq!(quality_group(Some(&subst)), "SUBSTITUTED");
        // Yang bukan bit-string bukan quality.
        assert!(value_quality(&TypedData::Boolean(true)).is_none());
    }

    #[test]
    fn nilai_ke_json() {
        assert_eq!(value_to_json(&TypedData::Boolean(true), "SPS"), Value::from(1));
        assert_eq!(value_to_json(&TypedData::Boolean(false), "SPS"), Value::from(0));
        assert_eq!(value_to_json(&TypedData::Integer(-7), "INS"), Value::from(-7));
        assert_eq!(value_to_json(&TypedData::Unsigned(9), "INS"), Value::from(9u64));
        assert_eq!(
            value_to_json(&TypedData::Float32(12.5), "MV"),
            Value::from(12.5)
        );
        // Dbpos: off = "01" = 1, on = "10" = 2.
        let dbpos_off = TypedData::BitString {
            raw: vec![],
            bits: vec![false, true],
        };
        let dbpos_on = TypedData::BitString {
            raw: vec![],
            bits: vec![true, false],
        };
        assert_eq!(value_to_json(&dbpos_off, "DPS"), Value::from(1));
        assert_eq!(value_to_json(&dbpos_on, "DPC"), Value::from(2));
        // CDC lain: bit-string jadi angka, bit pertama paling berarti.
        assert_eq!(value_to_json(&dbpos_on, "ENS"), Value::from(2));
        // Float NaN tidak bisa jadi JSON.
        assert_eq!(value_to_json(&TypedData::Float32(f32::NAN), "MV"), Value::Null);
        assert_eq!(
            value_to_json(&TypedData::VisibleString("x".into()), "SPS"),
            Value::Null
        );
    }

    #[test]
    fn waktu_dari_atribut() {
        let now = Timestamp::now();
        assert_eq!(
            value_time(&TypedData::UtcTime(now)).map(|t| time_ms(&t)),
            Some(time_ms(&now))
        );
        // Epoch = IED belum punya jam.
        assert!(value_time(&TypedData::UtcTime(Timestamp::default())).is_none());
        assert!(value_time(&TypedData::Boolean(true)).is_none());
    }

    #[test]
    fn reason_ke_action() {
        assert_eq!(reason_action(0), None);
        assert_eq!(reason_action(reason::DATA_CHANGE), Some("DATA_CHANGE"));
        assert_eq!(reason_action(reason::QUALITY_CHANGE), Some("QUALITY_CHANGE"));
        assert_eq!(reason_action(reason::DATA_UPDATE), Some("DATA_UPDATE"));
        assert_eq!(reason_action(reason::INTEGRITY), Some("INTEGRITY"));
        // GI menang atas yang lain.
        assert_eq!(
            reason_action(reason::GI | reason::DATA_CHANGE),
            Some("GENERAL_INTERROGATION")
        );
        assert_eq!(reason_action(reason::APPLICATION), None);
        assert!(action_rank("GENERAL_INTERROGATION") > action_rank("DATA_CHANGE"));
        assert!(action_rank("DATA_CHANGE") > action_rank("QUALITY_CHANGE"));
    }

    #[test]
    fn trg_ops() {
        let want = reason::DATA_CHANGE | reason::QUALITY_CHANGE | reason::INTEGRITY | reason::GI;
        assert_eq!(parse_trg_ops("dchg,qchg,integrity,gi"), Ok(Some(want)));
        assert_eq!(parse_trg_ops(""), Ok(None));
        assert_eq!(parse_trg_ops("  dchg , gi "), Ok(Some(reason::DATA_CHANGE | reason::GI)));
        assert!(parse_trg_ops("xyz").is_err());
        // "period" adalah nama lain integrity.
        assert_eq!(parse_trg_ops("period"), Ok(Some(reason::INTEGRITY)));
        assert_eq!(trg_ops_text(want), "dchg,qchg,integrity,gi");
        assert_eq!(trg_ops_text(0), "");
        // Teks DB bertahan lewat dua arah.
        for s in ["dchg", "dchg,qchg,dupd,integrity,gi", "qchg,gi", ""] {
            let bits = parse_trg_ops(s).unwrap().unwrap_or(0);
            assert_eq!(trg_ops_text(bits), s, "bolak-balik {s:?}");
        }
    }

    #[test]
    fn opt_flds() {
        use opt::{CONF_REV, DATA_SET, ENTRY_ID, REASON, SEQ_NUM, TIME_STAMP};
        assert_eq!(opt_flds_text(0), "");
        assert_eq!(opt_flds_text(TIME_STAMP), "timeStamp");
        // sama dengan string SCL di test scl.rs (katalog_cid_satu_ied)
        let scl = SEQ_NUM | TIME_STAMP | DATA_SET | REASON | ENTRY_ID | CONF_REV;
        assert_eq!(opt_flds_text(scl), "seqNum,timeStamp,dataSet,reasonCode,entryID,configRef");
        // urutan tetap walau bit diurutkan lain; bit 0 (reserved) dan bit tak dikenal diabaikan
        assert_eq!(opt_flds_text(0x3FF | 1 << 10), "seqNum,timeStamp,dataSet,reasonCode,dataRef,bufOvfl,entryID,configRef,segmentation");
        assert_eq!(opt_flds_text(1), "");
        assert_eq!(opt_flds_text(u16::MAX).split(',').count(), OPT_FLDS.len());
    }
}
