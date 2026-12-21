//! Reading and writing the attributes of a remote report control block.
//!
//! A client that drives reporting on someone else's IED needs more than
//! `RptEna` and `GI`: it has to see what the device is configured with, change
//! only what differs, and — for a buffered block — resume from the last
//! `EntryID` so events buffered while the link was down arrive exactly once.
//!
//! The services are plain MMS reads and writes of the block's attributes
//! (IEC 61850-7-2 §17). Everything the device accepts in one request goes in
//! one request, and `RptEna` is written last, because a device rejects changes
//! to an enabled block.

use std::time::Duration;

use iec61850_model::{BitString, Timestamp, Value};

use crate::pdu::{AccessResult, ObjectName};
use crate::report::{decode_reason, encode_reason, opt, opt_flds_bits, opt_flds_from_bits};
use crate::typed::TypedData;
use crate::{data_access_error, Client, MmsError, Result};

pub use crate::reportmgr::{BRCB_ATTRS, URCB_ATTRS};

/// Everything a client can read from a report control block.
///
/// Every field is optional because devices omit attributes they do not
/// implement, and a read of one attribute can fail on its own.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RcbValues {
    /// Whether this is a buffered block, taken from the item name.
    pub buffered: bool,
    /// `RptID`: the identifier reports carry.
    pub rpt_id: Option<String>,
    /// `RptEna`: whether reporting is on.
    pub rpt_ena: Option<bool>,
    /// `Resv`: whether an unbuffered block is reserved for one client.
    pub resv: Option<bool>,
    /// `DatSet`, as the device spells it (MMS form, `LD/LLN0$Events`).
    pub data_set: Option<String>,
    /// `ConfRev`: the dataset's configuration revision.
    pub conf_rev: Option<u32>,
    /// `OptFlds`, as the [`opt`] bits.
    pub opt_flds: Option<u16>,
    /// `BufTm`: how long the device gathers changes before reporting.
    pub buf_tm: Option<Duration>,
    /// `SqNum`: the sequence number of the last report.
    pub seq_num: Option<u32>,
    /// `TrgOps`, as the [`crate::report::reason`] bits.
    pub trg_ops: Option<u8>,
    /// `IntgPd`: the integrity-report period; zero means none.
    pub intg_pd: Option<Duration>,
    /// `GI`: whether a general interrogation is in progress.
    pub gi: Option<bool>,
    /// `PurgeBuf`: writing true empties a buffered block.
    pub purge_buf: Option<bool>,
    /// `EntryID`: identifies the last entry the device sent.
    pub entry_id: Option<Vec<u8>>,
    /// `TimeOfEntry`: when that entry was buffered.
    pub time_of_entry: Option<Timestamp>,
    /// `ResvTms`: how long a buffered block stays reserved for this client
    /// after the association drops. Negative means the device's own
    /// configuration reserved it, and a client must not overwrite that.
    pub resv_tms: Option<i16>,
    /// Which attributes could not be read, with the reason.
    pub failed: Vec<(String, String)>,
}

impl RcbValues {
    /// The dataset reference in ACSI form, `LD/LLN0.Events`.
    ///
    /// Devices answer `DatSet` in MMS form; the first `$` separates the
    /// logical node from the dataset name.
    pub fn data_set_acsi(&self) -> Option<String> {
        self.data_set
            .as_deref()
            .map(|d| d.replacen('$', ".", 1))
            .filter(|d| !d.is_empty())
    }

    /// Whether the block reports the fields a client needs to process reports
    /// correctly: the reason for inclusion, the time stamp, and — for a
    /// buffered block — the entry identifier.
    pub fn has_required_opt_flds(&self) -> bool {
        self.opt_flds
            .is_some_and(|f| f & self.required_opt_flds() == self.required_opt_flds())
    }

    /// The optional fields a client must have the device include.
    pub fn required_opt_flds(&self) -> u16 {
        let mut need = opt::REASON | opt::TIME_STAMP;
        if self.buffered {
            need |= opt::ENTRY_ID;
        }
        need
    }
}

