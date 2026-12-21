//! The Ethernet link header shared by the GOOSE and Sampled Values frames.
//!
//! `pkg/goose/goose.go` and `pkg/sv/frame.go` carried byte-for-byte identical
//! `Marshal`/`Unmarshal` implementations that differed only in the Ethertype
//! they wrote and checked. The byte handling lives here once; each profile
//! keeps its own `Frame` type and passes its Ethertype in.

use crate::{ETH_HEADER_LEN, VLAN_TPID};

/// Length of the IEC 61850-8-1 session header that follows the Ethertype:
/// APPID, length, reserved1, reserved2.
pub const APP_HEADER_LEN: usize = 8;

/// The link-layer addressing and APPID of a GOOSE or SV frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LinkHeader {
    /// Destination (multicast) MAC.
    pub dst_mac: [u8; 6],
    /// Source MAC of the publishing NIC.
    pub src_mac: [u8; 6],
    /// VLAN identifier; 0 means untagged.
    pub vlan_id: u16,
    /// 802.1p priority.
    pub vlan_priority: u8,
    /// APPID.
    pub app_id: u16,
}

/// Serialises a frame: Ethernet header, optional VLAN tag, Ethertype, the
/// 8-octet application header, then the APDU.
pub fn marshal(header: &LinkHeader, ethertype: u16, apdu: &[u8]) -> Vec<u8> {
    let tagged = header.vlan_id != 0;
    let mut b = Vec::with_capacity(
        ETH_HEADER_LEN + if tagged { 4 } else { 0 } + APP_HEADER_LEN + apdu.len(),
    );
    b.extend_from_slice(&header.dst_mac);
    b.extend_from_slice(&header.src_mac);
    if tagged {
        b.extend_from_slice(&VLAN_TPID.to_be_bytes());
        let tci = ((header.vlan_priority as u16 & 0x7) << 13) | (header.vlan_id & 0x0FFF);
        b.extend_from_slice(&tci.to_be_bytes());
    }
    b.extend_from_slice(&ethertype.to_be_bytes());
    b.extend_from_slice(&header.app_id.to_be_bytes());
    let length = (APP_HEADER_LEN + apdu.len()) as u16;
    b.extend_from_slice(&length.to_be_bytes());
    b.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // reserved1, reserved2
    b.extend_from_slice(apdu);
    b
}

/// Parses a frame, returning the header and the APDU bytes.
///
/// Returns `None` when the frame is too short or carries a different
/// Ethertype, which each profile maps onto its own "not my frame" error.
///
/// Some captures pad the frame, so a declared length that does not fit falls
/// back to the remaining bytes, as the Go parsers did.
pub fn unmarshal(b: &[u8], expect_ethertype: u16) -> Option<(LinkHeader, &[u8])> {
    if b.len() < ETH_HEADER_LEN {
        return None;
    }
    let mut header = LinkHeader {
        dst_mac: b[0..6].try_into().ok()?,
        src_mac: b[6..12].try_into().ok()?,
        ..Default::default()
    };
    let mut off = 12usize;
    let mut etype = u16::from_be_bytes([b[off], b[off + 1]]);
    if etype == VLAN_TPID {
        if b.len() < off + 6 {
            return None;
        }
        let tci = u16::from_be_bytes([b[off + 2], b[off + 3]]);
        header.vlan_id = tci & 0x0FFF;
        header.vlan_priority = (tci >> 13) as u8;
        off += 4;
        etype = u16::from_be_bytes([b[off], b[off + 1]]);
    }
    if etype != expect_ethertype {
        return None;
    }
    off += 2;
    if b.len() < off + APP_HEADER_LEN {
        return None;
    }
    header.app_id = u16::from_be_bytes([b[off], b[off + 1]]);
    let declared = u16::from_be_bytes([b[off + 2], b[off + 3]]) as usize;
    off += APP_HEADER_LEN;

    let apdu_len = match declared.checked_sub(APP_HEADER_LEN) {
        Some(n) if off + n <= b.len() => n,
        _ => b.len() - off,
    };
    Some((header, &b[off..off + apdu_len]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOSE: u16 = 0x88B8;
    const SV: u16 = 0x88BA;

    #[test]
    fn round_trip_untagged() {
        let h = LinkHeader {
            dst_mac: [1, 2, 3, 4, 5, 6],
            src_mac: [7, 8, 9, 10, 11, 12],
            app_id: 0x4000,
            ..Default::default()
        };
        let raw = marshal(&h, SV, b"payload");
        let (got, apdu) = unmarshal(&raw, SV).expect("parses");
        assert_eq!(got, h);
        assert_eq!(apdu, b"payload");
    }

    #[test]
    fn round_trip_tagged() {
        let h = LinkHeader {
            vlan_id: 42,
            vlan_priority: 4,
            app_id: 1,
            ..Default::default()
        };
        let raw = marshal(&h, GOOSE, b"x");
        assert_eq!(&raw[12..14], &VLAN_TPID.to_be_bytes());
        let (got, apdu) = unmarshal(&raw, GOOSE).expect("parses");
        assert_eq!(got.vlan_id, 42);
        assert_eq!(got.vlan_priority, 4);
        assert_eq!(apdu, b"x");
    }

    #[test]
    fn wrong_ethertype_is_rejected() {
        let raw = marshal(&LinkHeader::default(), GOOSE, b"x");
        assert!(unmarshal(&raw, SV).is_none());
        assert!(unmarshal(&raw, GOOSE).is_some());
    }

    #[test]
    fn short_frames_are_rejected() {
        assert!(unmarshal(&[0u8; 8], GOOSE).is_none());
        // Ethertype present but the application header is cut off.
        let mut b = vec![0u8; 16];
        b[12..14].copy_from_slice(&GOOSE.to_be_bytes());
        assert!(unmarshal(&b, GOOSE).is_none());
    }

    #[test]
    fn padded_frame_falls_back_to_remaining_bytes() {
        let mut raw = marshal(&LinkHeader::default(), GOOSE, &[0xAA; 4]);
        let len_off = ETH_HEADER_LEN + 2;
        raw[len_off..len_off + 2].copy_from_slice(&9999u16.to_be_bytes());
        let (_, apdu) = unmarshal(&raw, GOOSE).unwrap();
        assert_eq!(apdu, &[0xAA; 4]);
    }
}
