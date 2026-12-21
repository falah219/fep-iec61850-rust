//! Minimal ASN.1 Basic Encoding Rules (BER) TLV primitives used by the
//! IEC 61850-8-1 GOOSE / MMS and IEC 61850-9-2 Sampled Values application PDUs.
//!
//! These PDUs use context/application specific tags with definite-length
//! encoding, so a full ASN.1 compiler is unnecessary; this crate implements
//! exactly the length and integer rules the standard needs.
//!
//! Ported from the Go package `internal/ber`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use thiserror::Error;

/// Errors produced while decoding BER.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BerError {
    /// A buffer ended before a declared length.
    #[error("ber: truncated TLV")]
    Truncated,
    /// Unsupported or malformed length field.
    #[error("ber: invalid length encoding")]
    Length,
}

/// Convenience result alias.
pub type Result<T> = core::result::Result<T, BerError>;

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

/// Appends the BER definite length octets for `n` to `dst`.
pub fn encode_length(dst: &mut Vec<u8>, n: usize) {
    if n < 0x80 {
        dst.push(n as u8);
        return;
    }
    // Long form: first octet 0x80|num_bytes, then big-endian length.
    let mut tmp = [0u8; 8];
    let mut i = tmp.len();
    let mut v = n;
    while v > 0 {
        i -= 1;
        tmp[i] = v as u8;
        v >>= 8;
    }
    let num = tmp.len() - i;
    dst.push(0x80 | num as u8);
    dst.extend_from_slice(&tmp[i..]);
}

/// Returns the BER definite length octets for `n` as a fresh vector.
pub fn length_bytes(n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    encode_length(&mut out, n);
    out
}

/// Appends a full tag-length-value triple with the given single-byte tag.
pub fn tlv(dst: &mut Vec<u8>, tag: u8, value: &[u8]) {
    dst.push(tag);
    encode_length(dst, value.len());
    dst.extend_from_slice(value);
}

/// Returns a full tag-length-value triple as a fresh vector.
pub fn tlv_vec(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + value.len());
    tlv(&mut out, tag, value);
    out
}

/// Writes a constructed TLV whose content is produced by `body`, without
/// allocating a temporary buffer for the content.
///
/// The content is written in place and the length octets are patched afterwards,
/// shifting the content only when the length needs the long form.
///
/// This has no direct Go counterpart: the Go code builds an inner `[]byte` and
/// calls [`tlv`]. Both styles are available here.
pub fn tlv_with<F>(dst: &mut Vec<u8>, tag: u8, body: F)
where
    F: FnOnce(&mut Vec<u8>),
{
    dst.push(tag);
    let len_pos = dst.len();
    dst.push(0); // placeholder for the short form
    let start = dst.len();
    body(dst);
    let content_len = dst.len() - start;
    if content_len < 0x80 {
        dst[len_pos] = content_len as u8;
        return;
    }
    // Long form needed: splice in the extra length octets.
    let lb = length_bytes(content_len);
    let extra = lb.len() - 1;
    dst.splice(len_pos..len_pos + 1, lb);
    debug_assert_eq!(dst.len(), start + content_len + extra);
}

/// Returns the minimal-length content octets of a non-negative ASN.1 INTEGER
/// (MMS Unsigned, invokeID, GOOSE `stNum`/`sqNum`, ...).
///
/// Because BER INTEGERs are two's complement, a leading `0x00` is added when
/// the top bit of the first octet is set: 128 encodes as `00 80`, not `80`
/// (which reads as -128).
pub fn encode_uint(v: u64) -> Vec<u8> {
    if v == 0 {
        return vec![0x00];
    }
    let mut tmp = [0u8; 9];
    tmp[1..9].copy_from_slice(&v.to_be_bytes());
    let mut i = 1usize;
    while i < 9 && tmp[i] == 0 {
        i += 1;
    }
    if tmp[i] & 0x80 != 0 {
        i -= 1; // keep a 0x00 sign octet
    }
    tmp[i..].to_vec()
}

