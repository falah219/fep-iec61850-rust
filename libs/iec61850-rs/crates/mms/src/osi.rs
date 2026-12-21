//! The OSI upper-layer stack between the COTP transport and the MMS PDUs, for
//! full-stack interoperability with third-party IEC 61850 implementations:
//!
//! ```text
//! ISO 8327 Session -> ISO 8823 Presentation -> ISO 8650 ACSE -> MMS
//! ```
//!
//! The association is established with a Session CONNECT carrying a
//! Presentation CP carrying an ACSE AARQ whose user-information is the MMS
//! Initiate PDU; the peer replies symmetrically with ACCEPT / CPA / AARE /
//! Initiate-Response. Afterwards each MMS PDU is carried in a Session
//! DATA-TRANSFER whose user data is a Presentation fully-encoded-data PDV for
//! the MMS presentation context.
//!
//! Ported from `pkg/mms/osi.go`.

use iec61850_ber as ber;

use crate::{MmsError, Result};

/// Object identifiers, as BER content octets.
pub mod oid {
    /// `1.0.9506.2.3` — the MMS application context.
    pub const MMS_APP_CONTEXT: &[u8] = &[0x28, 0xCA, 0x22, 0x02, 0x03];
    /// `1.0.9506.2.1` — the MMS abstract syntax.
    pub const MMS_ABSTRACT_SYNTAX: &[u8] = &[0x28, 0xCA, 0x22, 0x02, 0x01];
    /// `2.2.1.0.1` — `acse-as-id`.
    pub const ACSE_ABSTRACT_SYNTAX: &[u8] = &[0x52, 0x01, 0x00, 0x01];
    /// `2.1.1` — basic encoding rules.
    pub const BER_TRANSFER_SYNTAX: &[u8] = &[0x51, 0x01];
    /// `1.1.1.999.1` — the called AP title libiec61850 uses.
    pub const CALLED_AP_TITLE: &[u8] = &[0x29, 0x01, 0x87, 0x67, 0x01];
    /// `1.1.1.999` — the calling AP title libiec61850 uses.
    pub const CALLING_AP_TITLE: &[u8] = &[0x29, 0x01, 0x87, 0x67];
}

/// Default session selector (IEC 61850 / libiec61850 default).
pub const DEFAULT_SSEL: &[u8] = &[0x00, 0x01];
/// Default presentation selector.
pub const DEFAULT_PSEL: &[u8] = &[0x00, 0x00, 0x00, 0x01];

/// The default Transport selector (COTP TSAP): the IEC 61850 `0x0001`.
pub const DEFAULT_TSEL: &[u8] = &[0x00, 0x01];

/// Presentation context identifier of the ACSE syntax.
pub const PCTX_ACSE: i64 = 1;
/// Presentation context identifier of the MMS syntax.
pub const PCTX_MMS: i64 = 3;

// --- ACSE (ISO 8650) ------------------------------------------------------

/// `[APPLICATION 0]` — associate request.
pub const ACSE_AARQ: u8 = 0x60;
/// `[APPLICATION 1]` — associate response.
pub const ACSE_AARE: u8 = 0x61;
/// `[APPLICATION 2]` — release request.
pub const ACSE_RLRQ: u8 = 0x62;
/// `[APPLICATION 3]` — release response.
pub const ACSE_RLRE: u8 = 0x63;

/// Wraps an MMS Initiate request PDU in an ACSE AARQ (Go `buildAARQ`).
///
/// The called and calling AP titles and AE qualifiers carry the libiec61850
/// defaults (`1.1.1.999.1` / 12 and `1.1.1.999` / 12); several IEDs refuse an
/// AARQ without AP titles.
pub fn build_aarq(mms_initiate: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    // application-context-name [1] EXPLICIT OID
    ber::tlv(&mut body, 0xA1, &ber::tlv_vec(0x06, oid::MMS_APP_CONTEXT));
    ber::tlv(&mut body, 0xA2, &ber::tlv_vec(0x06, oid::CALLED_AP_TITLE));
    ber::tlv(&mut body, 0xA3, &ber::tlv_vec(0x02, &ber::encode_int(12)));
    ber::tlv(&mut body, 0xA6, &ber::tlv_vec(0x06, oid::CALLING_AP_TITLE));
    ber::tlv(&mut body, 0xA7, &ber::tlv_vec(0x02, &ber::encode_int(12)));
    // user-information [30] IMPLICIT Association-information
    ber::tlv(&mut body, 0xBE, &encode_user_information(mms_initiate));
    ber::tlv_vec(ACSE_AARQ, &body)
}

