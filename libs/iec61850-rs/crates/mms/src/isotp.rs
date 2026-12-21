//! TPKT (RFC 1006) framing and the ISO 8073 COTP class-0 transport.
//!
//! Ported from `pkg/mms/isotp.go`. Each `send`/`recv` moves one MMS PDU
//! (a TSDU), segmented into DT TPDUs no larger than the negotiated TPDU size.

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::{MmsError, Result};

/// The fixed RFC 1006 TPKT header size.
pub const TPKT_HEADER_LEN: usize = 4;

/// The TPDU size this stack proposes (parameter value `0x0A`).
pub const DEFAULT_TPDU_SIZE: usize = 1024;

/// Bounds reassembly so a misbehaving peer cannot grow memory for ever.
pub const MAX_TSDU: usize = 16 << 20;

/// COTP TPDU type codes (high nibble).
pub mod cotp {
    /// Connection Request.
    pub const CR: u8 = 0xE0;
    /// Connection Confirm.
    pub const CC: u8 = 0xD0;
    /// Data.
    pub const DT: u8 = 0xF0;
    /// Disconnect Request.
    pub const DR: u8 = 0x80;
}

/// Frames `payload` in a TPKT packet and writes it.
pub async fn write_tpkt<W: AsyncWrite + Unpin>(w: &mut W, payload: &[u8]) -> Result<()> {
    let total = TPKT_HEADER_LEN + payload.len();
    if total > 0xFFFF {
        return Err(MmsError::Protocol(format!(
            "TPKT payload too large ({total} bytes)"
        )));
    }
    let mut buf = Vec::with_capacity(total);
    buf.extend_from_slice(&[0x03, 0x00, (total >> 8) as u8, total as u8]);
    buf.extend_from_slice(payload);
    // One write for the header and payload together: the Go code issued two,
    // which could interleave with a concurrent writer on the same socket.
    w.write_all(&buf).await?;
    w.flush().await?;
    Ok(())
}

/// Reads one TPKT packet and returns its payload.
pub async fn read_tpkt<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>> {
    let mut hdr = [0u8; TPKT_HEADER_LEN];
    r.read_exact(&mut hdr).await?;
    if hdr[0] != 0x03 {
        return Err(MmsError::Protocol(format!(
            "bad TPKT version 0x{:02x}",
            hdr[0]
        )));
    }
    let total = u16::from_be_bytes([hdr[2], hdr[3]]) as usize;
    if total < TPKT_HEADER_LEN {
        return Err(MmsError::Protocol(format!("bad TPKT length {total}")));
    }
    let mut payload = vec![0u8; total - TPKT_HEADER_LEN];
    r.read_exact(&mut payload).await?;
    Ok(payload)
}

/// Builds a COTP CR or CC TPDU with the given source and destination
/// references and a preferred TPDU size (class 0).
///
/// The variable part carries the calling (`0xC1`) and called (`0xC2`) TSAPs,
/// both TSEL `0x0001` — the IEC 61850 / libiec61850 default that most IEDs
/// insist on; a CR without them is typically answered with a DR — followed by
/// the TPDU-size parameter (`0xC0`, value `0x0A` = 1024 octets).
pub fn build_cotp_connect(type_code: u8, src_ref: u16, dst_ref: u16) -> Vec<u8> {
    build_cotp_connect_with(
        type_code,
        src_ref,
        dst_ref,
        crate::osi::DEFAULT_TSEL,
        crate::osi::DEFAULT_TSEL,
    )
}