/// Returns two's-complement minimal-length signed integer content octets per
/// ASN.1 (a leading sign bit is preserved).
pub fn encode_int(v: i64) -> Vec<u8> {
    let tmp = v.to_be_bytes();
    let mut i = 0usize;
    if v >= 0 {
        while i < 7 && tmp[i] == 0 && tmp[i + 1] & 0x80 == 0 {
            i += 1;
        }
    } else {
        while i < 7 && tmp[i] == 0xff && tmp[i + 1] & 0x80 != 0 {
            i += 1;
        }
    }
    tmp[i..].to_vec()
}

/// Returns IEC 61850 FloatingPoint content for single precision: a leading
/// exponent-width octet (`0x08`) followed by the IEEE-754 big-endian bytes.
pub fn encode_f32(f: f32) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    out.push(0x08);
    out.extend_from_slice(&f.to_bits().to_be_bytes());
    out
}

/// Returns IEC 61850 FloatingPoint content for double precision (`0x0B`
/// exponent-width octet + IEEE-754 double bytes).
pub fn encode_f64(f: f64) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    out.push(0x0B);
    out.extend_from_slice(&f.to_bits().to_be_bytes());
    out
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// A forward cursor over a BER buffer.
///
/// Borrows the buffer, so decoded values are slices into it with no copying
/// (the Go `Reader` returns sub-slices in the same way).
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// Wraps a buffer.
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// Reports how many unread bytes are left.
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Reports the current read offset into the underlying buffer.
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// Returns the underlying buffer.
    pub fn buffer(&self) -> &'a [u8] {
        self.buf
    }

    /// Returns true when the cursor is exhausted.
    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    /// Reads one TLV, returning the tag and the value content.
    pub fn read_tlv(&mut self) -> Result<(u8, &'a [u8])> {
        if self.pos >= self.buf.len() {
            return Err(BerError::Truncated);
        }
        let tag = self.buf[self.pos];
        self.pos += 1;
        let length = self.read_length()?;
        if self.pos + length > self.buf.len() {
            return Err(BerError::Truncated);
        }
        let value = &self.buf[self.pos..self.pos + length];
        self.pos += length;
        Ok((tag, value))
    }

    /// Peeks the next tag without consuming it.
    pub fn peek_tag(&self) -> Option<u8> {
        self.buf.get(self.pos).copied()
    }

    fn read_length(&mut self) -> Result<usize> {
        if self.pos >= self.buf.len() {
            return Err(BerError::Truncated);
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        if b < 0x80 {
            return Ok(b as usize);
        }
        let num = (b & 0x7f) as usize;
        if num == 0 || num > 4 {
            return Err(BerError::Length);
        }
        if self.pos + num > self.buf.len() {
            return Err(BerError::Truncated);
        }
        let mut n = 0usize;
        for _ in 0..num {
            n = (n << 8) | self.buf[self.pos] as usize;
            self.pos += 1;
        }
        Ok(n)
    }
}

/// Parses unsigned integer content octets.
pub fn decode_uint(b: &[u8]) -> u64 {
    let mut v: u64 = 0;
    for &c in b {
        v = (v << 8) | c as u64;
    }
    v
}

/// Parses two's-complement signed integer content octets.
pub fn decode_int(b: &[u8]) -> i64 {
    if b.is_empty() {
        return 0;
    }
    let mut v: i64 = if b[0] & 0x80 != 0 { -1 } else { 0 };
    for &c in b {
        v = (v << 8) | c as i64;
    }
    v
}

