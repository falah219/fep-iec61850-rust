//! IEC 62351-6 message authentication for GOOSE and Sampled Values.
//!
//! Ported from `pkg/security/gooseauth.go`.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::Authenticator;

type HmacSha256 = Hmac<Sha256>;

/// Full HMAC-SHA256 tag length.
pub const FULL_TAG_LEN: usize = 32;

/// Shared-key HMAC-SHA256 authenticator, truncated to the configured tag
/// length.
///
/// The same key is distributed to every member of a GOOSE/SV security group
/// (per IEC 62351-9 key distribution). It implements [`Authenticator`], so it
/// serves both the GOOSE and Sampled Values publishers and subscribers.
#[derive(Clone)]
pub struct HmacAuthenticator {
    key: Vec<u8>,
    tag_len: usize,
}

impl std::fmt::Debug for HmacAuthenticator {
    /// Never prints the key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HmacAuthenticator")
            .field("key_len", &self.key.len())
            .field("tag_len", &self.tag_len)
            .finish()
    }
}

impl HmacAuthenticator {
    /// Creates an authenticator with the given group key
    /// (Go `NewHMACAuthenticator`).
    ///
    /// `tag_len` bounds the appended tag size; 0 or a value above 32 uses the
    /// full 32-byte HMAC. 16 is a common truncation, trading bandwidth for a
    /// still-strong 128-bit tag.
    pub fn new(key: impl Into<Vec<u8>>, tag_len: usize) -> Self {
        let tag_len = if tag_len == 0 || tag_len > FULL_TAG_LEN {
            FULL_TAG_LEN
        } else {
            tag_len
        };
        Self {
            key: key.into(),
            tag_len,
        }
    }

    /// Creates an authenticator with the full 32-byte tag.
    pub fn full(key: impl Into<Vec<u8>>) -> Self {
        Self::new(key, FULL_TAG_LEN)
    }

    /// The configured tag length in bytes.
    pub fn tag_len(&self) -> usize {
        self.tag_len
    }
}

impl Authenticator for HmacAuthenticator {
    fn tag(&self, apdu: &[u8]) -> Vec<u8> {
        let mut mac =
            HmacSha256::new_from_slice(&self.key).expect("HMAC accepts a key of any length");
        mac.update(apdu);
        let full = mac.finalize().into_bytes();
        full[..self.tag_len].to_vec()
    }

    fn verify(&self, apdu: &[u8], tag: &[u8]) -> bool {
        let expected = self.tag(apdu);
        // Constant-time comparison, as Go's hmac.Equal provides. Lengths are
        // compared first, which leaks only the length, as in Go.
        expected.len() == tag.len() && expected.ct_eq(tag).into()
    }
}

impl Drop for HmacAuthenticator {
    /// Overwrites the key material on drop.
    ///
    /// Not something the Go implementation could do; cheap insurance against
    /// the key lingering in freed memory.
    fn drop(&mut self) {
        for b in self.key.iter_mut() {
            *b = 0;
        }
    }
}

/// Derives a group key from a passphrase with SHA-256.
///
/// A convenience for lab setups; production deployments distribute keys through
/// IEC 62351-9 key management.
pub fn group_key_from_passphrase(passphrase: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"iec61850-goose-sv-group-key\0");
    h.update(passphrase.as_bytes());
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_is_deterministic_and_verifies() {
        let a = HmacAuthenticator::new(b"group-key".to_vec(), 16);
        let apdu = b"a goosePdu's bytes";
        let tag = a.tag(apdu);
        assert_eq!(tag.len(), 16);
        assert_eq!(a.tag(apdu), tag, "same input must give the same tag");
        assert!(a.verify(apdu, &tag));
    }

    #[test]
    fn tampered_apdu_or_tag_fails() {
        let a = HmacAuthenticator::new(b"group-key".to_vec(), 16);
        let tag = a.tag(b"original");
        assert!(!a.verify(b"modified", &tag));

        let mut bad = tag.clone();
        bad[0] ^= 0xff;
        assert!(!a.verify(b"original", &bad));

        // A truncated tag never verifies.
        assert!(!a.verify(b"original", &tag[..8]));
        assert!(!a.verify(b"original", &[]));
    }

    #[test]
    fn wrong_key_fails() {
        let a = HmacAuthenticator::new(b"key-a".to_vec(), 16);
        let b = HmacAuthenticator::new(b"key-b".to_vec(), 16);
        let tag = a.tag(b"payload");
        assert!(!b.verify(b"payload", &tag));
    }

    #[test]
    fn tag_len_is_clamped() {
        assert_eq!(HmacAuthenticator::new(b"k".to_vec(), 0).tag_len(), 32);
        assert_eq!(HmacAuthenticator::new(b"k".to_vec(), 99).tag_len(), 32);
        assert_eq!(HmacAuthenticator::new(b"k".to_vec(), 16).tag_len(), 16);
        assert_eq!(HmacAuthenticator::full(b"k".to_vec()).tag_len(), 32);
    }

    #[test]
    fn truncated_tag_is_a_prefix_of_the_full_tag() {
        let full = HmacAuthenticator::new(b"k".to_vec(), 32);
        let short = HmacAuthenticator::new(b"k".to_vec(), 16);
        assert_eq!(short.tag(b"x"), full.tag(b"x")[..16].to_vec());
    }

    #[test]
    fn passphrase_derivation_is_stable() {
        let k1 = group_key_from_passphrase("substation-a");
        let k2 = group_key_from_passphrase("substation-a");
        let k3 = group_key_from_passphrase("substation-b");
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);
    }
}
