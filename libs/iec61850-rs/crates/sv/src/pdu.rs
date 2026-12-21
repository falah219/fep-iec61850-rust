//! The `savPdu` and its ASDUs.
//!
//! Ported from `pkg/sv/sv.go`.

use iec61850_ber as ber;
use iec61850_data as data;
use iec61850_model::{Quality, Timestamp};

use crate::{Result, SvError};

/// `savPdu` application tag (`[APPLICATION 0] IMPLICIT SEQUENCE`).
pub const TAG_SAV_PDU: u8 = 0x60;
/// `ASDU` universal SEQUENCE tag.
pub const TAG_ASDU: u8 = 0x30;

/// `savPdu` member tags.
mod p {
    /// `noASDU [0] INTEGER`.
    pub const NO_ASDU: u8 = 0x80;
    /// `asdu [2] SEQUENCE OF ASDU`.
    pub const SEQ_ASDU: u8 = 0xA2;
}

/// ASDU member tags.
mod a {
    pub const SV_ID: u8 = 0x80;
    pub const DAT_SET: u8 = 0x81;
    pub const SMP_CNT: u8 = 0x82;
    pub const CONF_REV: u8 = 0x83;
    pub const REFR_TM: u8 = 0x84;
    pub const SMP_SYNCH: u8 = 0x85;
    pub const SMP_RATE: u8 = 0x86;
    pub const SAMPLE: u8 = 0x87;
    /// `smpMod [8]`, decoded for completeness.
    pub const SMP_MOD: u8 = 0x88;
}

/// Bytes per channel in the 9-2LE sample block: INT32 value + 4-octet quality.
const BYTES_PER_CHANNEL: usize = 8;

/// One analogue sample: an instantaneous value scaled to an integer (per the
/// merging unit's scale factor) plus its quality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Channel {
    /// The scaled instantaneous value.
    pub value: i32,
    /// Quality of the sample.
    pub quality: Quality,
}

impl Channel {
    /// Builds a channel with good quality.
    pub fn new(value: i32) -> Self {
        Self {
            value,
            quality: Quality::good(),
        }
    }

    /// Builds a channel with the given quality.
    pub fn with_quality(value: i32, quality: Quality) -> Self {
        Self { value, quality }
    }
}

/// One Application Service Data Unit: a single sampled value set.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Asdu {
    /// Stream identifier.
    pub sv_id: String,
    /// Optional dataset reference; empty omits the field.
    pub data_set: String,
    /// Sample count within the nominal period.
    pub smp_cnt: u16,
    /// Configuration revision.
    pub conf_rev: u32,
    /// Optional refresh time.
    pub refr_time: Option<Timestamp>,
    /// Synchronisation source: 0 = none, 1 = local, 2 = global (e.g. PTP).
    pub smp_synch: u8,
    /// Samples per nominal period; 0 omits the field.
    pub smp_rate: u16,
    /// Optional sample mode; 0 omits the field.
    pub smp_mod: u16,
    /// The analogue channels.
    pub channels: Vec<Channel>,
}

/// A decoded `savPdu`, carrying one or more ASDUs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pdu {
    /// The ASDUs in order.
    pub asdus: Vec<Asdu>,
}

/// Packs channels as the 9-2LE sample block: for each channel a big-endian
/// INT32 value followed by a 4-octet quality word (Go `encodeSamples`).
pub fn encode_samples(channels: &[Channel]) -> Vec<u8> {
    let mut out = Vec::with_capacity(channels.len() * BYTES_PER_CHANNEL);
    for c in channels {
        out.extend_from_slice(&c.value.to_be_bytes());
        // Quality is a 13-bit value placed in the high half of a 32-bit word.
        let q = (c.quality.encode_bits() as u32) << 16;
        out.extend_from_slice(&q.to_be_bytes());
    }
    out
}

/// Unpacks a 9-2LE sample block (Go `decodeSamples`).
///
/// Trailing bytes that do not form a whole channel are ignored, as in Go.
pub fn decode_samples(b: &[u8]) -> Vec<Channel> {
    let n = b.len() / BYTES_PER_CHANNEL;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let off = i * BYTES_PER_CHANNEL;
        let value = i32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]);
        let qword = u32::from_be_bytes([b[off + 4], b[off + 5], b[off + 6], b[off + 7]]);
        out.push(Channel {
            value,
            quality: Quality::from_bits((qword >> 16) as u16),
        });
    }
    out
}

