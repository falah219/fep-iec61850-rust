//! Input validation and rate limiting.
//!
//! Ported from `pkg/security/validate.go`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use thiserror::Error;

/// Bounds MMS / IEC 61850 identifier length per the standard.
///
/// VisibleString identifiers are limited; over-long inputs are rejected to
/// prevent buffer abuse (IEC 62443 SR 3.5 input validation).
pub const MAX_IDENTIFIER_LEN: usize = 64;

/// Largest accepted object reference: eight maximum-length segments.
pub const MAX_OBJECT_REF_LEN: usize = MAX_IDENTIFIER_LEN * 8;

/// An input that failed validation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    /// An object reference or identifier was empty.
    #[error("validation: empty {what}")]
    Empty {
        /// What was empty.
        what: &'static str,
    },
    /// An object reference exceeded [`MAX_OBJECT_REF_LEN`].
    #[error("validation: object reference too long ({len})")]
    RefTooLong {
        /// Actual length.
        len: usize,
    },
    /// A segment or identifier exceeded [`MAX_IDENTIFIER_LEN`].
    #[error("validation: segment {segment:?} exceeds {max} chars")]
    SegmentTooLong {
        /// The offending segment.
        segment: String,
        /// The limit.
        max: usize,
    },
    /// A reference contained an empty segment, e.g. `LD//LN` or a trailing dot.
    #[error("validation: empty segment in {reference:?}")]
    EmptySegment {
        /// The whole reference.
        reference: String,
    },
    /// A reference contained more than one `/`.
    #[error("validation: multiple '/' in {reference:?}")]
    MultipleSlash {
        /// The whole reference.
        reference: String,
    },
    /// A reference did not contain exactly one `/`.
    #[error("validation: object reference must contain exactly one '/': {reference:?}")]
    MissingSlash {
        /// The whole reference.
        reference: String,
    },
    /// A character outside `[A-Za-z0-9_$]` plus the separators appeared.
    #[error("validation: illegal character {ch:?} in {context:?}")]
    IllegalCharacter {
        /// The offending character.
        ch: char,
        /// The whole input.
        context: String,
    },
}

/// Reports whether `c` is a permitted identifier character.
#[inline]
fn is_identifier_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

/// Strictly validates an object reference of the form `LD/LN.DO.DA...`
/// (Go `ValidateObjectRef`).
///
/// It rejects empty segments, over-long identifiers, and characters outside
/// `[A-Za-z0-9_$]` plus the separators, which defends against injection and
/// malformed-input attacks.
pub fn validate_object_ref(reference: &str) -> Result<(), ValidationError> {
    if reference.is_empty() {
        return Err(ValidationError::Empty {
            what: "object reference",
        });
    }
    if reference.len() > MAX_OBJECT_REF_LEN {
        return Err(ValidationError::RefTooLong {
            len: reference.len(),
        });
    }

    let bytes = reference.as_bytes();
    let check = |seg: &str| -> Result<(), ValidationError> {
        if seg.is_empty() {
            return Err(ValidationError::EmptySegment {
                reference: reference.to_string(),
            });
        }
        if seg.len() > MAX_IDENTIFIER_LEN {
            return Err(ValidationError::SegmentTooLong {
                segment: seg.to_string(),
                max: MAX_IDENTIFIER_LEN,
            });
        }
        Ok(())
    };

    let mut slash = 0usize;
    let mut seg_start = 0usize;
    for (i, &c) in bytes.iter().enumerate() {
        if is_identifier_char(c) {
            continue;
        }
        match c {
            b'/' => {
                slash += 1;
                if slash > 1 {
                    return Err(ValidationError::MultipleSlash {
                        reference: reference.to_string(),
                    });
                }
                check(&reference[seg_start..i])?;
                seg_start = i + 1;
            }
            b'.' => {
                check(&reference[seg_start..i])?;
                seg_start = i + 1;
            }
            _ => {
                return Err(ValidationError::IllegalCharacter {
                    ch: c as char,
                    context: reference.to_string(),
                })
            }
        }
    }
    if slash != 1 {
        return Err(ValidationError::MissingSlash {
            reference: reference.to_string(),
        });
    }
    check(&reference[seg_start..])
}