/// Wraps an MMS Initiate response PDU in an ACSE AARE (Go `buildAARE`).
pub fn build_aare(mms_initiate_resp: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    ber::tlv(&mut body, 0xA1, &ber::tlv_vec(0x06, oid::MMS_APP_CONTEXT));
    // result [2] EXPLICIT INTEGER (0 = accepted)
    ber::tlv(&mut body, 0xA2, &ber::tlv_vec(0x02, &ber::encode_int(0)));
    // result-source-diagnostic [3] EXPLICIT CHOICE acse-service-user [1] INTEGER 0
    let diag = ber::tlv_vec(0xA1, &ber::tlv_vec(0x02, &ber::encode_int(0)));
    ber::tlv(&mut body, 0xA3, &diag);
    ber::tlv(&mut body, 0xBE, &encode_user_information(mms_initiate_resp));
    ber::tlv_vec(ACSE_AARE, &body)
}

/// Builds the ACSE user-information value: a single EXTERNAL referencing the
/// MMS presentation context and carrying the MMS PDU as a single ASN.1 type
/// (Go `encodeUserInformation`).
pub fn encode_user_information(mms: &[u8]) -> Vec<u8> {
    let mut ext = Vec::new();
    // indirect-reference INTEGER = presentation-context-identifier (MMS)
    ber::tlv(&mut ext, 0x02, &ber::encode_int(PCTX_MMS));
    // encoding CHOICE single-ASN1-type [0]
    ber::tlv(&mut ext, 0xA0, mms);
    ber::tlv_vec(0x28, &ext) // EXTERNAL [UNIVERSAL 8]
}

/// Extracts the embedded MMS PDU from an AARQ/AARE, or returns the bytes
/// unchanged when they are already a bare MMS PDU (Go `parseACSE`).
pub fn parse_acse(b: &[u8]) -> Result<Vec<u8>> {
    let mut r = ber::Reader::new(b);
    let (tag, body) = r.read_tlv()?;
    if tag != ACSE_AARQ && tag != ACSE_AARE {
        return Ok(b.to_vec()); // not ACSE; assume raw MMS
    }
    let mut br = ber::Reader::new(body);
    while br.remaining() > 0 {
        let (t, v) = br.read_tlv()?;
        if t == 0xBE {
            // user-information
            return extract_external(v);
        }
    }
    Err(MmsError::Protocol("ACSE without user-information".into()))
}

/// Extracts the encoding value of the EXTERNAL inside an ACSE
/// user-information (Go `extractExternal`).
pub fn extract_external(user_info: &[u8]) -> Result<Vec<u8>> {
    let mut r = ber::Reader::new(user_info);
    let (tag, ext) = r.read_tlv()?; // EXTERNAL
    if tag != 0x28 {
        return Err(MmsError::Protocol(format!(
            "user-information without EXTERNAL (0x{tag:02x})"
        )));
    }
    let mut er = ber::Reader::new(ext);
    while er.remaining() > 0 {
        let (t, v) = er.read_tlv()?;
        // single-ASN1-type [0] / octet-aligned [1] / arbitrary [2]
        if t == 0xA0 || t == 0x81 || t == 0x82 {
            return Ok(v.to_vec());
        }
    }
    Err(MmsError::Protocol("EXTERNAL without encoding value".into()))
}

// --- Presentation (ISO 8823) ----------------------------------------------

/// Builds a Presentation CP-type carrying `acse_data` for the ACSE context
/// (Go `buildCP`).
pub fn build_cp(acse_data: &[u8]) -> Vec<u8> {
    let mut nm = Vec::new();
    ber::tlv(&mut nm, 0x81, DEFAULT_PSEL); // calling-presentation-selector [1]
    ber::tlv(&mut nm, 0x82, DEFAULT_PSEL); // called-presentation-selector [2]
                                           // presentation-context-definition-list [4] IMPLICIT Context-list
    ber::tlv(&mut nm, 0xA4, &context_definition_list());
    // user-data: fully-encoded-data with one PDV for the ACSE context.
    nm.extend_from_slice(&build_fully_encoded_data(PCTX_ACSE, acse_data));
    ber::tlv_vec(0x31, &presentation_connect_body(&nm)) // CP-type ::= SET
}

/// Builds a Presentation CPA-type (accept) (Go `buildCPA`).
pub fn build_cpa(acse_data: &[u8]) -> Vec<u8> {
    let mut nm = Vec::new();
    ber::tlv(&mut nm, 0x83, DEFAULT_PSEL); // responding-presentation-selector [3]
                                           // presentation-context-definition-result-list [5]: both contexts accepted
                                           // (result 0) with the BER transfer syntax.
    let one_result = || {
        let mut r = Vec::new();
        ber::tlv(&mut r, 0x80, &[0x00]);
        ber::tlv(&mut r, 0x81, oid::BER_TRANSFER_SYNTAX);
        ber::tlv_vec(0x30, &r)
    };
    let mut results = one_result();
    results.extend_from_slice(&one_result());
    ber::tlv(&mut nm, 0xA5, &results);
    nm.extend_from_slice(&build_fully_encoded_data(PCTX_ACSE, acse_data));
    ber::tlv_vec(0x31, &presentation_connect_body(&nm))
}

