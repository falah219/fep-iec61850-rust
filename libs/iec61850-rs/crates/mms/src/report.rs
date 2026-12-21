//! IEC 61850 reports (BRCB/URCB), information reports and `LastApplError`.
//!
//! Ported from `pkg/mms/report.go`.

use iec61850_ber as ber;
use iec61850_data as data;
use iec61850_model::{AddCause, Timestamp, Value};

use crate::pdu::tag as pdu_tag;
use crate::typed::{bit_string_field, decode_bit_string, TypedData};
use crate::{MmsError, Result};

/// Reason-for-inclusion bits (IEC 61850-7-2 §17, `TrgOps` / `ReasonCode`).
pub mod reason {
    /// Periodic integrity report.
    pub const INTEGRITY: u8 = 0x02;
    /// Data change (`dchg`).
    pub const DATA_CHANGE: u8 = 0x04;
    /// Quality change (`qchg`).
    pub const QUALITY_CHANGE: u8 = 0x08;
    /// Data update (`dupd`).
    pub const DATA_UPDATE: u8 = 0x10;
    /// General interrogation.
    pub const GI: u8 = 0x20;
    /// Application trigger (`ReasonCode` bit 6).
    pub const APPLICATION: u8 = 0x40;
}

/// `OptFlds` bits (IEC 61850-8-1 §17.2): bit `i` of the `OptFlds` bit string
/// is set when `opt_flds & (1 << i) != 0`.
pub mod opt {
    /// Sequence number.
    pub const SEQ_NUM: u16 = 1 << 1;
    /// Report time stamp.
    pub const TIME_STAMP: u16 = 1 << 2;
    /// Reason for inclusion.
    pub const REASON: u16 = 1 << 3;
    /// Data set name.
    pub const DATA_SET: u16 = 1 << 4;
    /// Data reference.
    pub const DATA_REF: u16 = 1 << 5;
    /// Buffer overflow.
    pub const BUF_OVFL: u16 = 1 << 6;
    /// Entry identifier.
    pub const ENTRY_ID: u16 = 1 << 7;
    /// Configuration revision.
    pub const CONF_REV: u16 = 1 << 8;
    /// Segmentation.
    pub const SEGMENTATION: u16 = 1 << 9;
}

/// Maps library reason bits to `ReasonCode` bit positions
/// (Go `reasonWire`).
const REASON_WIRE: [(u8, usize); 5] = [
    (reason::DATA_CHANGE, 1),
    (reason::QUALITY_CHANGE, 2),
    (reason::DATA_UPDATE, 3),
    (reason::INTEGRITY, 4),
    (reason::GI, 5),
];

/// Encodes a reason-for-inclusion bit string (Go `encodeReason`).
pub fn encode_reason(r: u8) -> Vec<u8> {
    let mut bits = vec![false; 7];
    for (lib, bit) in REASON_WIRE {
        if r & lib != 0 {
            bits[bit] = true;
        }
    }
    if r & reason::APPLICATION != 0 {
        bits[6] = true;
    }
    bit_string_field(&bits)
}

/// Decodes a reason-for-inclusion bit string (Go `decodeReason`).
pub fn decode_reason(raw: &[u8]) -> u8 {
    let bits = decode_bit_string(raw);
    let mut r = 0u8;
    for (lib, bit) in REASON_WIRE {
        if bits.get(bit).copied().unwrap_or(false) {
            r |= lib;
        }
    }
    if bits.get(6).copied().unwrap_or(false) {
        r |= reason::APPLICATION;
    }
    r
}

/// Expands `OptFlds` to the 10-bit wire bit string (Go `optFldsBits`).
pub fn opt_flds_bits(v: u16) -> Vec<bool> {
    (0..10).map(|i| v & (1 << i) != 0).collect()
}

/// Packs a wire bit string back into `OptFlds` (Go `optFldsFromBits`).
pub fn opt_flds_from_bits(b: &[bool]) -> u16 {
    let mut v = 0u16;
    for (i, &set) in b.iter().enumerate().take(16) {
        if set {
            v |= 1 << i;
        }
    }
    v
}