impl Asdu {
    fn encode(&self, dst: &mut Vec<u8>) {
        ber::tlv_with(dst, TAG_ASDU, |body| {
            ber::tlv(body, a::SV_ID, self.sv_id.as_bytes());
            if !self.data_set.is_empty() {
                ber::tlv(body, a::DAT_SET, self.data_set.as_bytes());
            }
            ber::tlv(body, a::SMP_CNT, &self.smp_cnt.to_be_bytes());
            ber::tlv(body, a::CONF_REV, &self.conf_rev.to_be_bytes());
            if let Some(t) = &self.refr_time {
                ber::tlv(body, a::REFR_TM, &data::encode_utc_time(t));
            }
            ber::tlv(body, a::SMP_SYNCH, &[self.smp_synch]);
            if self.smp_rate != 0 {
                ber::tlv(body, a::SMP_RATE, &self.smp_rate.to_be_bytes());
            }
            ber::tlv(body, a::SAMPLE, &encode_samples(&self.channels));
            if self.smp_mod != 0 {
                ber::tlv(body, a::SMP_MOD, &self.smp_mod.to_be_bytes());
            }
        });
    }

    fn decode(b: &[u8]) -> Result<Self> {
        let mut asdu = Self::default();
        let mut r = ber::Reader::new(b);
        while r.remaining() > 0 {
            let (t, v) = r.read_tlv()?;
            // A field shorter than its type is ignored rather than rejected,
            // so one odd publisher cannot stop the stream.
            match t {
                a::SV_ID => asdu.sv_id = String::from_utf8_lossy(v).into_owned(),
                a::DAT_SET => asdu.data_set = String::from_utf8_lossy(v).into_owned(),
                a::SMP_CNT if v.len() >= 2 => asdu.smp_cnt = u16::from_be_bytes([v[0], v[1]]),
                a::CONF_REV if v.len() >= 4 => {
                    asdu.conf_rev = u32::from_be_bytes([v[0], v[1], v[2], v[3]])
                }
                a::REFR_TM => asdu.refr_time = Some(data::decode_utc_time(v)),
                a::SMP_SYNCH if !v.is_empty() => asdu.smp_synch = v[0],
                a::SMP_RATE if v.len() >= 2 => asdu.smp_rate = u16::from_be_bytes([v[0], v[1]]),
                a::SAMPLE => asdu.channels = decode_samples(v),
                a::SMP_MOD if v.len() >= 2 => asdu.smp_mod = u16::from_be_bytes([v[0], v[1]]),
                _ => {}
            }
        }
        Ok(asdu)
    }
}

impl Pdu {
    /// Builds a single-ASDU PDU.
    pub fn single(asdu: Asdu) -> Self {
        Self { asdus: vec![asdu] }
    }