fn presentation_connect_body(normal_mode: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    // mode-selector [0] IMPLICIT SET { mode-value [0] INTEGER 1 (normal) }
    let mode_sel = ber::tlv_vec(0x80, &ber::encode_int(1));
    ber::tlv(&mut out, 0xA0, &mode_sel);
    // normal-mode-parameters [2] IMPLICIT SEQUENCE
    ber::tlv(&mut out, 0xA2, normal_mode);
    out
}

fn context_definition_list() -> Vec<u8> {
    let entry = |id: i64, abstract_syntax: &[u8]| {
        let mut e = Vec::new();
        ber::tlv(&mut e, 0x02, &ber::encode_int(id)); // context id
        ber::tlv(&mut e, 0x06, abstract_syntax); // abstract-syntax-name
        let transfer = ber::tlv_vec(0x06, oid::BER_TRANSFER_SYNTAX);
        ber::tlv(&mut e, 0x30, &transfer); // transfer-syntax-list
        ber::tlv_vec(0x30, &e) // SEQUENCE
    };
    let mut list = entry(PCTX_ACSE, oid::ACSE_ABSTRACT_SYNTAX);
    list.extend_from_slice(&entry(PCTX_MMS, oid::MMS_ABSTRACT_SYNTAX));
    list
}

/// Wraps `user_data` as a Presentation fully-encoded-data PDV for the given
/// presentation context (Go `buildFullyEncodedData`).
pub fn build_fully_encoded_data(ctx_id: i64, user_data: &[u8]) -> Vec<u8> {
    let mut pdv = Vec::new();
    ber::tlv(&mut pdv, 0x02, &ber::encode_int(ctx_id)); // context identifier
    ber::tlv(&mut pdv, 0xA0, user_data); // single-ASN1-type [0]
    let seq_of = ber::tlv_vec(0x30, &pdv); // SEQUENCE (PDV-list)
    ber::tlv_vec(0x61, &seq_of) // fully-encoded-data [APPLICATION 1]
}

/// Extracts the user data of the first PDV-list
/// (Go `parseFullyEncodedData`).
pub fn parse_fully_encoded_data(b: &[u8]) -> Result<Vec<u8>> {
    let mut r = ber::Reader::new(b);
    let (tag, seq_of) = r.read_tlv()?;
    if tag != 0x61 {
        return Err(MmsError::Protocol(format!(
            "expected fully-encoded-data, got 0x{tag:02x}"
        )));
    }
    let mut sr = ber::Reader::new(seq_of);
    let (_, pdv) = sr.read_tlv()?; // first PDV-list SEQUENCE
    let mut pr = ber::Reader::new(pdv);
    while pr.remaining() > 0 {
        let (t, v) = pr.read_tlv()?;
        if t == 0xA0 || t == 0x81 || t == 0x82 {
            // encoding value
            return Ok(v.to_vec());
        }
    }
    Err(MmsError::Protocol("PDV-list without value".into()))
}

/// Extracts the ACSE user data from a CP/CPA PDU
/// (Go `parsePresentationConnect`).
pub fn parse_presentation_connect(b: &[u8]) -> Result<Vec<u8>> {
    let mut r = ber::Reader::new(b);
    let (tag, body) = r.read_tlv()?;
    if tag != 0x31 {
        return Err(MmsError::Protocol(format!(
            "expected presentation CP/CPA SET, got 0x{tag:02x}"
        )));
    }
    let mut br = ber::Reader::new(body);
    while br.remaining() > 0 {
        let (t, v) = br.read_tlv()?;
        if t == 0xA2 {
            // normal-mode-parameters
            return acse_from_normal_mode(v);
        }
    }
    Err(MmsError::Protocol(
        "CP without normal-mode-parameters".into(),
    ))
}

fn acse_from_normal_mode(b: &[u8]) -> Result<Vec<u8>> {
    let mut r = ber::Reader::new(b);
    while r.remaining() > 0 {
        let (t, v) = r.read_tlv()?;
        if t == 0x61 {
            // user-data fully-encoded-data
            return parse_fully_encoded_data(&ber::tlv_vec(0x61, v));
        }
    }
    Err(MmsError::Protocol("normal-mode without user-data".into()))
}

// --- Session (ISO 8327) ---------------------------------------------------

/// Session SPDU identifiers.
pub mod spdu {
    /// CONNECT.
    pub const CN: u8 = 0x0D;
    /// ACCEPT.
    pub const AC: u8 = 0x0E;
    /// DATA TRANSFER.
    pub const DT: u8 = 0x01;
    /// GIVE TOKENS (same SI as DT; distinguished by position).
    pub const GT: u8 = 0x01;
    /// REFUSE.
    pub const RF: u8 = 0x0C;
    /// FINISH.
    pub const FN: u8 = 0x09;
    /// DISCONNECT.
    pub const DN: u8 = 0x0A;
    /// ABORT.
    pub const AB: u8 = 0x19;
}

/// Builds a CONNECT SPDU carrying presentation user data
/// (Go `buildSessionConnect`).
pub fn build_session_connect(pres: &[u8]) -> Vec<u8> {
    session_connect_accept(spdu::CN, pres)
}