/// Parses IEC 61850 FloatingPoint single-precision content.
pub fn decode_f32(b: &[u8]) -> f32 {
    let b = if b.len() == 5 { &b[1..] } else { b }; // leading exponent-width octet
    if b.len() != 4 {
        return 0.0;
    }
    f32::from_bits(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Parses IEC 61850 FloatingPoint double-precision content.
pub fn decode_f64(b: &[u8]) -> f64 {
    let b = if b.len() == 9 { &b[1..] } else { b };
    if b.len() != 8 {
        return 0.0;
    }
    f64::from_bits(u64::from_be_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Port of `TestEncodeUintSignOctet`.
    #[test]
    fn encode_uint_sign_octet() {
        let cases: &[(u64, &[u8])] = &[
            (0, &[0x00]),
            (1, &[0x01]),
            (127, &[0x7f]),
            (128, &[0x00, 0x80]),
            (255, &[0x00, 0xff]),
            (256, &[0x01, 0x00]),
            (0x8000, &[0x00, 0x80, 0x00]),
            (u32::MAX as u64, &[0x00, 0xff, 0xff, 0xff, 0xff]),
        ];
        for (v, want) in cases {
            assert_eq!(encode_uint(*v), *want, "encode_uint({v})");
            // Round-trips through the unsigned decoder.
            assert_eq!(decode_uint(&encode_uint(*v)), *v);
        }
    }

    #[test]
    fn encode_int_roundtrip() {
        for v in [
            0i64,
            1,
            -1,
            127,
            128,
            -128,
            -129,
            32767,
            -32768,
            i64::MIN,
            i64::MAX,
        ] {
            let enc = encode_int(v);
            assert_eq!(decode_int(&enc), v, "round-trip {v}");
            assert!(!enc.is_empty());
        }
        assert_eq!(encode_int(0), vec![0x00]);
        assert_eq!(encode_int(-1), vec![0xff]);
        assert_eq!(encode_int(128), vec![0x00, 0x80]);
        assert_eq!(encode_int(-128), vec![0x80]);
    }

    #[test]
    fn length_short_and_long_form() {
        let mut b = Vec::new();
        encode_length(&mut b, 0);
        assert_eq!(b, vec![0x00]);

        b.clear();
        encode_length(&mut b, 127);
        assert_eq!(b, vec![0x7f]);

        b.clear();
        encode_length(&mut b, 128);
        assert_eq!(b, vec![0x81, 0x80]);

        b.clear();
        encode_length(&mut b, 300);
        assert_eq!(b, vec![0x82, 0x01, 0x2c]);
    }

    #[test]
    fn tlv_roundtrip() {
        let mut buf = Vec::new();
        tlv(&mut buf, 0x80, &[1, 2, 3]);
        tlv(&mut buf, 0x81, &[]);
        let long = vec![0xAAu8; 400];
        tlv(&mut buf, 0xA2, &long);

        let mut r = Reader::new(&buf);
        let (t, v) = r.read_tlv().unwrap();
        assert_eq!((t, v), (0x80, &[1u8, 2, 3][..]));
        let (t, v) = r.read_tlv().unwrap();
        assert_eq!(t, 0x81);
        assert!(v.is_empty());
        let (t, v) = r.read_tlv().unwrap();
        assert_eq!(t, 0xA2);
        assert_eq!(v, &long[..]);
        assert_eq!(r.remaining(), 0);
        assert_eq!(r.read_tlv(), Err(BerError::Truncated));
    }

    #[test]
    fn tlv_with_matches_tlv() {
        for n in [0usize, 1, 127, 128, 255, 1000] {
            let content = vec![0x5Au8; n];
            let mut a = Vec::new();
            tlv(&mut a, 0xA1, &content);
            let mut b = Vec::new();
            tlv_with(&mut b, 0xA1, |dst| dst.extend_from_slice(&content));
            assert_eq!(a, b, "tlv_with mismatch at len {n}");
        }
    }

    #[test]
    fn truncated_and_bad_length() {
        // Declared length runs past the buffer.
        let mut r = Reader::new(&[0x80, 0x05, 0x01]);
        assert_eq!(r.read_tlv(), Err(BerError::Truncated));

        // 5-octet long form is rejected (> 4).
        let mut r = Reader::new(&[0x80, 0x85, 1, 1, 1, 1, 1]);
        assert_eq!(r.read_tlv(), Err(BerError::Length));

        // Indefinite length (0x80) is rejected.
        let mut r = Reader::new(&[0x80, 0x80]);
        assert_eq!(r.read_tlv(), Err(BerError::Length));
    }

    #[test]
    fn float_roundtrip() {
        let f = 230.5f32;
        let enc = encode_f32(f);
        assert_eq!(enc.len(), 5);
        assert_eq!(enc[0], 0x08);
        assert_eq!(decode_f32(&enc), f);
        assert_eq!(decode_f32(&enc[1..]), f); // without the width octet

        let d = -1.2345678901234e-5f64;
        let enc = encode_f64(d);
        assert_eq!(enc.len(), 9);
        assert_eq!(enc[0], 0x0B);
        assert_eq!(decode_f64(&enc), d);

        assert_eq!(decode_f32(&[1, 2]), 0.0);
        assert_eq!(decode_f64(&[1, 2]), 0.0);
    }
}
