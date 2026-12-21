//! Tamper-evident, hash-chained audit logging.
//!
//! Ported from `pkg/security/audit.go`. Each record embeds the SHA-256 hash of
//! the previous record, forming a chain: any alteration or deletion of a past
//! entry invalidates every subsequent hash (IEC 62443 SR 2.8 auditable events,
//! SR 3.9 protection of audit information).

use std::io::{BufRead, Write};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::{AuditEvent, AuditLogger};

/// The first value of the chain, before any record exists.
pub const GENESIS: &str = "genesis";

/// One entry in the audit log.
///
/// The field order and JSON names match the Go `auditRecord`, so a log written
/// by either implementation verifies with the other.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    /// Monotonic sequence number, starting at 1.
    pub seq: u64,
    /// RFC 3339 timestamp with nanosecond precision.
    pub time: String,
    /// Authenticated peer identity, empty when unauthenticated.
    #[serde(default)]
    pub identity: String,
    /// Peer address.
    #[serde(default)]
    pub remote: String,
    /// Whether the transport was TLS protected.
    #[serde(default)]
    pub secure: bool,
    /// Roles resolved for the association.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    /// The permission attempted.
    pub permission: String,
    /// The object reference acted on.
    pub object: String,
    /// Whether the access was allowed.
    pub allowed: bool,
    /// Free-form detail, e.g. the denial reason.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// Hash of the previous record, or [`GENESIS`].
    #[serde(rename = "prevHash")]
    pub prev_hash: String,
    /// Hash of this record's stable fields.
    pub hash: String,
}

/// Computes the chain hash over a record's stable fields, excluding the hash
/// itself (Go `hashRecord`).
///
/// Go hashed `json.Encoder.Encode`'s output, which appends a newline; the same
/// newline is appended here so the digests agree.
pub fn hash_record(record: &AuditRecord) -> String {
    let mut r = record.clone();
    r.hash = String::new();
    let mut hasher = Sha256::new();
    let json = serde_json::to_vec(&r).expect("audit record always serializes");
    hasher.update(&json);
    hasher.update(b"\n");
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// The read-only projection passed to the deny callback.
#[derive(Debug, Clone, Default)]
pub struct DenyInfo {
    /// Authenticated peer identity.
    pub identity: String,
    /// Peer address.
    pub remote: String,
    /// The permission attempted.
    pub permission: String,
    /// The object reference acted on.
    pub object: String,
    /// Denial reason.
    pub detail: String,
}

/// Callback invoked for every denied access.
pub type OnDeny = Box<dyn Fn(&DenyInfo) + Send + Sync>;

/// An [`AuditLogger`] that writes hash-chained JSON-lines records to a writer
/// (a file, syslog pipe or SIEM forwarder).
pub struct AuditLog {
    state: Mutex<State>,
    /// Called for every denied access so callers can raise an alarm or
    /// increment a metric (IEC 62443 SR 6.2 continuous monitoring).
    on_deny: Option<OnDeny>,
}

struct State {
    writer: Box<dyn Write + Send>,
    seq: u64,
    prev_hash: String,
}

impl std::fmt::Debug for AuditLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let st = self.state.lock().expect("audit lock poisoned");
        f.debug_struct("AuditLog")
            .field("seq", &st.seq)
            .field("prev_hash", &st.prev_hash)
            .field("has_on_deny", &self.on_deny.is_some())
            .finish()
    }
}

impl AuditLog {
    /// Creates an audit log writing to `writer` (Go `NewAuditLog`).
    pub fn new(writer: impl Write + Send + 'static) -> Self {
        Self {
            state: Mutex::new(State {
                writer: Box::new(writer),
                seq: 0,
                prev_hash: GENESIS.to_string(),
            }),
            on_deny: None,
        }
    }

    /// Sets the callback invoked for every denied access.
    pub fn with_on_deny<F>(mut self, f: F) -> Self
    where
        F: Fn(&DenyInfo) + Send + Sync + 'static,
    {
        self.on_deny = Some(Box::new(f));
        self
    }