/// Builds an ACCEPT SPDU carrying presentation user data
/// (Go `buildSessionAccept`).
pub fn build_session_accept(pres: &[u8]) -> Vec<u8> {
    session_connect_accept(spdu::AC, pres)
}

fn session_connect_accept(si: u8, pres: &[u8]) -> Vec<u8> {
    let mut params = Vec::new();
    // Connect/Accept Item (PGI 5): Protocol Options (PI 19) = 0,
    // Version (PI 22) = 2.
    let mut cai = session_param(0x13, &[0x00]);
    cai.extend_from_slice(&session_param(0x16, &[0x02]));
    params.extend_from_slice(&session_param(0x05, &cai));
    // Session Requirement (PI 20) = duplex (0x0002).
    params.extend_from_slice(&session_param(0x14, &[0x00, 0x02]));
    if si == spdu::CN {
        params.extend_from_slice(&session_param(0x33, DEFAULT_SSEL)); // Calling
        params.extend_from_slice(&session_param(0x34, DEFAULT_SSEL)); // Called
    } else {
        params.extend_from_slice(&session_param(0x34, DEFAULT_SSEL)); // Responding
    }
    // User Data (PGI 193 = 0xC1).
    params.extend_from_slice(&session_param(0xC1, pres));

    let mut out = vec![si];
    out.extend_from_slice(&session_li(params.len()));
    out.extend_from_slice(&params);
    out
}

/// Encodes a session parameter unit with its length indicator
/// (Go `sessionParam` / `sessionPGI`).
fn session_param(pi: u8, val: &[u8]) -> Vec<u8> {
    let mut out = vec![pi];
    out.extend_from_slice(&session_li(val.len()));
    out.extend_from_slice(val);
    out
}

/// Encodes a session length indicator: short form below 255, otherwise
/// `0xFF` plus two bytes (Go `sessionLI`).
fn session_li(n: usize) -> Vec<u8> {
    if n < 255 {
        vec![n as u8]
    } else {
        vec![0xFF, (n >> 8) as u8, n as u8]
    }
}

/// Returns the presentation user data from a CONNECT/ACCEPT SPDU
/// (Go `parseSessionConnect`).
pub fn parse_session_connect(b: &[u8]) -> Result<Vec<u8>> {
    if b.len() < 2 {
        return Err(MmsError::Protocol("short session SPDU".into()));
    }
    let si = b[0];
    match si {
        spdu::AB => {
            return Err(MmsError::Protocol(
                "association aborted by peer (session ABORT SPDU) — check OSI selectors \
                 (TSEL/SSEL/PSEL), AP-title/AE-qualifier and authentication required by the IED"
                    .into(),
            ))
        }
        spdu::RF => {
            return Err(MmsError::Protocol(
                "association refused by peer (session REFUSE SPDU)".into(),
            ))
        }
        spdu::FN | spdu::DN => {
            return Err(MmsError::Protocol(format!(
                "peer closed the session (SPDU 0x{si:02x}) instead of accepting"
            )))
        }
        _ => {}
    }
    if si != spdu::CN && si != spdu::AC {
        return Err(MmsError::Protocol(format!(
            "expected session CN/AC, got 0x{si:02x}"
        )));
    }
    let params = session_params(&b[1..])?;
    find_session_param(&params, 0xC1)
        .ok_or_else(|| MmsError::Protocol("session CONNECT without user data".into()))
}

/// One session parameter unit.
#[derive(Debug, Clone)]
struct SParam {
    code: u8,
    val: Vec<u8>,
}

fn session_params(b: &[u8]) -> Result<Vec<SParam>> {
    if b.is_empty() {
        return Err(MmsError::Protocol("empty session params".into()));
    }
    // The first byte after SI is the overall LI; then the parameter field.
    let (li, rest) = read_session_li(b)?;
    let li = li.min(rest.len());
    walk_session_units(&rest[..li])
}

fn walk_session_units(b: &[u8]) -> Result<Vec<SParam>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        let code = b[i];
        let (li, rest) = read_session_li(&b[i + 1..])?;
        let consumed = (b.len() - (i + 1)) - rest.len();
        if li > rest.len() {
            return Err(MmsError::Protocol("session param overruns".into()));
        }
        out.push(SParam {
            code,
            val: rest[..li].to_vec(),
        });
        i += 1 + consumed + li;
    }
    Ok(out)
}

fn find_session_param(params: &[SParam], code: u8) -> Option<Vec<u8>> {
    for p in params {
        if p.code == code || p.code == 0xC1 {
            // User data may be nested inside a PGI group, so the 0xC1 group is
            // accepted whichever code was asked for, as in Go.
            return Some(p.val.clone());
        }
    }
    None
}