/// A decoded IEC 61850 report delivered from a BRCB/URCB.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// Report identifier.
    pub rpt_id: String,
    /// Which optional fields are present; see the [`opt`] constants.
    pub opt_flds: u16,
    /// Sequence number.
    pub seq_num: u32,
    /// Time of entry.
    pub time_of_entry: Timestamp,
    /// Dataset name.
    pub data_set: String,
    /// Whether the buffer overflowed.
    pub buf_ovfl: bool,
    /// Entry identifier.
    pub entry_id: Vec<u8>,
    /// Configuration revision.
    pub conf_rev: u32,
    /// Sub-sequence number, when segmented.
    pub sub_seq_num: u32,
    /// Whether more segments follow.
    pub more_seg_flw: bool,
    /// `inclusion[i]` is true when dataset member `i` is present.
    pub inclusion: Vec<bool>,
    /// Member references when [`opt::DATA_REF`] is set, aligned with `values`.
    pub data_refs: Vec<String>,
    /// The included members, in dataset order, aligned with the set bits of
    /// `inclusion`.
    pub values: Vec<Value>,
    /// The same members with their MMS wire types, aligned with `values`.
    pub typed: Vec<TypedData>,
    /// Reason-for-inclusion code per included member, aligned with `values`.
    pub reasons: Vec<u8>,
}

impl Report {
    /// Number of included members.
    pub fn included_count(&self) -> usize {
        self.inclusion.iter().filter(|b| **b).count()
    }

    /// Reports whether an optional field is present.
    pub fn has(&self, opt_bit: u16) -> bool {
        self.opt_flds & opt_bit != 0
    }

    /// Returns the value of the member at `data_ref`, when data references are
    /// included.
    pub fn value_of(&self, data_ref: &str) -> Option<&Value> {
        let i = self.data_refs.iter().position(|r| r == data_ref)?;
        self.values.get(i)
    }

    /// The members this report carries, as `(member index, value, reason)`.
    ///
    /// The index is the member's position in the *dataset*, which is what a
    /// client needs to know what the value refers to. `inclusion` is over
    /// every dataset member while the values are only the included ones, so
    /// indexing the values by dataset position would silently pair values with
    /// the wrong members on any partial report — which is every data-change
    /// report. This pairs them correctly.
    ///
    /// The reason is `0` when the device did not include reasons.
    pub fn included(&self) -> impl Iterator<Item = (usize, &TypedData, u8)> + '_ {
        self.inclusion
            .iter()
            .enumerate()
            .filter(|(_, inc)| **inc)
            .zip(self.typed.iter())
            .enumerate()
            .map(move |(pos, ((member, _), value))| {
                (member, value, self.reasons.get(pos).copied().unwrap_or(0))
            })
    }

    /// The union of every included member's reason for inclusion.
    pub fn reason_mask(&self) -> u8 {
        self.reasons.iter().fold(0, |acc, r| acc | r)
    }

    /// The time the device buffered this entry, or `None` when it sent no
    /// time stamp (or an epoch one, which means its clock is unset).
    pub fn entry_time(&self) -> Option<Timestamp> {
        (self.has(opt::TIME_STAMP) && self.time_of_entry.time.timestamp_millis() > 0)
            .then_some(self.time_of_entry)
    }
}

/// The IEC 61850-8-1 §20.2 control error report a server sends, as an
/// information report, when a control service is rejected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LastApplError {
    /// The control object, e.g. `IED1LD0/XCBR1$CO$Pos$Oper`.
    pub cntrl_obj: String,
    /// 0 none, 1 unknown, 2 timeout-test-not-ok, 3 operator-test-not-ok.
    pub error: i32,
    /// Originator category.
    pub or_cat: i32,
    /// Originator identity.
    pub or_ident: Vec<u8>,
    /// Control sequence number.
    pub ctl_num: u32,
    /// The additional cause.
    pub add_cause: AddCause,
}

/// A generic unsolicited MMS information report: anything other than an
/// IEC 61850 `RPT` report, such as `LastApplError` or `CommandTermination`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InformationReport {
    /// Variable names in the access specification.
    pub names: Vec<String>,
    /// The successful members of the `listOfAccessResult`.
    pub values: Vec<TypedData>,
}

