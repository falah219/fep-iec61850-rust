//! The `goosePdu` application PDU.
//!
//! Ported from `pkg/goose/goose.go`.

use iec61850_ber as ber;
use iec61850_data as data;
use iec61850_model::{Timestamp, Value};

use crate::{GooseError, Result};

/// `goosePdu` application tag (`[APPLICATION 1] IMPLICIT SEQUENCE`).
pub const TAG_GOOSE_PDU: u8 = 0x61;

/// `goosePdu` member context tags.
mod t {
    pub const GOCB_REF: u8 = 0x80;
    pub const TIME_ALLOWED_TO_LIVE: u8 = 0x81;
    pub const DAT_SET: u8 = 0x82;
    pub const GO_ID: u8 = 0x83;
    pub const T: u8 = 0x84;
    pub const ST_NUM: u8 = 0x85;
    pub const SQ_NUM: u8 = 0x86;
    pub const TEST: u8 = 0x87;
    pub const CONF_REV: u8 = 0x88;
    pub const NDS_COM: u8 = 0x89;
    pub const NUM_DAT_SET_ENTRIES: u8 = 0x8A;
    pub const ALL_DATA: u8 = 0xAB;
}

/// A decoded `goosePdu`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pdu {
    /// GOOSE control block reference, e.g. `IED1LD0/LLN0$GO$gcb01`.
    pub gocb_ref: String,
    /// Supervision timeout in milliseconds.
    pub time_allowed_to_live: u32,
    /// Dataset reference.
    pub data_set: String,
    /// Application identifier.
    pub go_id: String,
    /// Publication timestamp.
    pub t: Timestamp,
    /// State number: incremented on every dataset change.
    pub st_num: u32,
    /// Sequence number: incremented on every retransmission.
    pub sq_num: u32,
    /// Test flag.
    pub test: bool,
    /// Configuration revision.
    pub conf_rev: u32,
    /// Needs-commissioning flag.
    pub nds_com: bool,
    /// Number of dataset entries.
    pub num_dat_set_entries: u32,
    /// Dataset member values.
    pub values: Vec<Value>,
}

fn bool_byte(b: bool) -> [u8; 1] {
    [u8::from(b)]
}

impl Pdu {
    /// Serialises the `goosePdu` (the payload after the GOOSE header)
    /// (Go `EncodeAPDU`).
    ///
    /// Encoding cannot fail: [`Value`] is a closed enum, so unlike the Go
    /// version there is no "unsupported data value type" case.
    pub fn encode_apdu(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(128 + self.values.len() * 8);
        ber::tlv_with(&mut out, TAG_GOOSE_PDU, |body| {
            ber::tlv(body, t::GOCB_REF, self.gocb_ref.as_bytes());
            ber::tlv(
                body,
                t::TIME_ALLOWED_TO_LIVE,
                &ber::encode_uint(self.time_allowed_to_live as u64),
            );
            ber::tlv(body, t::DAT_SET, self.data_set.as_bytes());
            ber::tlv(body, t::GO_ID, self.go_id.as_bytes());
            ber::tlv(body, t::T, &data::encode_utc_time(&self.t));
            ber::tlv(body, t::ST_NUM, &ber::encode_uint(self.st_num as u64));
            ber::tlv(body, t::SQ_NUM, &ber::encode_uint(self.sq_num as u64));
            ber::tlv(body, t::TEST, &bool_byte(self.test));
            ber::tlv(body, t::CONF_REV, &ber::encode_uint(self.conf_rev as u64));
            ber::tlv(body, t::NDS_COM, &bool_byte(self.nds_com));
            ber::tlv(
                body,
                t::NUM_DAT_SET_ENTRIES,
                &ber::encode_uint(self.num_dat_set_entries as u64),
            );
            ber::tlv_with(body, t::ALL_DATA, |all| {
                for v in &self.values {
                    data::encode_data(all, v);
                }
            });
        });
        out
    }

