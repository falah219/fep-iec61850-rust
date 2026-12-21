//! The Sampled Values Ethernet frame.
//!
//! Ported from `pkg/sv/frame.go`. The byte layout is identical to GOOSE's apart
//! from the Ethertype, so the link-header handling comes from
//! [`iec61850_l2::link`].

use iec61850_l2::{link, LinkHeader};

use crate::{Result, SvError};

/// The registered Sampled Values Ethertype.
pub const ETHER_TYPE: u16 = 0x88BA;

/// The base SV multicast destination MAC (`01:0C:CD:04:00:00`).
pub const DEFAULT_DST_MAC: [u8; 6] = [0x01, 0x0C, 0xCD, 0x04, 0x00, 0x00];

/// A full Sampled Values Ethernet frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Frame {
    /// Destination (multicast) MAC.
    pub dst_mac: [u8; 6],
    /// Source MAC of the publishing NIC.
    pub src_mac: [u8; 6],
    /// VLAN identifier; 0 means untagged.
    pub vlan_id: u16,
    /// 802.1p priority.
    pub vlan_priority: u8,
    /// SV APPID.
    pub app_id: u16,
    /// The `savPdu`, optionally followed by an authentication TLV.
    pub apdu: Vec<u8>,
}

impl Frame {
    fn header(&self) -> LinkHeader {
        LinkHeader {
            dst_mac: self.dst_mac,
            src_mac: self.src_mac,
            vlan_id: self.vlan_id,
            vlan_priority: self.vlan_priority,
            app_id: self.app_id,
        }
    }

    /// Serialises the Ethernet frame including the SV header (Go `Marshal`).
    pub fn marshal(&self) -> Vec<u8> {
        link::marshal(&self.header(), ETHER_TYPE, &self.apdu)
    }

    /// Parses an Ethernet frame into an SV frame (Go `Unmarshal`).
    pub fn unmarshal(b: &[u8]) -> Result<Self> {
        let (h, apdu) = link::unmarshal(b, ETHER_TYPE).ok_or(SvError::NotSv)?;
        Ok(Self {
            dst_mac: h.dst_mac,
            src_mac: h.src_mac,
            vlan_id: h.vlan_id,
            vlan_priority: h.vlan_priority,
            app_id: h.app_id,
            apdu: apdu.to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdu::{Asdu, Channel, Pdu};

    #[test]
    fn frame_round_trip() {
        let pdu = Pdu::single(Asdu {
            sv_id: "IED1_SV".into(),
            channels: vec![Channel::new(100)],
            ..Default::default()
        });
        let f = Frame {
            dst_mac: DEFAULT_DST_MAC,
            src_mac: [0, 1, 2, 3, 4, 5],
            vlan_id: 7,
            vlan_priority: 4,
            app_id: 0x4000,
            apdu: pdu.encode_apdu(),
        };
        let got = Frame::unmarshal(&f.marshal()).expect("unmarshal");
        assert_eq!(got, f);
        let back = Pdu::decode_apdu(&got.apdu).unwrap();
        assert_eq!(back.asdus[0].sv_id, "IED1_SV");
    }

    #[test]
    fn goose_frames_are_not_sv_frames() {
        // A GOOSE Ethertype must be refused by the SV parser.
        let mut raw = vec![0u8; 32];
        raw[12] = 0x88;
        raw[13] = 0xB8;
        assert!(matches!(Frame::unmarshal(&raw), Err(SvError::NotSv)));
        assert!(matches!(Frame::unmarshal(&[0u8; 4]), Err(SvError::NotSv)));
    }
}