/// Builds a COTP CR or CC TPDU with explicit calling and called Transport
/// selectors, for a device whose configuration expects something other than
/// the `0x0001` default.
pub fn build_cotp_connect_with(
    type_code: u8,
    src_ref: u16,
    dst_ref: u16,
    calling_tsel: &[u8],
    called_tsel: &[u8],
) -> Vec<u8> {
    let mut params = Vec::with_capacity(11 + calling_tsel.len() + called_tsel.len());
    params.push(0xC1); // calling TSAP
    params.push(calling_tsel.len() as u8);
    params.extend_from_slice(calling_tsel);
    params.push(0xC2); // called TSAP
    params.push(called_tsel.len() as u8);
    params.extend_from_slice(called_tsel);
    params.extend_from_slice(&[0xC0, 0x01, 0x0A]); // TPDU size 1024
                                                   // Fixed part after LI: type(1) dstRef(2) srcRef(2) class/option(1).
    let fixed: [u8; 6] = [
        type_code,
        (dst_ref >> 8) as u8,
        dst_ref as u8,
        (src_ref >> 8) as u8,
        src_ref as u8,
        0x00, // class 0, no options
    ];
    let li = (fixed.len() + params.len()) as u8; // excludes the LI byte itself
    let mut out = Vec::with_capacity(1 + fixed.len() + params.len());
    out.push(li);
    out.extend_from_slice(&fixed);
    out.extend_from_slice(&params);
    out
}

/// Builds a COTP DT TPDU carrying `payload` (class 0). `eot` marks the last
/// TPDU of a TSDU.
pub fn build_cotp_data(payload: &[u8], eot: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + payload.len());
    out.extend_from_slice(&[0x02, cotp::DT, if eot { 0x80 } else { 0x00 }]);
    out.extend_from_slice(payload);
    out
}

/// Returns the TPDU size carried in a CR/CC variable part (parameter `0xC0`,
/// value `n` meaning 2^n octets), or 0 when absent.
pub fn cotp_tpdu_size(tpdu: &[u8]) -> usize {
    if tpdu.len() < 7 {
        return 0;
    }
    let li = tpdu[0] as usize;
    if 1 + li > tpdu.len() {
        return 0;
    }
    // After LI + type(1) dst(2) src(2) class(1).
    let mut vp = &tpdu[7..1 + li];
    while vp.len() >= 2 {
        let (code, l) = (vp[0], vp[1] as usize);
        if 2 + l > vp.len() {
            break;
        }
        if code == 0xC0 && l == 1 && (7..=13).contains(&vp[2]) {
            return 1usize << vp[2];
        }
        vp = &vp[2 + l..];
    }
    0
}

/// Splits a COTP TPDU into its type code and, for DT TPDUs, the user data.
pub fn parse_cotp(tpdu: &[u8]) -> Result<(u8, &[u8])> {
    if tpdu.len() < 2 {
        return Err(MmsError::Protocol("short COTP TPDU".into()));
    }
    let li = tpdu[0] as usize;
    if 1 + li > tpdu.len() {
        return Err(MmsError::Protocol("COTP LI overruns TPDU".into()));
    }
    Ok((tpdu[1] & 0xF0, &tpdu[1 + li..]))
}

/// Describes the reason octet of a COTP DR TPDU
/// (`LI, 0x80, DST-REF(2), SRC-REF(2), reason`).
pub fn cotp_dr_reason(tpdu: &[u8]) -> String {
    if tpdu.len() < 7 {
        return "unknown".into();
    }
    let r = tpdu[6];
    let name = match r {
        0x00 => Some("not specified"),
        0x01 => Some("congestion at TSAP"),
        0x02 => Some("session entity not attached to TSAP"),
        0x03 => Some("address unknown (TSAP/TSEL mismatch)"),
        0x80 => Some("normal disconnect"),
        0x81 => Some("remote transport entity congestion"),
        0x82 => Some("connection negotiation failed"),
        0x83 => Some("duplicate source reference"),
        0x84 => Some("mismatched references"),
        0x85 => Some("protocol error"),
        0x87 => Some("reference overflow"),
        0x88 => Some("connection request refused"),
        0x8A => Some("header or parameter length invalid"),
        _ => None,
    };
    match name {
        Some(n) => format!("0x{r:02x}: {n}"),
        None => format!("0x{r:02x}"),
    }
}