fn read_session_li(b: &[u8]) -> Result<(usize, &[u8])> {
    if b.is_empty() {
        return Err(MmsError::Protocol("truncated session LI".into()));
    }
    if b[0] != 0xFF {
        return Ok((b[0] as usize, &b[1..]));
    }
    if b.len() < 3 {
        return Err(MmsError::Protocol("truncated extended session LI".into()));
    }
    Ok((((b[1] as usize) << 8) | b[2] as usize, &b[3..]))
}

/// Session data-transfer prefix: GIVE-TOKENS (SI=1, LI=0) then DATA-TRANSFER
/// (SI=1, LI=0), followed by the presentation user data.
pub const SESSION_DATA_PREFIX: [u8; 4] = [spdu::GT, 0x00, spdu::DT, 0x00];

/// Wraps presentation data in a session DATA-TRANSFER
/// (Go `wrapSessionData`).
pub fn wrap_session_data(pres: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SESSION_DATA_PREFIX.len() + pres.len());
    out.extend_from_slice(&SESSION_DATA_PREFIX);
    out.extend_from_slice(pres);
    out
}

/// Strips the two session SPDU headers from a DATA-TRANSFER
/// (Go `stripSessionData`).
pub fn strip_session_data(b: &[u8]) -> Result<&[u8]> {
    let mut i = 0usize;
    for _ in 0..2 {
        if i + 2 > b.len() {
            return Err(MmsError::Protocol("short session data header".into()));
        }
        let li = b[i + 1] as usize;
        i += 2 + li;
    }
    if i > b.len() {
        return Err(MmsError::Protocol("session data overruns".into()));
    }
    Ok(&b[i..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::initiate::{build_initiate_request, InitiateParams};
    use crate::pdu::{self, Envelope};

    /// Port of `TestACSECarriesMMSAppContext`.
    #[test]
    fn acse_carries_the_mms_app_context() {
        let initiate = build_initiate_request(&InitiateParams::default());
        let aarq = build_aarq(&initiate);
        assert!(
            aarq.windows(oid::MMS_APP_CONTEXT.len())
                .any(|w| w == oid::MMS_APP_CONTEXT),
            "AARQ missing MMS application-context OID"
        );
        let mms = parse_acse(&aarq).expect("parse_acse");
        let env = Envelope::decode(&mms).expect("decode");
        assert_eq!(
            env.tag,
            pdu::tag::INITIATE_REQ,
            "embedded PDU is not an initiate request"
        );
    }

    /// Port of `TestPresentationRoundTrip`.
    #[test]
    fn presentation_round_trip() {
        let payload = [0xA0u8, 0x03, 0x02, 0x01, 0x2A]; // arbitrary MMS-like TLV
        let pres = build_fully_encoded_data(PCTX_MMS, &payload);
        let got = parse_fully_encoded_data(&pres).expect("parse");
        assert_eq!(got, payload);

        // Session data wrap and unwrap.
        let wrapped = wrap_session_data(&pres);
        let unwrapped = strip_session_data(&wrapped).expect("session strip");
        assert_eq!(unwrapped, &pres[..]);
    }

    #[test]
    fn aare_round_trip() {
        let resp = crate::initiate::build_initiate_response(&InitiateParams::default());
        let aare = build_aare(&resp);
        let mms = parse_acse(&aare).unwrap();
        let env = Envelope::decode(&mms).unwrap();
        assert_eq!(env.tag, pdu::tag::INITIATE_RESP);
    }

    #[test]
    fn bare_mms_passes_through_parse_acse() {
        let initiate = build_initiate_request(&InitiateParams::default());
        assert_eq!(parse_acse(&initiate).unwrap(), initiate);
    }

    #[test]
    fn acse_without_user_information_is_an_error() {
        let body = ber::tlv_vec(0xA1, &ber::tlv_vec(0x06, oid::MMS_APP_CONTEXT));
        let aarq = ber::tlv_vec(ACSE_AARQ, &body);
        assert!(parse_acse(&aarq).is_err());
    }

    #[test]
    fn cp_and_cpa_carry_the_acse_data() {
        let acse = build_aarq(&build_initiate_request(&InitiateParams::default()));
        let cp = build_cp(&acse);
        assert_eq!(parse_presentation_connect(&cp).unwrap(), acse);

        let acse_resp = build_aare(&crate::initiate::build_initiate_response(
            &InitiateParams::default(),
        ));
        let cpa = build_cpa(&acse_resp);
        assert_eq!(parse_presentation_connect(&cpa).unwrap(), acse_resp);
    }

    #[test]
    fn presentation_requires_the_set_tag() {
        let bad = ber::tlv_vec(0x30, &[]);
        assert!(parse_presentation_connect(&bad).is_err());
    }

    #[test]
    fn session_connect_round_trip() {
        let pres = build_fully_encoded_data(PCTX_ACSE, &[0x01, 0x02]);
        let cn = build_session_connect(&pres);
        assert_eq!(cn[0], spdu::CN);
        assert_eq!(parse_session_connect(&cn).unwrap(), pres);

        let ac = build_session_accept(&pres);
        assert_eq!(ac[0], spdu::AC);
        assert_eq!(parse_session_connect(&ac).unwrap(), pres);
    }

    #[test]
    fn session_rejections_are_described() {
        for (si, needle) in [
            (spdu::AB, "aborted"),
            (spdu::RF, "refused"),
            (spdu::FN, "closed the session"),
            (spdu::DN, "closed the session"),
        ] {
            let err = parse_session_connect(&[si, 0x00]).unwrap_err();
            assert!(err.to_string().contains(needle), "{si:#04x}: {err}");
        }
        // An unexpected SI is reported with its value.
        let err = parse_session_connect(&[0x42, 0x00]).unwrap_err();
        assert!(err.to_string().contains("0x42"), "got {err}");
        assert!(parse_session_connect(&[spdu::CN]).is_err(), "too short");
    }

    #[test]
    fn session_long_length_indicator() {
        // A payload over 255 bytes forces the extended LI form.
        let pres = build_fully_encoded_data(PCTX_MMS, &vec![0x5A; 400]);
        let cn = build_session_connect(&pres);
        assert_eq!(parse_session_connect(&cn).unwrap(), pres);
    }

    #[test]
    fn strip_session_data_rejects_short_input() {
        assert!(strip_session_data(&[0x01]).is_err());
        assert!(strip_session_data(&[0x01, 0x00]).is_err());
        // Exactly the two headers and nothing else is an empty payload.
        assert!(strip_session_data(&SESSION_DATA_PREFIX).unwrap().is_empty());
    }

    #[test]
    fn external_encoding_alternatives_are_accepted() {
        // octet-aligned [1] instead of single-ASN1-type [0].
        let mut ext = Vec::new();
        ber::tlv(&mut ext, 0x02, &ber::encode_int(PCTX_MMS));
        ber::tlv(&mut ext, 0x81, b"payload");
        let user_info = ber::tlv_vec(0x28, &ext);
        assert_eq!(extract_external(&user_info).unwrap(), b"payload");

        // A user-information that is not an EXTERNAL is rejected.
        assert!(extract_external(&ber::tlv_vec(0x30, b"x")).is_err());
    }
}

// --- OSI addressing (IEC 61850-8-1 Annex A) --------------------------------

/// One side's OSI address: the ACSE AP title and AE qualifier, and the
/// Presentation, Session and Transport selectors.
///
/// IEDs vary in how strictly they check these. Many accept the defaults below;
/// some refuse an association whose called AP title or selectors do not match
/// what their configuration says, so a client has to be able to set either its
/// own (calling) address or the device's (called) address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsiAddress {
    /// The AP title, as the content octets of an OBJECT IDENTIFIER.
    pub ap_title: Vec<u8>,
    /// The AE qualifier.
    pub ae_qualifier: i64,
    /// The Presentation selector (ISO 8823), 1–16 octets.
    pub p_selector: Vec<u8>,
    /// The Session selector (ISO 8327), 1–16 octets.
    pub s_selector: Vec<u8>,
    /// The Transport selector (COTP TSAP), 1–4 octets.
    pub t_selector: Vec<u8>,
}

impl OsiAddress {
    /// The local (calling) defaults: AP title `1.1.1.999`, AE qualifier 12.
    pub fn local_default() -> Self {
        Self {
            ap_title: oid::CALLING_AP_TITLE.to_vec(),
            ae_qualifier: 12,
            p_selector: DEFAULT_PSEL.to_vec(),
            s_selector: DEFAULT_SSEL.to_vec(),
            t_selector: DEFAULT_TSEL.to_vec(),
        }
    }

    /// The remote (called) defaults: AP title `1.1.1.999.1`, AE qualifier 12.
    pub fn remote_default() -> Self {
        Self {
            ap_title: oid::CALLED_AP_TITLE.to_vec(),
            ae_qualifier: 12,
            p_selector: DEFAULT_PSEL.to_vec(),
            s_selector: DEFAULT_SSEL.to_vec(),
            t_selector: DEFAULT_TSEL.to_vec(),
        }
    }

    /// Sets the AP title from a dotted OID such as `1.1.1.999.1`.
    ///
    /// Returns an error naming the problem, so a caller can log it and keep
    /// the default rather than failing to connect at all.
    pub fn set_ap_title(&mut self, dotted: &str) -> std::result::Result<(), String> {
        self.ap_title = encode_oid(dotted)?;
        Ok(())
    }

    /// The AP title as a dotted OID.
    pub fn ap_title_dotted(&self) -> String {
        decode_oid(&self.ap_title)
    }
}

/// Both sides' OSI addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsiAddresses {
    /// This client's own address, sent as the calling party.
    pub local: OsiAddress,
    /// The device's address, sent as the called party.
    pub remote: OsiAddress,
}