impl InformationReport {
    /// Returns the value carried under a given variable name.
    pub fn value_of(&self, name: &str) -> Option<&TypedData> {
        let i = self.names.iter().position(|n| n == name)?;
        self.values.get(i)
    }
}

/// One raw element of an information report's `listOfAccessResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawField {
    /// The Data CHOICE tag.
    pub tag: u8,
    /// The content octets.
    pub val: Vec<u8>,
}

/// Encodes an unsolicited report as an MMS unconfirmed-PDU carrying an
/// information report with variable list name `RPT`, laid out per
/// IEC 61850-8-1 §17.2.3.2 according to `OptFlds`
/// (Go `buildInformationReport`).
pub fn build_information_report(rep: &Report) -> Vec<u8> {
    use data::tag as t;
    let mut results = Vec::new();
    let o = rep.opt_flds;

    ber::tlv(&mut results, t::VISIBLE_STRING, rep.rpt_id.as_bytes());
    ber::tlv(
        &mut results,
        t::BIT_STRING,
        &bit_string_field(&opt_flds_bits(o)),
    );
    if o & opt::SEQ_NUM != 0 {
        ber::tlv(
            &mut results,
            t::UNSIGNED,
            &ber::encode_uint(rep.seq_num as u64),
        );
    }
    if o & opt::TIME_STAMP != 0 {
        ber::tlv(
            &mut results,
            t::BINARY_TIME,
            &data::encode_binary_time(&rep.time_of_entry.time),
        );
    }
    if o & opt::DATA_SET != 0 {
        ber::tlv(&mut results, t::VISIBLE_STRING, rep.data_set.as_bytes());
    }
    if o & opt::BUF_OVFL != 0 {
        ber::tlv(&mut results, t::BOOLEAN, &[u8::from(rep.buf_ovfl)]);
    }
    if o & opt::ENTRY_ID != 0 {
        let zero = [0u8; 8];
        let id: &[u8] = if rep.entry_id.len() == 8 {
            &rep.entry_id
        } else {
            &zero
        };
        ber::tlv(&mut results, t::OCTET_STRING, id);
    }
    if o & opt::CONF_REV != 0 {
        ber::tlv(
            &mut results,
            t::UNSIGNED,
            &ber::encode_uint(rep.conf_rev as u64),
        );
    }
    if o & opt::SEGMENTATION != 0 {
        ber::tlv(
            &mut results,
            t::UNSIGNED,
            &ber::encode_uint(rep.sub_seq_num as u64),
        );
        ber::tlv(&mut results, t::BOOLEAN, &[u8::from(rep.more_seg_flw)]);
    }
    ber::tlv(
        &mut results,
        t::BIT_STRING,
        &bit_string_field(&rep.inclusion),
    );
    if o & opt::DATA_REF != 0 {
        for r in &rep.data_refs {
            ber::tlv(&mut results, t::VISIBLE_STRING, r.as_bytes());
        }
    }
    for v in &rep.values {
        data::encode_data(&mut results, v);
    }
    if o & opt::REASON != 0 {
        for r in &rep.reasons {
            ber::tlv(&mut results, t::BIT_STRING, &encode_reason(*r));
        }
    }

    // [0] IMPLICIT SEQUENCE OF AccessResult
    let list_of_access_result = ber::tlv_vec(0xA0, &results);
    // variableAccessSpecification: variableListName [1] { vmd-specific [0] "RPT" }
    let mut info = ber::tlv_vec(0xA1, &ber::tlv_vec(0x80, b"RPT"));
    info.extend_from_slice(&list_of_access_result);
    let body = ber::tlv_vec(0xA0, &info); // informationReport [0]
    ber::tlv_vec(pdu_tag::UNCONFIRMED, &body)
}