/// The attributes to write to a report control block. `None` leaves the
/// device's own value alone.
///
/// Writing an attribute a device did not ask to have changed is not harmless:
/// rewriting `DatSet` on a buffered block empties its buffer, which is exactly
/// the history a client reconnecting after an outage wants.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RcbWrite {
    /// `DatSet`, in either ACSI (`LD/LLN0.Events`) or MMS form.
    pub data_set: Option<String>,
    /// `TrgOps`, as the [`crate::report::reason`] bits.
    pub trg_ops: Option<u8>,
    /// `IntgPd`.
    pub intg_pd: Option<Duration>,
    /// `BufTm`.
    pub buf_tm: Option<Duration>,
    /// `OptFlds`, as the [`opt`] bits.
    pub opt_flds: Option<u16>,
    /// `ResvTms`, in seconds (buffered blocks).
    pub resv_tms: Option<i16>,
    /// `Resv` (unbuffered blocks).
    pub resv: Option<bool>,
    /// `EntryID`: the device resumes with the entry *after* this one.
    pub entry_id: Option<Vec<u8>>,
    /// `PurgeBuf`: true empties the buffer.
    pub purge_buf: Option<bool>,
    /// `GI`: true starts a general interrogation.
    pub gi: Option<bool>,
    /// `RptEna`, always written last.
    pub rpt_ena: Option<bool>,
}

impl RcbWrite {
    /// Nothing to write.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reports whether any attribute would be written.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The attributes to write, in the order they must go out: everything
    /// else first, `RptEna` last.
    fn entries(&self) -> Vec<(&'static str, Value)> {
        let mut out: Vec<(&'static str, Value)> = Vec::new();
        if let Some(d) = &self.data_set {
            // A device wants the MMS form, whatever the caller used.
            out.push(("DatSet", Value::VisibleString(d.replacen('.', "$", 1))));
        }
        if let Some(t) = self.trg_ops {
            out.push(("TrgOps", Value::BitString(trg_ops_bit_string(t))));
        }
        if let Some(p) = self.intg_pd {
            out.push(("IntgPd", Value::Uint(p.as_millis() as u64)));
        }
        if let Some(b) = self.buf_tm {
            out.push(("BufTm", Value::Uint(b.as_millis() as u64)));
        }
        if let Some(f) = self.opt_flds {
            out.push((
                "OptFlds",
                Value::BitString(BitString::new(opt_flds_bits(f))),
            ));
        }
        if let Some(r) = self.resv_tms {
            out.push(("ResvTms", Value::Int(r as i64)));
        }
        if let Some(r) = self.resv {
            out.push(("Resv", Value::Bool(r)));
        }
        if let Some(id) = &self.entry_id {
            out.push(("EntryID", Value::OctetString(id.clone())));
        }
        if let Some(p) = self.purge_buf {
            out.push(("PurgeBuf", Value::Bool(p)));
        }
        if let Some(g) = self.gi {
            out.push(("GI", Value::Bool(g)));
        }
        // Last: a device refuses changes to an enabled block, and enabling
        // must happen once everything else is in place.
        if let Some(e) = self.rpt_ena {
            out.push(("RptEna", Value::Bool(e)));
        }
        out
    }
}

/// Encodes trigger options as the six-bit string a device expects.
pub fn trg_ops_bit_string(trg_ops: u8) -> BitString {
    let raw = encode_reason(trg_ops);
    let bits = BitString::from_content_octets(&raw).bits;
    BitString::new(bits[..6.min(bits.len())].to_vec())
}

/// Which attribute of a write failed, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RcbWriteError {
    /// The attribute name, e.g. `DatSet`.
    pub attr: String,
    /// The `DataAccessError` the device answered with.
    pub code: i32,
}

impl std::fmt::Display for RcbWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.attr, data_access_error::name(self.code))
    }
}

