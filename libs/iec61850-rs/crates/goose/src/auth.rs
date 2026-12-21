//! IEC 62351-6 authentication value carried after the `goosePdu`.
//!
//! Ported from `pkg/goose/auth.go`. The `Authenticator` trait itself lives in
//! `iec61850-security` so that one implementation can serve GOOSE, Sampled
//! Values and future profiles without a dependency cycle.

use iec61850_ber as ber;
pub use iec61850_security::Authenticator;

/// The context tag carrying the IEC 62351-6 authentication value appended
/// after the `goosePdu`.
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

/// Separates the `goosePdu` from an optional trailing signature TLV
/// (Go `splitSignature`).
///
/// Returns the APDU and, when present, the authentication value.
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
    use iec61850_security::HmacAuthenticator;

    fn apdu() -> Vec<u8> {
        let mut v = Vec::new();
        ber::tlv(&mut v, 0x61, b"a goosePdu body");
        v
    }

    #[test]
    fn signature_round_trip() {
        let auth = HmacAuthenticator::new(b"group-key".to_vec(), 16);
        let plain = apdu();
        let signed = append_signature(&plain, Some(&auth));
        assert!(signed.len() > plain.len());

        let (body, sig) = split_signature(&signed);
        assert_eq!(body, &plain[..]);
        let sig = sig.expect("signature present");
        assert_eq!(sig.len(), 16);
        assert!(auth.verify(body, sig));
    }

    #[test]
    fn unsigned_apdu_yields_no_signature() {
        let plain = apdu();
        assert_eq!(append_signature(&plain, None), plain);
        let (body, sig) = split_signature(&plain);
        assert_eq!(body, &plain[..]);
        assert!(sig.is_none());
    }

    #[test]
    fn trailing_bytes_that_are_not_a_signature_are_ignored() {
        let mut b = apdu();
        b.extend_from_slice(&[0x9F, 0x02, 0xAA, 0xBB]); // some other TLV
        let (_, sig) = split_signature(&b);
        assert!(sig.is_none());
    }

    #[test]
    fn malformed_input_is_returned_whole() {
        let (body, sig) = split_signature(&[0x61]);
        assert_eq!(body, &[0x61]);
        assert!(sig.is_none());
    }

    #[test]
    fn tampered_body_fails_verification() {
        let auth = HmacAuthenticator::new(b"k".to_vec(), 16);
        let signed = append_signature(&apdu(), Some(&auth));
        let mut tampered = signed.clone();
        tampered[4] ^= 0xff;
        let (body, sig) = split_signature(&tampered);
        assert!(!auth.verify(body, sig.unwrap()));
    }
}