    /// Resumes an existing chain, so appending to a log file keeps it valid.
    ///
    /// This has no Go counterpart: `NewAuditLog` always restarted from
    /// [`GENESIS`], which broke the chain of a reopened file.
    pub fn resume_from(mut self, seq: u64, prev_hash: impl Into<String>) -> Self {
        let mut st = self.state.lock().expect("audit lock poisoned");
        st.seq = seq;
        st.prev_hash = prev_hash.into();
        drop(st);
        self.on_deny = self.on_deny.take();
        self
    }

    /// Returns the sequence number of the last record written.
    pub fn seq(&self) -> u64 {
        self.state.lock().expect("audit lock poisoned").seq
    }

    /// Returns the hash of the last record written, or [`GENESIS`].
    pub fn last_hash(&self) -> String {
        self.state
            .lock()
            .expect("audit lock poisoned")
            .prev_hash
            .clone()
    }
}

impl AuditLogger for AuditLog {
    fn log(&self, event: &AuditEvent<'_>) {
        let mut record = {
            let mut st = self.state.lock().expect("audit lock poisoned");
            st.seq += 1;
            let mut record = AuditRecord {
                seq: st.seq,
                time: event
                    .time
                    .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
                permission: event.permission.as_str().to_string(),
                object: event.object_ref.clone(),
                allowed: event.allowed,
                detail: event.detail.clone(),
                prev_hash: st.prev_hash.clone(),
                ..Default::default()
            };
            if let Some(assoc) = event.assoc {
                record.identity = assoc.peer_identity.clone();
                record.remote = assoc.remote_addr.clone();
                record.secure = assoc.secure;
                record.roles = assoc.roles();
            }
            record.hash = hash_record(&record);
            st.prev_hash = record.hash.clone();

            if let Ok(mut line) = serde_json::to_vec(&record) {
                line.push(b'\n');
                // A failed write is swallowed, as in Go: auditing must never
                // break the service path.
                let _ = st.writer.write_all(&line);
                let _ = st.writer.flush();
            }
            record
        };

        if !event.allowed {
            if let Some(on_deny) = &self.on_deny {
                on_deny(&DenyInfo {
                    identity: std::mem::take(&mut record.identity),
                    remote: std::mem::take(&mut record.remote),
                    permission: std::mem::take(&mut record.permission),
                    object: std::mem::take(&mut record.object),
                    detail: std::mem::take(&mut record.detail),
                });
            }
        }
    }
}

/// A broken audit chain.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("audit: chain broken at seq {seq}: {reason}")]
pub struct ChainError {
    /// Sequence number of the offending record.
    pub seq: u64,
    /// Why the chain is broken.
    pub reason: &'static str,
}