/// Encodes an information report over a `listOfVariable` with one vmd-specific
/// variable name and one already-encoded Data value
/// (Go `buildInfoReportNamed`).
pub fn build_info_report_named(name: &str, encoded_data: &[u8]) -> Vec<u8> {
    let vmd_name = ber::tlv_vec(0x80, name.as_bytes());
    let spec_inner = ber::tlv_vec(0x30, &ber::tlv_vec(0xA0, &vmd_name));
    let mut info = ber::tlv_vec(0xA0, &spec_inner);
    info.extend_from_slice(&ber::tlv_vec(0xA0, encoded_data));
    ber::tlv_vec(pdu_tag::UNCONFIRMED, &ber::tlv_vec(0xA0, &info))
}

/// Gathers every primitive VisibleString-like identifier in a
/// `variableAccessSpecification`, recursively (Go `collectIdentifiers`).
pub fn collect_identifiers(b: &[u8], out: &mut Vec<String>) {
    let mut r = ber::Reader::new(b);
    while r.remaining() > 0 {
        let Ok((t, v)) = r.read_tlv() else {
            return;
        };
        if t & 0x20 != 0 {
            // constructed
            collect_identifiers(v, out);
            continue;
        }
        if t == 0x80 || t == 0x1A {
            out.push(String::from_utf8_lossy(v).into_owned());
        }
    }
}

/// Returns the variable names and the raw access-result TLVs of an
/// information report body (Go `splitInformationReport`).
pub fn split_information_report(body: &[u8]) -> Result<(Vec<String>, Vec<RawField>)> {
    let mut r = ber::Reader::new(body);
    let (tag, content) = r.read_tlv()?; // informationReport [0]
    if tag != 0xA0 {
        return Err(MmsError::Protocol(format!(
            "unexpected unconfirmed service 0x{tag:02x}"
        )));
    }
    let mut cr = ber::Reader::new(content);
    let (_, spec) = cr.read_tlv()?;
    let mut names = Vec::new();
    collect_identifiers(spec, &mut names);

    let (lt, lv) = cr.read_tlv()?;
    if lt != 0xA0 {
        return Err(MmsError::Protocol(format!(
            "expected listOfAccessResult, got 0x{lt:02x}"
        )));
    }
    let mut fields = Vec::new();
    let mut lr = ber::Reader::new(lv);
    while lr.remaining() > 0 {
        let (t, v) = lr.read_tlv()?;
        fields.push(RawField {
            tag: t,
            val: v.to_vec(),
        });
    }
    Ok((names, fields))
}

/// Decodes the unconfirmed-PDU body of an IEC 61850 report, honouring
/// `OptFlds` to locate the optional header fields
/// (Go `parseInformationReport`).
pub fn parse_information_report(body: &[u8]) -> Result<Report> {
    let (_, fields) = split_information_report(body)?;
    parse_report_fields(&fields)
}