impl Client {
    /// Reads every attribute of a report control block.
    ///
    /// `rcb_name` is the MMS item, e.g. `LLN0$BR$brcb01`; whether the block is
    /// buffered is taken from it. Attributes are read in one request where the
    /// device allows it, and one at a time when it does not, so an optional
    /// attribute the device lacks does not hide the rest.
    pub async fn read_rcb_values(&self, domain: &str, rcb_name: &str) -> Result<RcbValues> {
        let buffered = is_buffered(rcb_name);
        let attrs: &[&str] = if buffered { &BRCB_ATTRS } else { &URCB_ATTRS };
        let names: Vec<ObjectName> = attrs
            .iter()
            .map(|a| ObjectName::new(domain, format!("{rcb_name}${a}")))
            .collect();

        let mut values: Vec<Option<TypedData>> = Vec::with_capacity(attrs.len());
        let mut failed: Vec<(String, String)> = Vec::new();
        match self.read_typed(&names).await {
            Ok(res) if res.len() == attrs.len() => {
                for (attr, r) in attrs.iter().zip(res) {
                    match r {
                        crate::typed::TypedResult::Success(d) => values.push(Some(d)),
                        crate::typed::TypedResult::Failure(code) => {
                            failed
                                .push(((*attr).to_string(), data_access_error::name(code).into()));
                            values.push(None);
                        }
                    }
                }
            }
            // A device may refuse the whole request because one attribute is
            // missing or the request is too large; fall back to one at a time.
            other => {
                if let Ok(res) = &other {
                    failed.push((
                        "*".into(),
                        format!("{} of {} results", res.len(), attrs.len()),
                    ));
                } else if let Err(e) = &other {
                    failed.push(("*".into(), e.to_string()));
                }
                let mut any = false;
                for (attr, name) in attrs.iter().zip(&names) {
                    match self.read_typed(std::slice::from_ref(name)).await {
                        Ok(mut r) if r.len() == 1 => match r.remove(0) {
                            crate::typed::TypedResult::Success(d) => {
                                any = true;
                                values.push(Some(d));
                            }
                            crate::typed::TypedResult::Failure(code) => {
                                failed.push((
                                    (*attr).to_string(),
                                    data_access_error::name(code).into(),
                                ));
                                values.push(None);
                            }
                        },
                        Ok(_) => {
                            failed.push(((*attr).to_string(), "empty response".into()));
                            values.push(None);
                        }
                        Err(e) => {
                            // A dead association fails every attribute; stop.
                            if matches!(e, MmsError::PeerDisconnected(_) | MmsError::Closed) {
                                return Err(e);
                            }
                            failed.push(((*attr).to_string(), e.to_string()));
                            values.push(None);
                        }
                    }
                }
                if !any {
                    return Err(other.err().unwrap_or_else(|| {
                        MmsError::Protocol(format!(
                            "{domain}/{rcb_name}: no attribute could be read"
                        ))
                    }));
                }
            }
        }

        let mut rcb = RcbValues {
            buffered,
            failed,
            ..Default::default()
        };
        for (attr, value) in attrs.iter().zip(&values) {
            let Some(v) = value else { continue };
            match *attr {
                "RptID" => rcb.rpt_id = v.as_str().map(str::to_string).filter(|s| !s.is_empty()),
                "RptEna" => rcb.rpt_ena = as_bool(v),
                "Resv" => rcb.resv = as_bool(v),
                "DatSet" => rcb.data_set = v.as_str().map(str::to_string).filter(|s| !s.is_empty()),
                "ConfRev" => rcb.conf_rev = v.as_i64().map(|n| n as u32),
                "OptFlds" => rcb.opt_flds = v.bits_opt().map(opt_flds_from_bits),
                "BufTm" => rcb.buf_tm = v.as_i64().map(|n| Duration::from_millis(n.max(0) as u64)),
                "SqNum" => rcb.seq_num = v.as_i64().map(|n| n as u32),
                "TrgOps" => rcb.trg_ops = v.raw_bits().map(decode_reason),
                "IntgPd" => {
                    rcb.intg_pd = v.as_i64().map(|n| Duration::from_millis(n.max(0) as u64))
                }
                "GI" => rcb.gi = as_bool(v),
                "PurgeBuf" => rcb.purge_buf = as_bool(v),
                "EntryID" => {
                    rcb.entry_id = v.as_bytes().map(<[u8]>::to_vec).filter(|b| !b.is_empty())
                }
                "TimeOfEntry" => rcb.time_of_entry = v.as_timestamp(),
                "ResvTms" => rcb.resv_tms = v.as_i64().map(|n| n as i16),
                _ => {}
            }
        }
        Ok(rcb)
    }