/// Validates a single MMS identifier token (Go `ValidateIdentifier`).
pub fn validate_identifier(id: &str) -> Result<(), ValidationError> {
    if id.is_empty() {
        return Err(ValidationError::Empty { what: "identifier" });
    }
    if id.len() > MAX_IDENTIFIER_LEN {
        return Err(ValidationError::SegmentTooLong {
            segment: id.to_string(),
            max: MAX_IDENTIFIER_LEN,
        });
    }
    for &c in id.as_bytes() {
        if !is_identifier_char(c) {
            return Err(ValidationError::IllegalCharacter {
                ch: c as char,
                context: id.to_string(),
            });
        }
    }
    Ok(())
}

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    last: Instant,
}

/// A per-key token bucket used to throttle connections or requests from a
/// single peer, mitigating denial of service (IEC 62443 SR 7.1).
#[derive(Debug)]
pub struct RateLimiter {
    rate: f64,
    burst: f64,
    buckets: Mutex<HashMap<String, Bucket>>,
}

impl RateLimiter {
    /// Builds a limiter allowing `burst` events immediately and `rate`
    /// events/second sustained, tracked independently per key
    /// (Go `NewRateLimiter`).
    pub fn new(rate: f64, burst: usize) -> Self {
        Self {
            rate,
            burst: burst as f64,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Reports whether one event for `key` is permitted now, consuming a token
    /// (Go `Allow`).
    pub fn allow(&self, key: &str) -> bool {
        self.allow_at(key, Instant::now())
    }

    /// [`RateLimiter::allow`] with an explicit instant, so refill behaviour is
    /// testable without sleeping.
    pub fn allow_at(&self, key: &str, now: Instant) -> bool {
        let mut buckets = self.buckets.lock().expect("rate limiter lock poisoned");
        match buckets.get_mut(key) {
            None => {
                buckets.insert(
                    key.to_string(),
                    Bucket {
                        tokens: self.burst - 1.0,
                        last: now,
                    },
                );
                true
            }
            Some(b) => {
                let elapsed = now.saturating_duration_since(b.last).as_secs_f64();
                b.tokens = (b.tokens + elapsed * self.rate).min(self.burst);
                b.last = now;
                if b.tokens < 1.0 {
                    return false;
                }
                b.tokens -= 1.0;
                true
            }
        }
    }

    /// Forgets a key's bucket, e.g. once a peer disconnects.
    ///
    /// The Go limiter grew its map without bound; this lets a long-running
    /// server release state for peers it no longer sees.
    pub fn forget(&self, key: &str) {
        self.buckets
            .lock()
            .expect("rate limiter lock poisoned")
            .remove(key);
    }

    /// Number of keys currently tracked.
    pub fn tracked_keys(&self) -> usize {
        self.buckets
            .lock()
            .expect("rate limiter lock poisoned")
            .len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn valid_references_pass() {
        for r in [
            "SENSORS/MMXU1.A.phsA.cVal.mag.f",
            "SENSORS/XCBR1.Pos.stVal",
            "IED1LD0/LLN0$BR$brcb01",
            "LD/LN",
        ] {
            validate_object_ref(r).unwrap_or_else(|e| panic!("{r:?} should be valid: {e}"));
        }
    }

    #[test]
    fn malformed_references_are_rejected() {
        assert!(matches!(
            validate_object_ref(""),
            Err(ValidationError::Empty { .. })
        ));
        assert!(matches!(
            validate_object_ref("no-slash-here"),
            // '-' is caught as an illegal character before the slash check.
            Err(ValidationError::IllegalCharacter { .. })
        ));
        assert!(matches!(
            validate_object_ref("LDLN"),
            Err(ValidationError::MissingSlash { .. })
        ));
        assert!(matches!(
            validate_object_ref("LD/LN/extra"),
            Err(ValidationError::MultipleSlash { .. })
        ));
        // Two slashes are caught as MultipleSlash before the empty segment
        // between them is reached, matching the Go scan order.
        assert!(matches!(
            validate_object_ref("LD//LN"),
            Err(ValidationError::MultipleSlash { .. })
        ));
        assert!(matches!(
            validate_object_ref("LD/.LN"),
            Err(ValidationError::EmptySegment { .. })
        ));
        assert!(matches!(
            validate_object_ref("LD/LN."),
            Err(ValidationError::EmptySegment { .. })
        ));
        assert!(matches!(
            validate_object_ref("LD/LN.DO with space"),
            Err(ValidationError::IllegalCharacter { ch: ' ', .. })
        ));
        assert!(matches!(
            validate_object_ref("LD/LN.../etc/passwd"),
            Err(ValidationError::EmptySegment { .. })
        ));

        let long_segment = "A".repeat(MAX_IDENTIFIER_LEN + 1);
        assert!(matches!(
            validate_object_ref(&format!("LD/{long_segment}")),
            Err(ValidationError::SegmentTooLong { .. })
        ));
        let huge = format!("LD/{}", "A".repeat(MAX_OBJECT_REF_LEN));
        assert!(matches!(
            validate_object_ref(&huge),
            Err(ValidationError::RefTooLong { .. })
        ));
    }

    #[test]
    fn identifier_validation() {
        validate_identifier("MMXU1").unwrap();
        validate_identifier("LLN0$BR$brcb01").unwrap();
        assert!(validate_identifier("").is_err());
        assert!(validate_identifier("has space").is_err());
        assert!(validate_identifier("has/slash").is_err());
        assert!(validate_identifier("has.dot").is_err());
        assert!(validate_identifier(&"A".repeat(MAX_IDENTIFIER_LEN + 1)).is_err());
    }

    #[test]
    fn rate_limiter_allows_burst_then_throttles() {
        let rl = RateLimiter::new(10.0, 3);
        let t0 = Instant::now();
        assert!(rl.allow_at("peer", t0));
        assert!(rl.allow_at("peer", t0));
        assert!(rl.allow_at("peer", t0));
        assert!(!rl.allow_at("peer", t0), "burst of 3 must be exhausted");
    }

    #[test]
    fn rate_limiter_refills_over_time() {
        let rl = RateLimiter::new(10.0, 1);
        let t0 = Instant::now();
        assert!(rl.allow_at("peer", t0));
        assert!(!rl.allow_at("peer", t0));
        // At 10 tokens/second, 150 ms yields 1.5 tokens.
        assert!(rl.allow_at("peer", t0 + Duration::from_millis(150)));
    }

    #[test]
    fn rate_limiter_keys_are_independent() {
        let rl = RateLimiter::new(1.0, 1);
        let t0 = Instant::now();
        assert!(rl.allow_at("a", t0));
        assert!(rl.allow_at("b", t0));
        assert!(!rl.allow_at("a", t0));
        assert_eq!(rl.tracked_keys(), 2);
        rl.forget("a");
        assert_eq!(rl.tracked_keys(), 1);
        // A forgotten key starts fresh.
        assert!(rl.allow_at("a", t0));
    }

    #[test]
    fn rate_limiter_does_not_accumulate_beyond_burst() {
        let rl = RateLimiter::new(100.0, 2);
        let t0 = Instant::now();
        assert!(rl.allow_at("p", t0));
        // A long idle period refills to the burst ceiling, not beyond.
        let t1 = t0 + Duration::from_secs(60);
        assert!(rl.allow_at("p", t1));
        assert!(rl.allow_at("p", t1));
        assert!(!rl.allow_at("p", t1));
    }
}