/// Decodes a report from its already-split access-result fields
/// (Go `parseReportFields`).
pub fn parse_report_fields(fields: &[RawField]) -> Result<Report> {
    if fields.len() < 3 {
        return Err(MmsError::Protocol(format!(
            "report has {} fields, need >=3",
            fields.len()
        )));
    }
    let mut rep = Report {
        rpt_id: String::from_utf8_lossy(&fields[0].val).into_owned(),
        opt_flds: opt_flds_from_bits(&decode_bit_string(&fields[1].val)),
        ..Default::default()
    };
    let o = rep.opt_flds;
    let mut idx = 2usize;
    let mut next = || -> Option<&RawField> {
        let f = fields.get(idx);
        if f.is_some() {
            idx += 1;
        }
        f
    };

    if o & opt::SEQ_NUM != 0 {
        if let Some(f) = next() {
            rep.seq_num = ber::decode_uint(&f.val) as u32;
        }
    }
    if o & opt::TIME_STAMP != 0 {
        if let Some(f) = next() {
            rep.time_of_entry = if f.tag == data::tag::UTC_TIME {
                data::decode_utc_time(&f.val)
            } else {
                data::decode_binary_time(&f.val)
            };
        }
    }
    if o & opt::DATA_SET != 0 {
        if let Some(f) = next() {
            rep.data_set = String::from_utf8_lossy(&f.val).into_owned();
        }
    }
    if o & opt::BUF_OVFL != 0 {
        if let Some(f) = next() {
            rep.buf_ovfl = !f.val.is_empty() && f.val[0] != 0;
        }
    }
    if o & opt::ENTRY_ID != 0 {
        if let Some(f) = next() {
            rep.entry_id = f.val.clone();
        }
    }
    if o & opt::CONF_REV != 0 {
        if let Some(f) = next() {
            rep.conf_rev = ber::decode_uint(&f.val) as u32;
        }
    }
    if o & opt::SEGMENTATION != 0 {
        if let Some(f) = next() {
            rep.sub_seq_num = ber::decode_uint(&f.val) as u32;
        }
        if let Some(f) = next() {
            rep.more_seg_flw = !f.val.is_empty() && f.val[0] != 0;
        }
    }

    let Some(inc) = next() else {
        return Err(MmsError::Protocol(
            "report missing inclusion bitstring".into(),
        ));
    };
    rep.inclusion = decode_bit_string(&inc.val);
    let n = rep.inclusion.iter().filter(|b| **b).count();

    if o & opt::DATA_REF != 0 {
        for _ in 0..n {
            if let Some(f) = next() {
                rep.data_refs
                    .push(String::from_utf8_lossy(&f.val).into_owned());
            }
        }
    }
    for _ in 0..n {
        let Some(f) = next() else { break };
        let td = TypedData::decode(f.tag, &f.val)?;
        rep.values.push(td.plain());
        rep.typed.push(td);
    }
    if o & opt::REASON != 0 {
        for _ in 0..n {
            if let Some(f) = next() {
                rep.reasons.push(decode_reason(&f.val));
            }
        }
    }
    Ok(rep)
}

/// Decodes a `LastApplError` structure value (Go `parseLastApplError`).
pub fn parse_last_appl_error(td: &TypedData) -> Option<LastApplError> {
    let c = match td {
        TypedData::Structure(c) if c.len() >= 5 => c,
        _ => return None,
    };
    let mut e = LastApplError {
        cntrl_obj: c[0].as_str().unwrap_or_default().to_string(),
        error: c[1].as_i64().unwrap_or(0) as i32,
        ..Default::default()
    };
    let origin = c[2].children();
    if origin.len() >= 2 {
        e.or_cat = origin[0].as_i64().unwrap_or(0) as i32;
        e.or_ident = origin[1].as_bytes().unwrap_or_default().to_vec();
    }
    e.ctl_num = c[3].as_i64().unwrap_or(0) as u32;
    // The wire uses the IEC 61850-7-2 AddCause numbering.
    e.add_cause = AddCause::from_standard(c[4].as_i64().unwrap_or(0) as i32);
    Some(e)
}

/// Encodes a `LastApplError` structure as MMS Data
/// (Go `encodeLastApplError`).
pub fn encode_last_appl_error(e: &LastApplError) -> Vec<u8> {
    use data::tag as t;
    let mut inner = Vec::new();
    ber::tlv(&mut inner, t::VISIBLE_STRING, e.cntrl_obj.as_bytes());
    ber::tlv(&mut inner, t::INTEGER, &ber::encode_int(e.error as i64));
    let mut origin = Vec::new();
    ber::tlv(&mut origin, t::INTEGER, &ber::encode_int(e.or_cat as i64));
    ber::tlv(&mut origin, t::OCTET_STRING, &e.or_ident);
    ber::tlv(&mut inner, t::STRUCTURE, &origin);
    ber::tlv(&mut inner, t::UNSIGNED, &ber::encode_uint(e.ctl_num as u64));
    ber::tlv(
        &mut inner,
        t::INTEGER,
        &ber::encode_int(e.add_cause.standard() as i64),
    );
    ber::tlv_vec(t::STRUCTURE, &inner)
}

#[cfg(test)]
mod included_tests {
    use super::*;