/// A byte stream the MMS stack can run over: a plain TCP socket or a TLS
/// session.
pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// A message-oriented connection over TPKT + COTP.
///
/// Reads and writes are separately locked, so a server can push an unsolicited
/// report while a response is being built, exactly as the Go `writeMu` allowed.
pub struct IsoConn {
    read: Mutex<Box<dyn AsyncRead + Send + Unpin>>,
    write: Mutex<Box<dyn AsyncWrite + Send + Unpin>>,
    src_ref: u16,
    dst_ref: u16,
    tpdu_size: usize,
}

impl std::fmt::Debug for IsoConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IsoConn")
            .field("src_ref", &self.src_ref)
            .field("dst_ref", &self.dst_ref)
            .field("tpdu_size", &self.tpdu_size)
            .finish()
    }
}

impl IsoConn {
    /// Wraps an already-connected stream without performing a handshake.
    ///
    /// Used by the tests and by callers that negotiated COTP themselves.
    pub fn from_stream(stream: Box<dyn Stream>, tpdu_size: usize) -> Self {
        let (r, w) = tokio::io::split(stream);
        Self {
            read: Mutex::new(Box::new(r)),
            write: Mutex::new(Box::new(w)),
            src_ref: 0,
            dst_ref: 0,
            tpdu_size,
        }
    }

    /// Performs the COTP class-0 connection handshake as the initiator
    /// (Go `dialISO`).
    pub async fn dial(stream: Box<dyn Stream>) -> Result<Self> {
        Self::dial_with(stream, crate::osi::DEFAULT_TSEL, crate::osi::DEFAULT_TSEL).await
    }

    /// Performs the COTP handshake with explicit Transport selectors.
    pub async fn dial_with(
        mut stream: Box<dyn Stream>,
        calling_tsel: &[u8],
        called_tsel: &[u8],
    ) -> Result<Self> {
        let src_ref = 0x0001u16;
        let cr = build_cotp_connect_with(cotp::CR, src_ref, 0x0000, calling_tsel, called_tsel);
        write_tpkt(&mut stream, &cr).await?;
        let resp = read_tpkt(&mut stream).await?;
        let (tc, _) = parse_cotp(&resp)?;
        if tc == cotp::DR {
            return Err(MmsError::Protocol(format!(
                "COTP connection refused by peer (DR, reason {})",
                cotp_dr_reason(&resp)
            )));
        }
        if tc != cotp::CC {
            return Err(MmsError::Protocol(format!(
                "expected COTP CC, got 0x{tc:02x}"
            )));
        }
        let dst_ref = if resp.len() >= 6 {
            u16::from_be_bytes([resp[4], resp[5]]) // the peer's SRC-REF
        } else {
            0
        };
        let mut tpdu_size = DEFAULT_TPDU_SIZE;
        let negotiated = cotp_tpdu_size(&resp);
        if negotiated > 0 && negotiated < tpdu_size {
            tpdu_size = negotiated;
        }
        let mut conn = Self::from_stream(stream, tpdu_size);
        conn.src_ref = src_ref;
        conn.dst_ref = dst_ref;
        Ok(conn)
    }

    /// Performs the COTP handshake as the responder (Go `acceptISO`).
    pub async fn accept(mut stream: Box<dyn Stream>) -> Result<Self> {
        let req = read_tpkt(&mut stream).await?;
        let (tc, _) = parse_cotp(&req)?;
        if tc != cotp::CR {
            return Err(MmsError::Protocol(format!(
                "expected COTP CR, got 0x{tc:02x}"
            )));
        }
        let mut tpdu_size = DEFAULT_TPDU_SIZE;
        let negotiated = cotp_tpdu_size(&req);
        if negotiated > 0 && negotiated < tpdu_size {
            tpdu_size = negotiated;
        }
        let (src_ref, dst_ref) = (0x0002u16, 0x0001u16);
        let cc = build_cotp_connect(cotp::CC, src_ref, dst_ref);
        write_tpkt(&mut stream, &cc).await?;
        let mut conn = Self::from_stream(stream, tpdu_size);
        conn.src_ref = src_ref;
        conn.dst_ref = dst_ref;
        Ok(conn)
    }

    /// The negotiated maximum TPDU size, header included.
    pub fn tpdu_size(&self) -> usize {
        self.tpdu_size
    }