/// Errors from [`verify_chain`].
#[derive(Debug, Error)]
pub enum VerifyError {
    /// The chain itself is broken.
    #[error(transparent)]
    Chain(#[from] ChainError),
    /// A line could not be parsed as an audit record.
    #[error("audit: malformed record at line {line}: {source}")]
    Malformed {
        /// 1-based line number.
        line: usize,
        /// Parse error.
        #[source]
        source: serde_json::Error,
    },
    /// Reading the log failed.
    #[error("audit: read: {0}")]
    Io(#[from] std::io::Error),
}

/// Re-reads a JSON-lines audit log and verifies the hash chain, returning the
/// number of valid records (Go `VerifyChain`).
///
/// Use it to detect tampering of an at-rest audit file.
pub fn verify_chain(reader: impl BufRead) -> Result<usize, VerifyError> {
    let mut prev = GENESIS.to_string();
    let mut n = 0usize;
    for (i, line) in reader.lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let record: AuditRecord =
            serde_json::from_str(&line).map_err(|source| VerifyError::Malformed {
                line: i + 1,
                source,
            })?;
        if record.prev_hash != prev {
            return Err(ChainError {
                seq: record.seq,
                reason: "prevHash mismatch",
            }
            .into());
        }
        if hash_record(&record) != record.hash {
            return Err(ChainError {
                seq: record.seq,
                reason: "record hash mismatch",
            }
            .into());
        }
        prev = record.hash;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Association, Permission};
    use std::sync::{Arc, Mutex as StdMutex};

    /// A writer that keeps everything in memory and can be read back.
    #[derive(Clone, Default)]
    struct Shared(Arc<StdMutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Shared {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    fn write_three(log: &AuditLog, assoc: &Association) {
        log.log(&AuditEvent::now(
            Some(assoc),
            Permission::Read,
            "SENSORS/MMXU1.Hz.mag.f",
            true,
        ));
        log.log(
            &AuditEvent::now(
                Some(assoc),
                Permission::Write,
                "SENSORS/MMXU1.Hz.mag.f",
                false,
            )
            .with_detail("viewer may not write"),
        );
        log.log(&AuditEvent::now(
            Some(assoc),
            Permission::Browse,
            "SENSORS",
            true,
        ));
    }

    #[test]
    fn chain_verifies() {
        let buf = Shared::default();
        let log = AuditLog::new(buf.clone());
        let assoc = Association::new("10.0.0.5:1234", "viewer@ops", true);
        assoc.set_roles(vec!["VIEWER".into()]);
        write_three(&log, &assoc);

        let text = buf.text();
        assert_eq!(text.lines().count(), 3);
        let n = verify_chain(text.as_bytes()).expect("chain must verify");
        assert_eq!(n, 3);
        assert_eq!(log.seq(), 3);
        assert_ne!(log.last_hash(), GENESIS);
    }

    #[test]
    fn tampering_is_detected() {
        let buf = Shared::default();
        let log = AuditLog::new(buf.clone());
        let assoc = Association::new("10.0.0.5:1234", "viewer@ops", true);
        write_three(&log, &assoc);

        // Rewrite a past entry's object, leaving its hash in place.
        let tampered = buf
            .text()
            .replace("SENSORS/MMXU1.Hz.mag.f", "SENSORS/XCBR1.Pos.a");
        let err = verify_chain(tampered.as_bytes()).unwrap_err();
        match err {
            VerifyError::Chain(c) => {
                assert_eq!(c.seq, 1);
                assert_eq!(c.reason, "record hash mismatch");
            }
            other => panic!("expected a chain break, got {other}"),
        }
    }

    #[test]
    fn deleting_a_record_is_detected() {
        let buf = Shared::default();
        let log = AuditLog::new(buf.clone());
        let assoc = Association::new("10.0.0.5:1234", "viewer@ops", true);
        write_three(&log, &assoc);

        let text = buf.text();
        let mut lines: Vec<&str> = text.lines().collect();
        lines.remove(1); // drop the middle record
        let spliced = lines.join("\n");
        let err = verify_chain(spliced.as_bytes()).unwrap_err();
        assert!(
            matches!(&err, VerifyError::Chain(c) if c.reason == "prevHash mismatch"),
            "got {err}"
        );
    }

    #[test]
    fn on_deny_fires_only_for_denials() {
        let hits = Arc::new(StdMutex::new(Vec::<DenyInfo>::new()));
        let h = Arc::clone(&hits);
        let log =
            AuditLog::new(std::io::sink()).with_on_deny(move |d| h.lock().unwrap().push(d.clone()));
        let assoc = Association::new("10.0.0.5:1", "viewer@ops", true);
        write_three(&log, &assoc);

        let hits = hits.lock().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].permission, "WRITE");
        assert_eq!(hits[0].identity, "viewer@ops");
        assert_eq!(hits[0].detail, "viewer may not write");
    }

    #[test]
    fn empty_log_verifies() {
        assert_eq!(verify_chain(&b""[..]).unwrap(), 0);
    }

    #[test]
    fn record_without_association_is_still_chained() {
        let buf = Shared::default();
        let log = AuditLog::new(buf.clone());
        log.log(&AuditEvent::now(None, Permission::Read, "X/Y.z", true));
        assert_eq!(verify_chain(buf.text().as_bytes()).unwrap(), 1);
    }

    #[test]
    fn resume_keeps_chain_valid_across_reopen() {
        let buf = Shared::default();
        let log = AuditLog::new(buf.clone());
        let assoc = Association::new("10.0.0.5:1", "viewer@ops", true);
        log.log(&AuditEvent::now(
            Some(&assoc),
            Permission::Read,
            "X/Y.z",
            true,
        ));
        let (seq, last) = (log.seq(), log.last_hash());

        // A second logger appends to the same sink, resuming the chain.
        let log2 = AuditLog::new(buf.clone()).resume_from(seq, last);
        log2.log(&AuditEvent::now(
            Some(&assoc),
            Permission::Read,
            "X/Y.q",
            true,
        ));
        assert_eq!(verify_chain(buf.text().as_bytes()).unwrap(), 2);
    }
}