impl Default for OsiAddresses {
    fn default() -> Self {
        Self {
            local: OsiAddress::local_default(),
            remote: OsiAddress::remote_default(),
        }
    }
}

/// Encodes a dotted OID as BER content octets.
///
/// The first two arcs share one octet (`40 * arc1 + arc2`); the rest are
/// base-128 with the continuation bit set on every octet but the last.
pub fn encode_oid(dotted: &str) -> std::result::Result<Vec<u8>, String> {
    let arcs: std::result::Result<Vec<u64>, String> = dotted
        .split('.')
        .map(|p| {
            p.parse::<u64>()
                .map_err(|_| format!("{dotted:?}: {p:?} is not a number"))
        })
        .collect();
    let arcs = arcs?;
    if arcs.len() < 2 {
        return Err(format!("{dotted:?}: an OID needs at least two arcs"));
    }
    if arcs[0] > 2 {
        return Err(format!("{dotted:?}: the first arc must be 0, 1 or 2"));
    }
    if arcs[0] < 2 && arcs[1] > 39 {
        return Err(format!(
            "{dotted:?}: the second arc must be below 40 under arc {}",
            arcs[0]
        ));
    }
    let mut out = Vec::new();
    push_base128(&mut out, arcs[0] * 40 + arcs[1]);
    for arc in &arcs[2..] {
        push_base128(&mut out, *arc);
    }
    Ok(out)
}