    /// Transmits one PDU (TSDU), segmenting it into DT TPDUs no larger than the
    /// negotiated TPDU size; the last segment carries EOT (Go `Send`).
    pub async fn send(&self, pdu: &[u8]) -> Result<()> {
        let mut w = self.write.lock().await;
        let max = self
            .tpdu_size
            .checked_sub(3) // DT header: LI, type, NR/EOT
            .filter(|m| *m > 0)
            .unwrap_or(DEFAULT_TPDU_SIZE - 3);
        let mut rest = pdu;
        loop {
            let n = rest.len().min(max);
            let last = rest.len() <= max;
            write_tpkt(&mut *w, &build_cotp_data(&rest[..n], last)).await?;
            rest = &rest[n..];
            if last {
                return Ok(());
            }
        }
    }

    /// Receives one PDU (TSDU), reassembling DT TPDUs until one has EOT set
    /// (Go `Recv`).
    pub async fn recv(&self) -> Result<Vec<u8>> {
        let mut r = self.read.lock().await;
        let mut out: Option<Vec<u8>> = None;
        loop {
            let tpkt = read_tpkt(&mut *r).await?;
            let (tc, payload) = parse_cotp(&tpkt)?;
            if tc == cotp::DR {
                return Err(MmsError::PeerDisconnected(cotp_dr_reason(&tpkt)));
            }
            if tc != cotp::DT {
                return Err(MmsError::Protocol(format!(
                    "expected COTP DT, got 0x{tc:02x}"
                )));
            }
            let eot = tpkt.len() >= 3 && tpkt[2] & 0x80 != 0;
            match &mut out {
                // Common case: a single TPDU.
                None if eot => return Ok(payload.to_vec()),
                None => out = Some(payload.to_vec()),
                Some(buf) => {
                    buf.extend_from_slice(payload);
                    if buf.len() > MAX_TSDU {
                        return Err(MmsError::Protocol(format!("TSDU exceeds {MAX_TSDU} bytes")));
                    }
                }
            }
            if eot {
                return Ok(out.take().unwrap_or_default());
            }
        }
    }