    /// A device may type `error`, `ctlNum` and `addCause` as INTEGER or as
    /// UNSIGNED; both are accepted.
    ///
    /// This is observed in the field, not a hypothetical: a client that only
    /// accepts one of the two discards the other device's LastApplError and
    /// reports a control failure with no cause at all.
    #[test]
    fn last_appl_error_accepts_integer_and_unsigned_fields() {
        let origin = TypedData::Structure(vec![
            TypedData::Integer(2),
            TypedData::OctetString(b"operator".to_vec()),
        ]);
        let signed = TypedData::Structure(vec![
            TypedData::VisibleString("LD/XCBR1$CO$Pos$Oper".into()),
            TypedData::Integer(1),
            origin.clone(),
            TypedData::Integer(7),
            TypedData::Integer(i64::from(AddCause::BlockedByInterlocking.standard())),
        ]);
        let unsigned = TypedData::Structure(vec![
            TypedData::VisibleString("LD/XCBR1$CO$Pos$Oper".into()),
            TypedData::Unsigned(1),
            origin,
            TypedData::Unsigned(7),
            TypedData::Unsigned(AddCause::BlockedByInterlocking.standard() as u64),
        ]);

        let a = parse_last_appl_error(&signed).expect("signed fields");
        let b = parse_last_appl_error(&unsigned).expect("unsigned fields");
        assert_eq!(a, b, "the two typings must decode identically");
        assert_eq!(a.ctl_num, 7);
        assert_eq!(a.error, 1);
        assert_eq!(a.add_cause, AddCause::BlockedByInterlocking);
        assert_eq!(a.or_cat, 2);
        assert_eq!(a.or_ident, b"operator");

        // Too few members is not a LastApplError.
        assert!(
            parse_last_appl_error(&TypedData::Structure(vec![TypedData::Integer(1)])).is_none()
        );
        assert!(parse_last_appl_error(&TypedData::Boolean(true)).is_none());
    }

    /// A partial report pairs each value with the dataset member it came
    /// from, not with its own position among the values.
    #[test]
    fn included_members_keep_their_dataset_positions() {
        let rep = Report {
            // Five dataset members; the device sent the 2nd and the 5th.
            inclusion: vec![false, true, false, false, true],
            typed: vec![TypedData::Integer(20), TypedData::Integer(50)],
            reasons: vec![reason::DATA_CHANGE, reason::QUALITY_CHANGE],
            ..Default::default()
        };
        let got: Vec<(usize, i64, u8)> = rep
            .included()
            .map(|(i, v, r)| (i, v.as_i64().unwrap_or(-1), r))
            .collect();
        assert_eq!(
            got,
            vec![
                (1, 20, reason::DATA_CHANGE),
                (4, 50, reason::QUALITY_CHANGE)
            ]
        );
        assert_eq!(rep.included_count(), 2);
        assert_eq!(
            rep.reason_mask(),
            reason::DATA_CHANGE | reason::QUALITY_CHANGE
        );
    }

    #[test]
    fn a_report_without_reasons_yields_zero() {
        let rep = Report {
            inclusion: vec![true, true],
            typed: vec![TypedData::Boolean(true), TypedData::Boolean(false)],
            reasons: Vec::new(),
            ..Default::default()
        };
        let got: Vec<(usize, u8)> = rep.included().map(|(i, _, r)| (i, r)).collect();
        assert_eq!(got, vec![(0, 0), (1, 0)]);
        assert_eq!(rep.reason_mask(), 0);
    }

    /// A device that sends fewer values than its inclusion bits claims must
    /// not make a client read past them.
    #[test]
    fn fewer_values_than_inclusion_bits_is_truncated_not_misaligned() {
        let rep = Report {
            inclusion: vec![true, true, true],
            typed: vec![TypedData::Integer(1)],
            reasons: vec![reason::GI],
            ..Default::default()
        };
        let got: Vec<usize> = rep.included().map(|(i, _, _)| i).collect();
        assert_eq!(got, vec![0], "only the value actually present is paired");
    }

