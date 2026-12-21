//! IEC 62351-6 authentication value carried after the `savPdu`.
//!
//! Ported from `pkg/sv/auth.go`, which was a copy of the GOOSE version; the
//! implementation mirrors the GOOSE one in spirit but is kept here so the SV
//! crate does not depend on the GOOSE crate.

use iec61850_ber as ber;
pub use iec61850_security::Authenticator;

/// The context tag carrying the IEC 62351-6 authentication value.
pub const SIGNATURE_TAG: u8 = 0x85;

/// Returns the APDU with an authentication TLV appended
/// (Go `appendSignature`).
pub fn append_signature(apdu: &[u8], auth: Option<&dyn Authenticator>) -> Vec<u8> {
    match auth {
        None => apdu.to_vec(),
        Some(auth) => {
            let sig = auth.tag(apdu);
            let mut out = Vec::with_capacity(apdu.len() + sig.len() + 2);
            out.extend_from_slice(apdu);
            ber::tlv(&mut out, SIGNATURE_TAG, &sig);
            out
        }
    }
}

/// Separates the `savPdu` from an optional trailing signature TLV
/// (Go `splitSignature`).
pub fn split_signature(b: &[u8]) -> (&[u8], Option<&[u8]>) {
    let mut r = ber::Reader::new(b);
    if r.read_tlv().is_err() {
        return (b, None);
    }
    let end = r.pos();
    let apdu = &b[..end];
    if end < b.len() {
        let mut sr = ber::Reader::new(&b[end..]);
        if let Ok((tag, v)) = sr.read_tlv() {
            if tag == SIGNATURE_TAG {
                return (apdu, Some(v));
            }
        }
    }
    (apdu, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdu::{Asdu, Channel, Pdu};
    use iec61850_security::HmacAuthenticator;

    /// Port of `TestSVAuthentication`.
    #[test]
    fn sv_authentication() {
        let auth = HmacAuthenticator::new(b"sv-group-key-000000000000000000000".to_vec(), 16);
        let pdu = Pdu::single(Asdu {
            sv_id: "IED1_SV".into(),
            conf_rev: 1,
            channels: vec![Channel::new(100)],
            ..Default::default()
        });
        let apdu = pdu.encode_apdu();
        let signed = append_signature(&apdu, Some(&auth));

        let (body, sig) = split_signature(&signed);
        let sig = sig.expect("expected a signature to be present");
        assert!(auth.verify(body, sig), "valid signature failed to verify");

        // Tamper with the body: verification must fail.
        let mut tampered = body.to_vec();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert!(
            !auth.verify(&tampered, sig),
            "tampered body must not verify"
        );

        // The decodable APDU is still the savPdu portion.
        Pdu::decode_apdu(&apdu).expect("apdu decode");
        Pdu::decode_apdu(body).expect("signed apdu body still decodes");
    }

    #[test]
    fn unsigned_apdu_yields_no_signature() {
        let apdu = Pdu::single(Asdu::default()).encode_apdu();
        assert_eq!(append_signature(&apdu, None), apdu);
        assert!(split_signature(&apdu).1.is_none());
    }
}