    /// Parses a `goosePdu` from bytes (Go `DecodeAPDU`).
    pub fn decode_apdu(b: &[u8]) -> Result<Self> {
        let mut r = ber::Reader::new(b);
        let (tag, body) = r.read_tlv()?;
        if tag != TAG_GOOSE_PDU {
            return Err(GooseError::WrongTag(tag));
        }
        let mut p = Self::default();
        let mut rr = ber::Reader::new(body);
        while rr.remaining() > 0 {
            let (field, v) = rr.read_tlv()?;
            match field {
                t::GOCB_REF => p.gocb_ref = String::from_utf8_lossy(v).into_owned(),
                t::TIME_ALLOWED_TO_LIVE => p.time_allowed_to_live = ber::decode_uint(v) as u32,
                t::DAT_SET => p.data_set = String::from_utf8_lossy(v).into_owned(),
                t::GO_ID => p.go_id = String::from_utf8_lossy(v).into_owned(),
                t::T => p.t = data::decode_utc_time(v),
                t::ST_NUM => p.st_num = ber::decode_uint(v) as u32,
                t::SQ_NUM => p.sq_num = ber::decode_uint(v) as u32,
                t::TEST => p.test = !v.is_empty() && v[0] != 0,
                t::CONF_REV => p.conf_rev = ber::decode_uint(v) as u32,
                t::NDS_COM => p.nds_com = !v.is_empty() && v[0] != 0,
                t::NUM_DAT_SET_ENTRIES => p.num_dat_set_entries = ber::decode_uint(v) as u32,
                t::ALL_DATA => p.values = data::decode_data_list(v)?,
                // Unknown members are skipped, as the Go switch did.
                _ => {}
            }
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_model::Quality;

    /// Port of `TestPDURoundTrip`.
    #[test]
    fn pdu_round_trip() {
        let input = Pdu {
            gocb_ref: "IED1LD0/LLN0$GO$gcb01".into(),
            go_id: "gcb01".into(),
            data_set: "IED1LD0/LLN0$AnalogValues".into(),
            t: Timestamp::now(),
            st_num: 7,
            sq_num: 3,
            conf_rev: 1,
            num_dat_set_entries: 4,
            values: vec![
                Value::Bool(true),
                Value::Int(-42),
                Value::Uint(230),
                Value::Float32(49.98),
                Value::VisibleString("phsA".into()),
                Value::Quality(Quality::good()),
            ],
            ..Default::default()
        };
        let apdu = input.encode_apdu();
        let out = Pdu::decode_apdu(&apdu).expect("decode");

        assert_eq!(out.gocb_ref, input.gocb_ref);
        assert_eq!((out.st_num, out.sq_num, out.conf_rev), (7, 3, 1));
        assert_eq!(out.go_id, "gcb01");
        assert_eq!(out.data_set, input.data_set);
        assert_eq!(out.num_dat_set_entries, 4);
        assert_eq!(out.values.len(), 6);
        assert_eq!(out.values[0], Value::Bool(true));
        assert_eq!(out.values[1], Value::Int(-42));
        assert_eq!(out.values[2], Value::Uint(230));
        assert_eq!(out.values[3], Value::Float32(49.98));
        assert_eq!(out.values[4], Value::VisibleString("phsA".into()));
        // Quality decodes as raw bit-string content; the helper reads it back.
        assert_eq!(
            iec61850_data::quality_from_value(&out.values[5]),
            Some(Quality::good())
        );
    }

    #[test]
    fn wrong_tag_is_rejected() {
        let mut bad = Vec::new();
        ber::tlv(&mut bad, 0x62, &[]);
        assert!(matches!(
            Pdu::decode_apdu(&bad),
            Err(GooseError::WrongTag(0x62))
        ));
    }

    #[test]
    fn truncated_apdu_is_rejected() {
        assert!(Pdu::decode_apdu(&[]).is_err());
        assert!(Pdu::decode_apdu(&[0x61, 0x10, 0x00]).is_err());
    }

    #[test]
    fn flags_and_large_counters_survive() {
        let input = Pdu {
            gocb_ref: "x".into(),
            test: true,
            nds_com: true,
            st_num: u32::MAX,
            sq_num: 0,
            time_allowed_to_live: 2000,
            conf_rev: 0x8000_0000,
            ..Default::default()
        };
        let out = Pdu::decode_apdu(&input.encode_apdu()).unwrap();
        assert!(out.test && out.nds_com);
        assert_eq!(out.st_num, u32::MAX);
        assert_eq!(out.sq_num, 0);
        assert_eq!(out.time_allowed_to_live, 2000);
        assert_eq!(out.conf_rev, 0x8000_0000);
    }

    #[test]
    fn unknown_members_are_skipped() {
        let mut apdu = Vec::new();
        ber::tlv_with(&mut apdu, TAG_GOOSE_PDU, |body| {
            ber::tlv(body, t::GOCB_REF, b"ref");
            ber::tlv(body, 0x9E, b"from a newer edition");
            ber::tlv(body, t::ST_NUM, &ber::encode_uint(5));
        });
        let out = Pdu::decode_apdu(&apdu).unwrap();
        assert_eq!(out.gocb_ref, "ref");
        assert_eq!(out.st_num, 5);
    }

    #[test]
    fn many_values_force_long_form_lengths() {
        let input = Pdu {
            gocb_ref: "x".into(),
            values: (0..200).map(|i| Value::Int(i as i64)).collect(),
            num_dat_set_entries: 200,
            ..Default::default()
        };
        let out = Pdu::decode_apdu(&input.encode_apdu()).unwrap();
        assert_eq!(out.values.len(), 200);
        assert_eq!(out.values[199], Value::Int(199));
    }
}
