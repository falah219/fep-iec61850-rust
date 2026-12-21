//! The MMS Initiate and Conclude PDUs.
//!
//! Ported from `pkg/mms/initiate.go`.

use iec61850_ber as ber;

use crate::pdu::tag;

/// The negotiable MMS association parameters exchanged in the Initiate
/// handshake.
///
/// [`Default`] gives the typical IEC 61850 values (Go
/// `DefaultInitiateParams`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitiateParams {
    /// Maximum MMS PDU size.
    pub local_detail_calling: u32,
    /// Maximum outstanding calling services.
    pub max_serv_outstanding_calling: u16,
    /// Maximum outstanding called services.
    pub max_serv_outstanding_called: u16,
    /// Maximum data structure nesting level.
    pub data_structure_nesting_level: u8,
}

impl Default for InitiateParams {
    fn default() -> Self {
        Self {
            local_detail_calling: 65000,
            max_serv_outstanding_calling: 10,
            max_serv_outstanding_called: 10,
            data_structure_nesting_level: 10,
        }
    }
}

/// Encodes the negotiable parameters `[0]..[3]`
/// (Go `initiateParamsBody`).
///
/// They are INTEGERs, so they use signed two's-complement encoding: 65000 must
/// be `00 FD E8`, not `FD E8`, which a strict peer reads as negative.
fn initiate_params_body(p: &InitiateParams) -> Vec<u8> {
    let mut body = Vec::new();
    ber::tlv(
        &mut body,
        0x80,
        &ber::encode_int(p.local_detail_calling as i64),
    );
    ber::tlv(
        &mut body,
        0x81,
        &ber::encode_int(p.max_serv_outstanding_calling as i64),
    );
    ber::tlv(
        &mut body,
        0x82,
        &ber::encode_int(p.max_serv_outstanding_called as i64),
    );
    ber::tlv(
        &mut body,
        0x83,
        &ber::encode_int(p.data_structure_nesting_level as i64),
    );
    body
}

/// Encodes `InitRequestDetail` / `InitResponseDetail`: version 1, the
/// IEC 61850-8-1 parameter CBBs and the supported-services bit string
/// (Go `initDetail`).
///
/// These are the values libiec61850 advertises, which IEDs widely accept.
fn init_detail() -> Vec<u8> {
    let mut d = Vec::new();
    ber::tlv(&mut d, 0x80, &[0x01]); // proposedVersionNumber [0] = 1
    ber::tlv(&mut d, 0x81, &[0x05, 0xF1, 0x00]); // proposedParameterCBB [1]
    ber::tlv(
        &mut d,
        0x82, // servicesSupportedCalling [2]
        &[
            0x03, 0xEE, 0x1C, 0x00, 0x00, 0x04, 0x08, 0x00, 0x00, 0x79, 0xEF, 0x18,
        ],
    );
    d
}

/// Encodes an initiate-RequestPDU with the proposed parameters
/// (Go `buildInitiateRequest`).
pub fn build_initiate_request(p: &InitiateParams) -> Vec<u8> {
    let mut body = initiate_params_body(p);
    ber::tlv(&mut body, 0xA4, &init_detail()); // initRequestDetail [4]
    ber::tlv_vec(tag::INITIATE_REQ, &body)
}

/// Encodes an initiate-ResponsePDU echoing the agreed parameters
/// (Go `buildInitiateResponse`).
pub fn build_initiate_response(p: &InitiateParams) -> Vec<u8> {
    let mut body = initiate_params_body(p);
    ber::tlv(&mut body, 0xA4, &init_detail()); // initResponseDetail [4]
    ber::tlv_vec(tag::INITIATE_RESP, &body)
}

/// Decodes the negotiable parameters from an initiate PDU body
/// (Go `parseInitiate`).
///
/// Fields the peer omits keep their default, and a malformed field ends the
/// scan, as in Go.
pub fn parse_initiate(body: &[u8]) -> InitiateParams {
    let mut p = InitiateParams::default();
    let mut r = ber::Reader::new(body);
    while r.remaining() > 0 {
        let Ok((tag, v)) = r.read_tlv() else {
            return p;
        };
        match tag {
            0x80 => p.local_detail_calling = ber::decode_uint(v) as u32,
            0x81 => p.max_serv_outstanding_calling = ber::decode_uint(v) as u16,
            0x82 => p.max_serv_outstanding_called = ber::decode_uint(v) as u16,
            0x83 => p.data_structure_nesting_level = ber::decode_uint(v) as u8,
            _ => {}
        }
    }
    p
}

/// Encodes the association release request (Go `buildConcludeRequest`).
pub fn build_conclude_request() -> Vec<u8> {
    ber::tlv_vec(tag::CONCLUDE_REQ, &[])
}

/// Encodes the association release response (Go `buildConcludeResponse`).
pub fn build_conclude_response() -> Vec<u8> {
    ber::tlv_vec(tag::CONCLUDE_RESP, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdu::Envelope;

    #[test]
    fn initiate_round_trip() {
        let p = InitiateParams {
            local_detail_calling: 65000,
            max_serv_outstanding_calling: 5,
            max_serv_outstanding_called: 6,
            data_structure_nesting_level: 8,
        };
        let raw = build_initiate_request(&p);
        let env = Envelope::decode(&raw).expect("decode");
        assert_eq!(env.tag, tag::INITIATE_REQ);
        assert_eq!(parse_initiate(&env.raw), p);

        let raw = build_initiate_response(&p);
        let env = Envelope::decode(&raw).expect("decode");
        assert_eq!(env.tag, tag::INITIATE_RESP);
        assert_eq!(parse_initiate(&env.raw), p);
    }

    #[test]
    fn local_detail_keeps_a_sign_octet() {
        // 65000 must encode as 00 FD E8 so a strict peer does not read it as a
        // negative number.
        let raw = build_initiate_request(&InitiateParams::default());
        assert!(
            raw.windows(4).any(|w| w == [0x80, 0x03, 0x00, 0xFD]),
            "localDetailCalling should carry a 0x00 sign octet"
        );
        let env = Envelope::decode(&raw).unwrap();
        assert_eq!(parse_initiate(&env.raw).local_detail_calling, 65000);
    }

    #[test]
    fn init_detail_is_present() {
        let raw = build_initiate_request(&InitiateParams::default());
        let env = Envelope::decode(&raw).unwrap();
        let mut r = ber::Reader::new(&env.raw);
        let mut saw_detail = false;
        while r.remaining() > 0 {
            let (t, _) = r.read_tlv().unwrap();
            if t == 0xA4 {
                saw_detail = true;
            }
        }
        assert!(saw_detail, "initRequestDetail [4] is mandatory");
    }

    #[test]
    fn missing_fields_keep_defaults() {
        // A body carrying only localDetailCalling.
        let body = ber::tlv_vec(0x80, &ber::encode_int(1000));
        let p = parse_initiate(&body);
        assert_eq!(p.local_detail_calling, 1000);
        assert_eq!(
            p.max_serv_outstanding_calling,
            InitiateParams::default().max_serv_outstanding_calling
        );
    }

    #[test]
    fn conclude_pdus_are_empty_bodies() {
        let req = build_conclude_request();
        assert_eq!(req, vec![tag::CONCLUDE_REQ, 0x00]);
        let env = Envelope::decode(&req).unwrap();
        assert_eq!(env.tag, tag::CONCLUDE_REQ);

        let resp = build_conclude_response();
        assert_eq!(Envelope::decode(&resp).unwrap().tag, tag::CONCLUDE_RESP);
    }
}