    /// Writes the given attributes of a report control block in one request,
    /// with `RptEna` last.
    ///
    /// Returns the attributes the device rejected; an empty list means every
    /// write was accepted. A device that refuses the whole request is retried
    /// one attribute at a time, so one unsupported attribute does not stop the
    /// rest.
    pub async fn write_rcb_values(
        &self,
        domain: &str,
        rcb_name: &str,
        write: &RcbWrite,
    ) -> Result<Vec<RcbWriteError>> {
        let entries = write.entries();
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let names: Vec<ObjectName> = entries
            .iter()
            .map(|(a, _)| ObjectName::new(domain, format!("{rcb_name}${a}")))
            .collect();
        let values: Vec<Value> = entries.iter().map(|(_, v)| v.clone()).collect();

        let results = match self.write(&names, &values).await {
            Ok(r) if r.len() == entries.len() => r,
            // One request refused: write each attribute on its own, so the
            // device tells us which one it dislikes.
            _ => {
                let mut out = Vec::new();
                for ((attr, _), (name, value)) in entries.iter().zip(names.iter().zip(&values)) {
                    match self
                        .write(std::slice::from_ref(name), std::slice::from_ref(value))
                        .await
                    {
                        Ok(r) => out.push(r.into_iter().next().unwrap_or_else(AccessResult::ok)),
                        Err(e) => {
                            if matches!(e, MmsError::PeerDisconnected(_) | MmsError::Closed) {
                                return Err(e);
                            }
                            // Not a device answer: report it as a failure of
                            // this attribute rather than losing the rest.
                            tracing::debug!("rcb write {attr}: {e}");
                            out.push(AccessResult::Failure(
                                data_access_error::OBJECT_ACCESS_UNSUPPORTED,
                            ));
                        }
                    }
                }
                out
            }
        };

        Ok(entries
            .iter()
            .zip(results)
            .filter_map(|((attr, _), r)| match r {
                AccessResult::Failure(code) => Some(RcbWriteError {
                    attr: (*attr).to_string(),
                    code,
                }),
                AccessResult::Success(_) => None,
            })
            .collect())
    }

    /// Writes `EntryID` so the device resumes with the entry after it
    /// (IEC 61850-7-2 §17.2.2.9), then reports whether it was accepted.
    ///
    /// A device that has already discarded that entry rejects the write; the
    /// caller should then enable the block without it and accept the gap.
    pub async fn write_rcb_entry_id(
        &self,
        domain: &str,
        rcb_name: &str,
        entry_id: &[u8],
    ) -> Result<()> {
        let failed = self
            .write_rcb_values(
                domain,
                rcb_name,
                &RcbWrite {
                    entry_id: Some(entry_id.to_vec()),
                    ..RcbWrite::new()
                },
            )
            .await?;
        match failed.first() {
            None => Ok(()),
            Some(e) => Err(MmsError::Service(crate::errors::ServiceError {
                invoke_id: 0,
                class: None,
                code: e.code,
            })),
        }
    }
}

/// Whether an RCB item names a buffered block.
pub fn is_buffered(rcb_name: &str) -> bool {
    rcb_name.contains("$BR$") || rcb_name.contains(".BR.")
}

fn as_bool(v: &TypedData) -> Option<bool> {
    match v {
        TypedData::Boolean(b) => Some(*b),
        _ => None,
    }
}

impl TypedData {
    /// The decoded bits of a bit string.
    fn bits_opt(&self) -> Option<&[bool]> {
        match self {
            TypedData::BitString { bits, .. } => Some(bits),
            _ => None,
        }
    }