    #[test]
    fn an_entry_time_is_only_reported_when_the_device_sent_one() {
        let now = Timestamp::now();
        let with = Report {
            opt_flds: opt::TIME_STAMP,
            time_of_entry: now,
            ..Default::default()
        };
        assert_eq!(with.entry_time().map(|t| t.time), Some(now.time));

        // Field not advertised.
        let without = Report {
            time_of_entry: now,
            ..Default::default()
        };
        assert_eq!(without.entry_time(), None);

        // Advertised but the device's clock is unset.
        let epoch = Report {
            opt_flds: opt::TIME_STAMP,
            time_of_entry: Timestamp::default(),
            ..Default::default()
        };
        assert_eq!(epoch.entry_time(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdu::Envelope;

    fn sample_report() -> Report {
        Report {
            rpt_id: "IED1LD0/LLN0$BR$brcb01".into(),
            opt_flds: opt::SEQ_NUM
                | opt::TIME_STAMP
                | opt::DATA_SET
                | opt::REASON
                | opt::DATA_REF
                | opt::CONF_REV
                | opt::ENTRY_ID,
            seq_num: 42,
            time_of_entry: Timestamp::now(),
            data_set: "IED1LD0/LLN0$AnalogValues".into(),
            entry_id: vec![1, 2, 3, 4, 5, 6, 7, 8],
            conf_rev: 1,
            inclusion: vec![true, false, true],
            data_refs: vec![
                "IED1LD0/MMXU1$MX$Hz$mag$f".into(),
                "IED1LD0/XCBR1$ST$Pos$stVal".into(),
            ],
            values: vec![Value::Float32(49.98), Value::Int(2)],
            reasons: vec![reason::DATA_CHANGE, reason::GI],
            ..Default::default()
        }
    }

    #[test]
    fn report_round_trip() {
        let rep = sample_report();
        let pdu = build_information_report(&rep);
        let env = Envelope::decode(&pdu).expect("decode");
        assert_eq!(env.tag, pdu_tag::UNCONFIRMED);

        let got = parse_information_report(&env.raw).expect("parse");
        assert_eq!(got.rpt_id, rep.rpt_id);
        assert_eq!(got.opt_flds, rep.opt_flds);
        assert_eq!(got.seq_num, 42);
        assert_eq!(got.data_set, rep.data_set);
        assert_eq!(got.conf_rev, 1);
        assert_eq!(got.entry_id, rep.entry_id);
        assert_eq!(got.inclusion, rep.inclusion);
        assert_eq!(got.included_count(), 2);
        assert_eq!(got.data_refs, rep.data_refs);
        assert_eq!(got.values, rep.values);
        assert_eq!(got.reasons, rep.reasons);
        assert_eq!(got.typed.len(), 2);
        assert_eq!(
            got.value_of("IED1LD0/XCBR1$ST$Pos$stVal"),
            Some(&Value::Int(2))
        );
        // The time of entry survives to millisecond precision.
        assert_eq!(
            got.time_of_entry.time.timestamp_millis(),
            rep.time_of_entry.time.timestamp_millis()
        );
    }

    #[test]
    fn minimal_report_round_trip() {
        // Only the mandatory fields: rptID, OptFlds, inclusion.
        let rep = Report {
            rpt_id: "r".into(),
            inclusion: vec![true],
            values: vec![Value::Bool(true)],
            ..Default::default()
        };
        let pdu = build_information_report(&rep);
        let env = Envelope::decode(&pdu).unwrap();
        let got = parse_information_report(&env.raw).unwrap();
        assert_eq!(got.rpt_id, "r");
        assert_eq!(got.values, vec![Value::Bool(true)]);
        assert!(got.reasons.is_empty());
        assert!(got.data_refs.is_empty());
        assert_eq!(got.seq_num, 0);
    }

    #[test]
    fn segmentation_fields_round_trip() {
        let rep = Report {
            rpt_id: "r".into(),
            opt_flds: opt::SEGMENTATION | opt::BUF_OVFL,
            sub_seq_num: 3,
            more_seg_flw: true,
            buf_ovfl: true,
            inclusion: vec![false],
            ..Default::default()
        };
        let env = Envelope::decode(&build_information_report(&rep)).unwrap();
        let got = parse_information_report(&env.raw).unwrap();
        assert_eq!(got.sub_seq_num, 3);
        assert!(got.more_seg_flw);
        assert!(got.buf_ovfl);
    }

    #[test]
    fn entry_id_is_padded_to_eight_octets() {
        let rep = Report {
            rpt_id: "r".into(),
            opt_flds: opt::ENTRY_ID,
            entry_id: vec![1, 2], // the wrong length
            inclusion: vec![],
            ..Default::default()
        };
        let env = Envelope::decode(&build_information_report(&rep)).unwrap();
        let got = parse_information_report(&env.raw).unwrap();
        assert_eq!(got.entry_id, vec![0u8; 8], "a short EntryID is zero-filled");
    }

    #[test]
    fn reason_codes_round_trip() {
        for r in [
            reason::DATA_CHANGE,
            reason::QUALITY_CHANGE,
            reason::DATA_UPDATE,
            reason::INTEGRITY,
            reason::GI,
            reason::APPLICATION,
            reason::DATA_CHANGE | reason::QUALITY_CHANGE,
        ] {
            assert_eq!(decode_reason(&encode_reason(r)), r, "reason {r:#04x}");
        }
        assert_eq!(decode_reason(&[]), 0);
    }

    #[test]
    fn opt_flds_bits_round_trip() {
        for v in [0u16, opt::SEQ_NUM, opt::SEQ_NUM | opt::CONF_REV, 0x03FF] {
            assert_eq!(opt_flds_from_bits(&opt_flds_bits(v)), v);
        }
    }

    #[test]
    fn report_with_too_few_fields_is_rejected() {
        let fields = vec![RawField {
            tag: data::tag::VISIBLE_STRING,
            val: b"r".to_vec(),
        }];
        assert!(parse_report_fields(&fields).is_err());
    }

    #[test]
    fn last_appl_error_round_trip() {
        let e = LastApplError {
            cntrl_obj: "IED1LD0/XCBR1$CO$Pos$Oper".into(),
            error: 2,
            or_cat: 3,
            or_ident: b"scada".to_vec(),
            ctl_num: 7,
            add_cause: AddCause::ObjectNotSelected,
        };
        let encoded = encode_last_appl_error(&e);
        let mut r = ber::Reader::new(&encoded);
        let (tag, val) = r.read_tlv().unwrap();
        let td = TypedData::decode(tag, val).unwrap();
        let got = parse_last_appl_error(&td).expect("parse");
        assert_eq!(got, e);
    }

    #[test]
    fn last_appl_error_rejects_the_wrong_shape() {
        assert!(parse_last_appl_error(&TypedData::Boolean(true)).is_none());
        assert!(
            parse_last_appl_error(&TypedData::Structure(vec![TypedData::Integer(1)])).is_none()
        );
    }

    #[test]
    fn named_information_report_carries_the_name_and_value() {
        let e = LastApplError {
            cntrl_obj: "X/Y$CO$Z$Oper".into(),
            add_cause: AddCause::SelectFailed,
            ..Default::default()
        };
        let pdu = build_info_report_named("LastApplError", &encode_last_appl_error(&e));
        let env = Envelope::decode(&pdu).unwrap();
        let (names, fields) = split_information_report(&env.raw).unwrap();
        assert_eq!(names, vec!["LastApplError".to_string()]);
        assert_eq!(fields.len(), 1);
        let td = TypedData::decode(fields[0].tag, &fields[0].val).unwrap();
        assert_eq!(parse_last_appl_error(&td).unwrap().cntrl_obj, e.cntrl_obj);
    }

    #[test]
    fn rpt_reports_are_recognised_by_name() {
        let pdu = build_information_report(&sample_report());
        let env = Envelope::decode(&pdu).unwrap();
        let (names, _) = split_information_report(&env.raw).unwrap();
        assert_eq!(names, vec!["RPT".to_string()]);
    }

    #[test]
    fn malformed_information_report_is_rejected() {
        assert!(split_information_report(&ber::tlv_vec(0xA1, &[])).is_err());
        // informationReport whose second element is not a listOfAccessResult.
        let mut content = ber::tlv_vec(0xA1, &ber::tlv_vec(0x80, b"RPT"));
        content.extend_from_slice(&ber::tlv_vec(0xA2, &[]));
        let body = ber::tlv_vec(0xA0, &content);
        assert!(split_information_report(&body).is_err());
    }
}