    /// Closes the underlying connection.
    pub async fn close(&self) -> Result<()> {
        let mut w = self.write.lock().await;
        // Shutting the write half down sends FIN; the read half ends with EOF.
        let _ = w.shutdown().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Port of `TestCOTPSegmentation`.
    #[tokio::test]
    async fn cotp_segmentation() {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let tx = IsoConn::from_stream(Box::new(a), 128);
        let rx = IsoConn::from_stream(Box::new(b), 128);

        let pdu: Vec<u8> = (0..5000).map(|i| i as u8).collect();
        let sender = {
            let pdu = pdu.clone();
            tokio::spawn(async move { tx.send(&pdu).await })
        };
        let got = rx.recv().await.expect("recv");
        sender.await.unwrap().expect("send");
        assert_eq!(got.len(), pdu.len(), "reassembled length");
        assert_eq!(got, pdu);
    }

    /// Port of `TestCOTPTPDUSizeParam`.
    #[test]
    fn cotp_tpdu_size_param() {
        let mut cc = vec![
            0x0e, 0xd0, 0x00, 0x01, 0x00, 0x02, 0x00, 0xc1, 0x02, 0x00, 0x01, 0xc2, 0x02, 0x00,
            0x01, 0xc0, 0x01, 0x09,
        ];
        cc[0] = (cc.len() - 1) as u8;
        assert_eq!(cotp_tpdu_size(&cc), 512);
    }

    #[test]
    fn tpdu_size_absent_or_malformed() {
        assert_eq!(cotp_tpdu_size(&[]), 0);
        assert_eq!(cotp_tpdu_size(&[0x06, 0xd0, 0, 1, 0, 2, 0]), 0);
        // Out-of-range exponent is ignored.
        let mut cc = vec![0x0a, 0xd0, 0, 1, 0, 2, 0, 0xc0, 0x01, 0xff];
        cc[0] = (cc.len() - 1) as u8;
        assert_eq!(cotp_tpdu_size(&cc), 0);
    }

    #[test]
    fn connect_tpdu_layout() {
        let cr = build_cotp_connect(cotp::CR, 0x0001, 0x0000);
        assert_eq!(cr[0] as usize, cr.len() - 1, "LI excludes itself");
        assert_eq!(cr[1], cotp::CR);
        assert_eq!(&cr[2..4], &[0x00, 0x00], "dst ref");
        assert_eq!(&cr[4..6], &[0x00, 0x01], "src ref");
        assert_eq!(cr[6], 0x00, "class 0");
        assert_eq!(cotp_tpdu_size(&cr), 1024);
        let (tc, payload) = parse_cotp(&cr).unwrap();
        assert_eq!(tc, cotp::CR);
        assert!(payload.is_empty());
    }

    #[test]
    fn dr_reasons_are_named() {
        let dr = [0x05u8, 0x80, 0, 1, 0, 2, 0x03];
        assert!(cotp_dr_reason(&dr).contains("address unknown"));
        let dr = [0x05u8, 0x80, 0, 1, 0, 2, 0x7f];
        assert_eq!(cotp_dr_reason(&dr), "0x7f");
        assert_eq!(cotp_dr_reason(&[0x01]), "unknown");
    }

    #[test]
    fn parse_cotp_rejects_malformed() {
        assert!(parse_cotp(&[]).is_err());
        assert!(parse_cotp(&[0xff, 0xf0]).is_err(), "LI overruns");
    }

    #[tokio::test]
    async fn tpkt_round_trip() {
        let (a, b) = tokio::io::duplex(4096);
        let (mut ar, mut aw) = tokio::io::split(a);
        let (mut br, mut bw) = tokio::io::split(b);

        write_tpkt(&mut aw, b"hello").await.unwrap();
        assert_eq!(read_tpkt(&mut br).await.unwrap(), b"hello");

        write_tpkt(&mut bw, &[]).await.unwrap();
        assert!(read_tpkt(&mut ar).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn bad_tpkt_version_is_rejected() {
        let (a, b) = tokio::io::duplex(64);
        let (_, mut aw) = tokio::io::split(a);
        let (mut br, _) = tokio::io::split(b);
        aw.write_all(&[0x04, 0x00, 0x00, 0x05, 0xff]).await.unwrap();
        let err = read_tpkt(&mut br).await.unwrap_err();
        assert!(err.to_string().contains("bad TPKT version"), "got {err}");
    }

    #[tokio::test]
    async fn handshake_negotiates_references_and_size() {
        let (client_side, server_side) = tokio::io::duplex(64 * 1024);
        let server = tokio::spawn(async move { IsoConn::accept(Box::new(server_side)).await });
        let client = IsoConn::dial(Box::new(client_side)).await.expect("dial");
        let server = server.await.unwrap().expect("accept");

        assert_eq!(client.src_ref, 0x0001);
        assert_eq!(client.dst_ref, 0x0002, "the server's SRC-REF");
        assert_eq!(server.dst_ref, 0x0001);
        assert_eq!(client.tpdu_size(), 1024);
        assert_eq!(server.tpdu_size(), 1024);

        // The negotiated connection carries PDUs both ways.
        client.send(b"request").await.unwrap();
        assert_eq!(server.recv().await.unwrap(), b"request");
        server.send(b"response").await.unwrap();
        assert_eq!(client.recv().await.unwrap(), b"response");
    }

    #[tokio::test]
    async fn dial_reports_a_disconnect_request() {
        let (client_side, server_side) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            let mut s = server_side;
            let _ = read_tpkt(&mut s).await;
            // Refuse with a DR citing a TSAP mismatch.
            let dr = [0x05u8, 0x80, 0x00, 0x00, 0x00, 0x01, 0x03];
            let _ = write_tpkt(&mut s, &dr).await;
        });
        let err = IsoConn::dial(Box::new(client_side)).await.unwrap_err();
        assert!(err.to_string().contains("refused"), "got {err}");
    }
}