    /// Serialises the `savPdu` payload (Go `EncodeAPDU`).
    ///
    /// Encoding cannot fail, so unlike Go there is no error to handle.
    pub fn encode_apdu(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.asdus.len() * 64);
        ber::tlv_with(&mut out, TAG_SAV_PDU, |payload| {
            ber::tlv(
                payload,
                p::NO_ASDU,
                &ber::encode_uint(self.asdus.len() as u64),
            );
            ber::tlv_with(payload, p::SEQ_ASDU, |seq| {
                for asdu in &self.asdus {
                    asdu.encode(seq);
                }
            });
        });
        out
    }

    /// Parses a `savPdu` (Go `DecodeAPDU`).
    pub fn decode_apdu(b: &[u8]) -> Result<Self> {
        let mut r = ber::Reader::new(b);
        let (tag, body) = r.read_tlv()?;
        if tag != TAG_SAV_PDU {
            return Err(SvError::WrongTag(tag));
        }
        let mut pdu = Self::default();
        let mut rr = ber::Reader::new(body);
        while rr.remaining() > 0 {
            let (t, v) = rr.read_tlv()?;
            if t != p::SEQ_ASDU {
                continue; // noASDU / security — skip
            }
            let mut sr = ber::Reader::new(v);
            while sr.remaining() > 0 {
                let (at, av) = sr.read_tlv()?;
                if at != TAG_ASDU {
                    continue;
                }
                pdu.asdus.push(Asdu::decode(av)?);
            }
        }
        Ok(pdu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_model::Validity;

    /// Port of `TestASDURoundTrip`.
    #[test]
    fn asdu_round_trip() {
        let ts = Timestamp::now();
        let input = Pdu::single(Asdu {
            sv_id: "IED1_SV".into(),
            smp_cnt: 42,
            conf_rev: 1,
            refr_time: Some(ts),
            smp_synch: 2,
            smp_rate: 80,
            channels: vec![
                Channel::new(100),
                Channel::with_quality(
                    -2500,
                    Quality {
                        validity: Validity::Invalid,
                        ..Default::default()
                    },
                ),
                Channel::with_quality(32000, Quality::default()),
                Channel::with_quality(0, Quality::default()),
            ],
            ..Default::default()
        });

        let apdu = input.encode_apdu();
        let out = Pdu::decode_apdu(&apdu).expect("decode");
        assert_eq!(out.asdus.len(), 1);
        let a = &out.asdus[0];
        assert_eq!(a.sv_id, "IED1_SV");
        assert_eq!(a.smp_cnt, 42);
        assert_eq!(a.conf_rev, 1);
        assert_eq!(a.smp_synch, 2);
        assert_eq!(a.smp_rate, 80);
        assert_eq!(a.channels.len(), 4);
        assert_eq!(a.channels[0].value, 100);
        assert_eq!(a.channels[1].value, -2500);
        assert_eq!(a.channels[2].value, 32000);
        assert_eq!(a.channels[1].quality.validity, Validity::Invalid);
        assert_eq!(a.channels[0].quality, Quality::good());
        assert!(a.refr_time.is_some());
    }

    #[test]
    fn optional_fields_are_omitted_when_zero() {
        let pdu = Pdu::single(Asdu {
            sv_id: "s".into(),
            ..Default::default()
        });
        let out = Pdu::decode_apdu(&pdu.encode_apdu()).unwrap();
        let a = &out.asdus[0];
        assert!(a.data_set.is_empty());
        assert_eq!(a.smp_rate, 0);
        assert_eq!(a.smp_mod, 0);
        assert!(a.refr_time.is_none(), "refrTm must be absent");
        assert!(a.channels.is_empty());
    }

    #[test]
    fn optional_fields_round_trip_when_set() {
        let pdu = Pdu::single(Asdu {
            sv_id: "s".into(),
            data_set: "LD0/LLN0$SV1".into(),
            smp_rate: 80,
            smp_mod: 1,
            ..Default::default()
        });
        let a = &Pdu::decode_apdu(&pdu.encode_apdu()).unwrap().asdus[0];
        assert_eq!(a.data_set, "LD0/LLN0$SV1");
        assert_eq!(a.smp_rate, 80);
        assert_eq!(a.smp_mod, 1);
    }

    #[test]
    fn multiple_asdus_in_one_pdu() {
        let pdu = Pdu {
            asdus: (0..3)
                .map(|i| Asdu {
                    sv_id: format!("stream{i}"),
                    smp_cnt: i,
                    channels: vec![Channel::new(i as i32 * 10)],
                    ..Default::default()
                })
                .collect(),
        };
        let out = Pdu::decode_apdu(&pdu.encode_apdu()).unwrap();
        assert_eq!(out.asdus.len(), 3);
        assert_eq!(out.asdus[2].sv_id, "stream2");
        assert_eq!(out.asdus[2].channels[0].value, 20);
    }

    #[test]
    fn wrong_tag_is_rejected() {
        let mut bad = Vec::new();
        ber::tlv(&mut bad, 0x61, &[]);
        assert!(matches!(
            Pdu::decode_apdu(&bad),
            Err(SvError::WrongTag(0x61))
        ));
        assert!(Pdu::decode_apdu(&[]).is_err());
    }

    #[test]
    fn sample_block_is_eight_bytes_per_channel() {
        let chans = vec![Channel::new(1), Channel::new(-1)];
        let packed = encode_samples(&chans);
        assert_eq!(packed.len(), 16);
        assert_eq!(&packed[0..4], &1i32.to_be_bytes());
        assert_eq!(&packed[8..12], &(-1i32).to_be_bytes());
        assert_eq!(decode_samples(&packed), chans);
        // A partial trailing channel is ignored.
        assert_eq!(decode_samples(&packed[..20.min(packed.len())]).len(), 2);
        assert_eq!(decode_samples(&packed[..9]).len(), 1);
        assert!(decode_samples(&[1, 2, 3]).is_empty());
    }

    #[test]
    fn extreme_channel_values_survive() {
        let chans = vec![
            Channel::new(i32::MIN),
            Channel::new(i32::MAX),
            Channel::new(0),
        ];
        assert_eq!(decode_samples(&encode_samples(&chans)), chans);
    }

    #[test]
    fn many_channels_force_long_form_lengths() {
        let pdu = Pdu::single(Asdu {
            sv_id: "s".into(),
            channels: (0..64).map(Channel::new).collect(),
            ..Default::default()
        });
        let out = Pdu::decode_apdu(&pdu.encode_apdu()).unwrap();
        assert_eq!(out.asdus[0].channels.len(), 64);
        assert_eq!(out.asdus[0].channels[63].value, 63);
    }
}
