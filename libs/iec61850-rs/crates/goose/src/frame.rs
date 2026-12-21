//! The GOOSE Ethernet frame.
//!
//! Ported from `pkg/goose/goose.go`.

use iec61850_l2::{link, LinkHeader};

use crate::{GooseError, Result};

/// The registered GOOSE Ethertype.
pub const ETHER_TYPE: u16 = 0x88B8;

/// The base GOOSE multicast destination MAC (`01:0C:CD:01:00:00`).
pub const DEFAULT_DST_MAC: [u8; 6] = [0x01, 0x0C, 0xCD, 0x01, 0x00, 0x00];

/// A full GOOSE Ethernet frame, without the trailing CRC the NIC adds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Frame {
    /// Destination (multicast) MAC.
    pub dst_mac: [u8; 6],
    /// Source MAC of the publishing NIC.
    pub src_mac: [u8; 6],
    /// VLAN identifier; 0 means untagged.
    pub vlan_id: u16,
    /// 802.1p priority (typically 4 for GOOSE).
    pub vlan_priority: u8,
    /// GOOSE APPID.
    pub app_id: u16,
    /// The `goosePdu`, optionally followed by an authentication TLV.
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

    /// Serialises the Ethernet frame including the GOOSE header
    /// (Go `Marshal`).
    pub fn marshal(&self) -> Vec<u8> {
        link::marshal(&self.header(), ETHER_TYPE, &self.apdu)
    }

    /// Parses an Ethernet frame into a GOOSE frame (Go `Unmarshal`).
    pub fn unmarshal(b: &[u8]) -> Result<Self> {
        let (h, apdu) = link::unmarshal(b, ETHER_TYPE).ok_or(GooseError::NotGoose)?;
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
    use crate::pdu::Pdu;
    use iec61850_model::Timestamp;

    /// Port of `TestFrameRoundTrip`.
    #[test]
    fn frame_round_trip() {
        let pdu = Pdu {
            gocb_ref: "x".into(),
            t: Timestamp::now(),
            st_num: 1,
            sq_num: 0,
            ..Default::default()
        };
        let f = Frame {
            dst_mac: DEFAULT_DST_MAC,
            src_mac: [0x00, 0x11, 0x22, 0x33, 0x44, 0x55],
            vlan_id: 5,
            vlan_priority: 4,
            app_id: 0x1234,
            apdu: pdu.encode_apdu(),
        };
        let raw = f.marshal();
        let got = Frame::unmarshal(&raw).expect("unmarshal");
        assert_eq!(got.app_id, 0x1234);
        assert_eq!(got.vlan_id, 5);
        assert_eq!(got.vlan_priority, 4);
        assert_eq!(got.dst_mac, DEFAULT_DST_MAC);
        assert_eq!(got.src_mac, [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
        assert_eq!(got, f);
        Pdu::decode_apdu(&got.apdu).expect("apdu decode after frame");
    }

    #[test]
    fn untagged_frame_round_trip() {
        let f = Frame {
            dst_mac: DEFAULT_DST_MAC,
            app_id: 1,
            apdu: vec![0x61, 0x00],
            ..Default::default()
        };
        let raw = f.marshal();
        // 14-byte Ethernet header, no VLAN tag.
        assert_eq!(&raw[12..14], &ETHER_TYPE.to_be_bytes());
        let got = Frame::unmarshal(&raw).unwrap();
        assert_eq!(got.vlan_id, 0);
        assert_eq!(got, f);
    }

    #[test]
    fn non_goose_frames_are_rejected() {
        assert!(matches!(
            Frame::unmarshal(&[0u8; 8]),
            Err(GooseError::NotGoose)
        ));
        // IPv4 Ethertype.
        let mut ip = vec![0u8; 32];
        ip[12] = 0x08;
        ip[13] = 0x00;
        assert!(matches!(Frame::unmarshal(&ip), Err(GooseError::NotGoose)));
        // VLAN tag but truncated before the inner Ethertype.
        let mut short_vlan = vec![0u8; 15];
        short_vlan[12] = 0x81;
        short_vlan[13] = 0x00;
        assert!(matches!(
            Frame::unmarshal(&short_vlan),
            Err(GooseError::NotGoose)
        ));
    }

    #[test]
    fn padded_frame_falls_back_to_remaining_bytes() {
        let f = Frame {
            dst_mac: DEFAULT_DST_MAC,
            app_id: 1,
            apdu: vec![0xAA; 4],
            ..Default::default()
        };
        let mut raw = f.marshal();
        // Claim a longer APDU than the frame actually carries.
        let len_off = 14 + 2;
        raw[len_off..len_off + 2].copy_from_slice(&999u16.to_be_bytes());
        let got = Frame::unmarshal(&raw).unwrap();
        assert_eq!(got.apdu, vec![0xAA; 4]);
    }

    #[test]
    fn vlan_priority_is_masked_to_three_bits() {
        let f = Frame {
            vlan_id: 0x0FFF,
            vlan_priority: 0xFF,
            app_id: 1,
            ..Default::default()
        };
        let got = Frame::unmarshal(&f.marshal()).unwrap();
        assert_eq!(got.vlan_priority, 0x7);
        assert_eq!(got.vlan_id, 0x0FFF);
    }
}