fn push_base128(out: &mut Vec<u8>, mut v: u64) {
    let mut buf = [0u8; 10];
    let mut n = 0;
    loop {
        buf[n] = (v & 0x7F) as u8;
        n += 1;
        v >>= 7;
        if v == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        out.push(if i == 0 { buf[i] } else { buf[i] | 0x80 });
    }
}

/// Decodes BER OID content octets to a dotted string.
pub fn decode_oid(content: &[u8]) -> String {
    let mut arcs: Vec<u64> = Vec::new();
    let mut acc: u64 = 0;
    let mut started = false;
    for b in content {
        acc = (acc << 7) | (b & 0x7F) as u64;
        if b & 0x80 == 0 {
            if !started {
                started = true;
                let first = (acc / 40).min(2);
                arcs.push(first);
                arcs.push(acc - first * 40);
            } else {
                arcs.push(acc);
            }
            acc = 0;
        }
    }
    arcs.iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

/// Parses a selector written as space-separated two-digit hex octets, the form
/// libiec61850's configuration and the FEP's database both use: `"00 01"`.
pub fn parse_selector(s: &str, max: usize) -> std::result::Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for tok in s.split_whitespace() {
        if tok.len() != 2 {
            return Err(format!("{s:?}: {tok:?} is not a two-digit hex octet"));
        }
        out.push(
            u8::from_str_radix(tok, 16)
                .map_err(|_| format!("{s:?}: {tok:?} is not a two-digit hex octet"))?,
        );
    }
    if out.is_empty() || out.len() > max {
        return Err(format!(
            "{s:?}: a selector needs 1 to {max} octets, got {}",
            out.len()
        ));
    }
    Ok(out)
}

/// Wraps an MMS Initiate request in an AARQ carrying the given addresses.
pub fn build_aarq_with(addrs: &OsiAddresses, mms_initiate: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    ber::tlv(&mut body, 0xA1, &ber::tlv_vec(0x06, oid::MMS_APP_CONTEXT));
    ber::tlv(&mut body, 0xA2, &ber::tlv_vec(0x06, &addrs.remote.ap_title));
    ber::tlv(
        &mut body,
        0xA3,
        &ber::tlv_vec(0x02, &ber::encode_int(addrs.remote.ae_qualifier)),
    );
    ber::tlv(&mut body, 0xA6, &ber::tlv_vec(0x06, &addrs.local.ap_title));
    ber::tlv(
        &mut body,
        0xA7,
        &ber::tlv_vec(0x02, &ber::encode_int(addrs.local.ae_qualifier)),
    );
    ber::tlv(&mut body, 0xBE, &encode_user_information(mms_initiate));
    ber::tlv_vec(ACSE_AARQ, &body)
}

/// Builds a Presentation CP-type with the given Presentation selectors.
pub fn build_cp_with(addrs: &OsiAddresses, acse_data: &[u8]) -> Vec<u8> {
    let mut nm = Vec::new();
    ber::tlv(&mut nm, 0x81, &addrs.local.p_selector);
    ber::tlv(&mut nm, 0x82, &addrs.remote.p_selector);
    ber::tlv(&mut nm, 0xA4, &context_definition_list());
    nm.extend_from_slice(&build_fully_encoded_data(PCTX_ACSE, acse_data));
    ber::tlv_vec(0x31, &presentation_connect_body(&nm))
}

/// Builds a CONNECT SPDU with the given Session selectors.
pub fn build_session_connect_with(addrs: &OsiAddresses, pres: &[u8]) -> Vec<u8> {
    let mut params = Vec::new();
    let mut cai = session_param(0x13, &[0x00]);
    cai.extend_from_slice(&session_param(0x16, &[0x02]));
    params.extend_from_slice(&session_param(0x05, &cai));
    params.extend_from_slice(&session_param(0x14, &[0x00, 0x02]));
    params.extend_from_slice(&session_param(0x33, &addrs.local.s_selector));
    params.extend_from_slice(&session_param(0x34, &addrs.remote.s_selector));
    params.extend_from_slice(&session_param(0xC1, pres));

    let mut out = vec![spdu::CN];
    out.extend_from_slice(&session_li(params.len()));
    out.extend_from_slice(&params);
    out
}