    /// The content octets of a bit string, unused-bit count included.
    fn raw_bits(&self) -> Option<&[u8]> {
        match self {
            TypedData::BitString { raw, .. } => Some(raw),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::reason;

    #[test]
    fn buffered_blocks_are_recognised_by_name() {
        assert!(is_buffered("LLN0$BR$brcb01"));
        assert!(is_buffered("IED1LD0/LLN0.BR.brcbST01"));
        assert!(!is_buffered("LLN0$RP$urcb01"));
        assert!(!is_buffered("LLN0.RP.urcbMX01"));
    }

    #[test]
    fn trigger_options_encode_to_their_wire_bits() {
        // Wire order (IEC 61850-8-1): bit 1 dchg, 2 qchg, 3 dupd, 4 period, 5 gi.
        let bs = trg_ops_bit_string(reason::DATA_CHANGE | reason::GI);
        assert_eq!(bs.bits.len(), 6);
        assert_eq!(bs.to_string(), "010001");

        let bs = trg_ops_bit_string(reason::QUALITY_CHANGE | reason::INTEGRITY);
        assert_eq!(bs.to_string(), "001010");
        assert_eq!(trg_ops_bit_string(0).to_string(), "000000");
    }

    #[test]
    fn writes_go_out_with_rpt_ena_last() {
        let w = RcbWrite {
            rpt_ena: Some(true),
            data_set: Some("LD/LLN0.Events".into()),
            trg_ops: Some(reason::DATA_CHANGE),
            intg_pd: Some(Duration::from_secs(5)),
            buf_tm: Some(Duration::from_millis(100)),
            opt_flds: Some(opt::REASON | opt::TIME_STAMP),
            resv_tms: Some(60),
            entry_id: Some(vec![1, 2, 3]),
            ..RcbWrite::new()
        };
        let entries = w.entries();
        let order: Vec<&str> = entries.iter().map(|(a, _)| *a).collect();
        assert_eq!(
            order,
            vec!["DatSet", "TrgOps", "IntgPd", "BufTm", "OptFlds", "ResvTms", "EntryID", "RptEna"]
        );

        // The dataset goes out in MMS form whatever the caller wrote.
        assert_eq!(entries[0].1, Value::VisibleString("LD/LLN0$Events".into()));
        assert_eq!(entries[2].1, Value::Uint(5000));
        assert_eq!(entries[3].1, Value::Uint(100));
        assert_eq!(entries[5].1, Value::Int(60));
        assert_eq!(entries[6].1, Value::OctetString(vec![1, 2, 3]));
        assert_eq!(entries[7].1, Value::Bool(true));

        assert!(RcbWrite::new().is_empty());
        assert!(RcbWrite::new().entries().is_empty());
    }

    #[test]
    fn an_mms_dataset_name_is_left_alone() {
        let w = RcbWrite {
            data_set: Some("LD/LLN0$Events".into()),
            ..RcbWrite::new()
        };
        assert_eq!(
            w.entries()[0].1,
            Value::VisibleString("LD/LLN0$Events".into())
        );
    }

    #[test]
    fn required_optional_fields_differ_by_block_type() {
        let brcb = RcbValues {
            buffered: true,
            opt_flds: Some(opt::REASON | opt::TIME_STAMP),
            ..Default::default()
        };
        assert_eq!(
            brcb.required_opt_flds(),
            opt::REASON | opt::TIME_STAMP | opt::ENTRY_ID
        );
        assert!(
            !brcb.has_required_opt_flds(),
            "a buffered block also needs EntryID"
        );

        let urcb = RcbValues {
            buffered: false,
            opt_flds: Some(opt::REASON | opt::TIME_STAMP),
            ..Default::default()
        };
        assert!(urcb.has_required_opt_flds());
        assert!(
            !RcbValues::default().has_required_opt_flds(),
            "unknown is not enough"
        );
    }

    #[test]
    fn the_dataset_reads_back_in_acsi_form() {
        let rcb = RcbValues {
            data_set: Some("IED1LD0/LLN0$Events".into()),
            ..Default::default()
        };
        assert_eq!(rcb.data_set_acsi().as_deref(), Some("IED1LD0/LLN0.Events"));
        // Only the first separator is the logical node's.
        let rcb = RcbValues {
            data_set: Some("LD/LLN0$ds$odd".into()),
            ..Default::default()
        };
        assert_eq!(rcb.data_set_acsi().as_deref(), Some("LD/LLN0.ds$odd"));
        assert_eq!(RcbValues::default().data_set_acsi(), None);
    }

    #[test]
    fn a_rejected_attribute_names_itself() {
        let e = RcbWriteError {
            attr: "ResvTms".into(),
            code: data_access_error::OBJECT_ACCESS_DENIED,
        };
        assert_eq!(e.to_string(), "ResvTms: object-access-denied");
    }
}