#[cfg(test)]
mod addressing_tests {
    use super::*;

    #[test]
    fn an_object_identifier_survives_a_round_trip() {
        // The first two arcs share one octet: 1*40 + 1 = 41.
        assert_eq!(encode_oid("1.1.1.999.1").unwrap(), oid::CALLED_AP_TITLE);
        assert_eq!(encode_oid("1.1.1.999").unwrap(), oid::CALLING_AP_TITLE);
        assert_eq!(decode_oid(oid::CALLED_AP_TITLE), "1.1.1.999.1");

        for dotted in ["1.3.9999.13", "2.16.840.1.113883", "0.4.0.127", "1.2"] {
            let encoded = encode_oid(dotted).expect(dotted);
            assert_eq!(decode_oid(&encoded), dotted, "round trip of {dotted}");
        }
    }

    #[test]
    fn a_malformed_object_identifier_is_refused_with_a_reason() {
        for bad in ["1", "", "1.1.x", "3.1.1", "1.40.1"] {
            let err = encode_oid(bad).expect_err(bad);
            assert!(!err.is_empty(), "{bad} should explain itself");
        }
        // Arc 2 may exceed 39 only under the joint-iso-itu-t arc.
        assert!(encode_oid("2.100.3").is_ok());
    }

    #[test]
    fn selectors_are_parsed_as_hex_octets() {
        assert_eq!(parse_selector("00 01", 4).unwrap(), vec![0x00, 0x01]);
        assert_eq!(parse_selector("00 00 00 01", 4).unwrap(), vec![0, 0, 0, 1]);
        assert_eq!(parse_selector("ab", 2).unwrap(), vec![0xAB]);
        // Case does not matter, and extra spacing is forgiven.
        assert_eq!(parse_selector("  0A   0b ", 4).unwrap(), vec![0x0A, 0x0B]);

        for bad in ["", "0", "001", "0 1", "zz", "00 01 02 03 04"] {
            assert!(parse_selector(bad, 4).is_err(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn the_defaults_are_the_titles_most_ieds_expect() {
        let a = OsiAddresses::default();
        assert_eq!(a.local.ap_title_dotted(), "1.1.1.999");
        assert_eq!(a.remote.ap_title_dotted(), "1.1.1.999.1");
        assert_eq!(a.local.ae_qualifier, 12);
        assert_eq!(a.remote.ae_qualifier, 12);
        assert_eq!(a.local.t_selector, DEFAULT_TSEL);
        assert_eq!(a.local.s_selector, DEFAULT_SSEL);
        assert_eq!(a.remote.p_selector, DEFAULT_PSEL);
    }

    #[test]
    fn the_default_addresses_build_the_same_pdus_as_before() {
        // The parameterised builders must not change the wire format for a
        // caller that sets no addresses.
        let a = OsiAddresses::default();
        let initiate = b"mms".as_slice();
        assert_eq!(build_aarq_with(&a, initiate), build_aarq(initiate));
        assert_eq!(build_cp_with(&a, initiate), build_cp(initiate));
        assert_eq!(
            build_session_connect_with(&a, initiate),
            build_session_connect(initiate)
        );
        assert_eq!(
            crate::isotp::build_cotp_connect_with(0xE0, 1, 0, DEFAULT_TSEL, DEFAULT_TSEL),
            crate::isotp::build_cotp_connect(0xE0, 1, 0)
        );
    }

    #[test]
    fn a_configured_ap_title_replaces_the_default() {
        let mut addr = OsiAddress::remote_default();
        addr.set_ap_title("1.3.9999.13").expect("a valid OID");
        assert_eq!(addr.ap_title_dotted(), "1.3.9999.13");

        // A bad title leaves the previous value in place, so a caller that
        // logs the error still connects with the default.
        let before = addr.ap_title.clone();
        assert!(addr.set_ap_title("not-an-oid").is_err());
        assert_eq!(addr.ap_title, before);
    }

    #[test]
    fn a_transport_selector_of_another_length_fits_the_cotp_variable_part() {
        let cr = crate::isotp::build_cotp_connect_with(0xE0, 1, 0, &[0x00, 0x02, 0x03], &[0x07]);
        // LI, then the 6-octet fixed part, then the variable part.
        assert_eq!(cr[0] as usize, cr.len() - 1);
        assert_eq!(&cr[7..12], &[0xC1, 0x03, 0x00, 0x02, 0x03]);
        assert_eq!(&cr[12..15], &[0xC2, 0x01, 0x07]);
        assert_eq!(&cr[15..], &[0xC0, 0x01, 0x0A]);
    }
}
