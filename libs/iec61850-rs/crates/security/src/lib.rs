//! IEC 62443 / IEC 62351 controls that harden the IEC 61850 stack: TLS and
//! mutual-TLS transport protection, role-based access control, tamper-evident
//! audit logging, input validation, rate limiting and IEC 62351-6 HMAC
//! authentication for GOOSE and Sampled Values.
//!
//! Ported from the Go package `pkg/security`.
//!
//! # Where the traits live
//!
//! In Go, `pkg/security` imported `pkg/mms` and its `RBAC`/`AuditLog` types
//! satisfied `mms.Authorizer` and `mms.AuditLogger` structurally, while
//! `HMACAuthenticator` satisfied `goose.Authenticator` and `sv.Authenticator`
//! the same way. Rust has no structural typing, so implementing those traits
//! would force `security` to depend on `mms`, `goose` and `sv` while they in
//! turn depend on it — a cycle Cargo rejects.
//!
//! The shared contracts therefore live here: [`Permission`], [`Association`],
//! [`AuditEvent`], [`Authorizer`], [`AuditLogger`] and [`Authenticator`]. The
//! protocol crates depend on this crate, so the dependency graph stays acyclic
//! and the plug-in points are unchanged for callers.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::fmt;
use std::sync::RwLock;

use thiserror::Error;

pub mod audit;
pub mod authn;
pub mod rbac;
#[cfg(feature = "tls")]
pub mod tls;
pub mod validate;

pub use audit::{AuditLog, AuditRecord, ChainError, DenyInfo};
pub use authn::HmacAuthenticator;
pub use rbac::{engineer, operator, secadm, viewer, Rbac, Role};
pub use validate::{
    validate_identifier, validate_object_ref, RateLimiter, ValidationError, MAX_IDENTIFIER_LEN,
};

#[cfg(feature = "tls")]
pub use tls::{client_config, peer_common_name, server_config, Ca, CertificateKeyPair, TlsError};

/// What a client is trying to do to an object, for authorization and auditing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum Permission {
    /// Read a value.
    #[default]
    Read,
    /// Write a value.
    Write,
    /// Issue a control service (select, operate, cancel).
    Control,
    /// Browse the object model (GetNameList and friends).
    Browse,
}

impl Permission {
    /// Returns the uppercase name used in audit records.
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Read => "READ",
            Permission::Write => "WRITE",
            Permission::Control => "CONTROL",
            Permission::Browse => "BROWSE",
        }
    }

    /// Parses a permission name; anything unrecognised yields `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "READ" => Some(Permission::Read),
            "WRITE" => Some(Permission::Write),
            "CONTROL" => Some(Permission::Control),
            "BROWSE" => Some(Permission::Browse),
            _ => None,
        }
    }

    /// Every permission, in declaration order.
    pub const ALL: [Permission; 4] = [
        Permission::Read,
        Permission::Write,
        Permission::Control,
        Permission::Browse,
    ];
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The authorization-facing view of an MMS association.
///
/// The Go `mms.Association` also held the private `sendFn` used to push
/// unsolicited PDUs; that belongs to the server's connection state and stays in
/// the `iec61850-mms` crate. What an authorizer and an audit logger need is
/// here.
///
/// `roles` is filled in by the [`Authorizer`] once it has resolved the
/// identity, as the Go code did by assigning `assoc.Roles`; it is behind a lock
/// so `authorize` can take `&self`.
#[derive(Debug, Default)]
pub struct Association {
    /// Peer socket address, as text.
    pub remote_addr: String,
    /// The authenticated identity: the client certificate CN under mutual TLS,
    /// otherwise empty.
    pub peer_identity: String,
    /// Whether the transport is TLS protected.
    pub secure: bool,
    roles: RwLock<Vec<String>>,
}

impl Association {
    /// Builds an association record.
    pub fn new(
        remote_addr: impl Into<String>,
        peer_identity: impl Into<String>,
        secure: bool,
    ) -> Self {
        Self {
            remote_addr: remote_addr.into(),
            peer_identity: peer_identity.into(),
            secure,
            roles: RwLock::new(Vec::new()),
        }
    }

    /// Returns the roles resolved for this association.
    pub fn roles(&self) -> Vec<String> {
        self.roles.read().expect("roles lock poisoned").clone()
    }

    /// Records the roles resolved for this association.
    pub fn set_roles(&self, roles: Vec<String>) {
        *self.roles.write().expect("roles lock poisoned") = roles;
    }

    /// Reports whether the peer authenticated itself.
    pub fn is_authenticated(&self) -> bool {
        !self.peer_identity.is_empty()
    }
}

/// One auditable access decision.
#[derive(Debug, Clone)]
pub struct AuditEvent<'a> {
    /// When the decision was taken.
    pub time: chrono::DateTime<chrono::Utc>,
    /// The association the request arrived on, when there is one.
    pub assoc: Option<&'a Association>,
    /// What was attempted.
    pub permission: Permission,
    /// The object reference acted on.
    pub object_ref: String,
    /// Whether the access was allowed.
    pub allowed: bool,
    /// Free-form detail, e.g. the denial reason.
    pub detail: String,
}

impl<'a> AuditEvent<'a> {
    /// Builds an event stamped with the current time.
    pub fn now(
        assoc: Option<&'a Association>,
        permission: Permission,
        object_ref: impl Into<String>,
        allowed: bool,
    ) -> Self {
        Self {
            time: chrono::Utc::now(),
            assoc,
            permission,
            object_ref: object_ref.into(),
            allowed,
            detail: String::new(),
        }
    }

    /// Attaches a detail string.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
}

/// Decides whether an association may perform a permission on an object.
///
/// Implementations deny by default. The MMS server calls this before every
/// read, write, browse and control.
pub trait Authorizer: Send + Sync {
    /// Returns `Ok(())` when the access is permitted, or the reason it is not.
    fn authorize(
        &self,
        assoc: &Association,
        perm: Permission,
        object_ref: &str,
    ) -> Result<(), AccessDenied>;
}

/// Records auditable access decisions.
pub trait AuditLogger: Send + Sync {
    /// Appends one event.
    fn log(&self, event: &AuditEvent<'_>);
}

/// Computes and verifies the IEC 62351-6 authentication value carried in a
/// GOOSE or Sampled Values frame.
///
/// Implementations are typically a shared-key HMAC distributed to a security
/// group (see [`HmacAuthenticator`]).
pub trait Authenticator: Send + Sync {
    /// Returns the authentication value over the APDU bytes.
    fn tag(&self, apdu: &[u8]) -> Vec<u8>;

    /// Reports whether `tag` authenticates `apdu`, in constant time.
    fn verify(&self, apdu: &[u8], tag: &[u8]) -> bool;
}

/// An access-control denial.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("access denied: {0}")]
pub struct AccessDenied(pub String);

impl AccessDenied {
    /// Builds a denial with the given reason.
    pub fn new(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }
}

/// Errors produced by this crate.
#[derive(Debug, Error)]
pub enum SecurityError {
    /// An access was denied.
    #[error(transparent)]
    AccessDenied(#[from] AccessDenied),
    /// An input failed validation.
    #[error(transparent)]
    Validation(#[from] ValidationError),
    /// An audit chain was broken.
    #[error(transparent)]
    Chain(#[from] ChainError),
    /// A TLS or PKI operation failed.
    #[cfg(feature = "tls")]
    #[error(transparent)]
    Tls(#[from] TlsError),
    /// An I/O operation failed.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_names_round_trip() {
        for p in Permission::ALL {
            assert_eq!(Permission::parse(p.as_str()), Some(p));
        }
        assert_eq!(Permission::Control.to_string(), "CONTROL");
        assert_eq!(Permission::parse("NONSENSE"), None);
    }

    #[test]
    fn association_records_roles() {
        let a = Association::new("127.0.0.1:1234", "engineer@ops", true);
        assert!(a.is_authenticated());
        assert!(a.roles().is_empty());
        a.set_roles(vec!["ENGINEER".into()]);
        assert_eq!(a.roles(), vec!["ENGINEER".to_string()]);

        let anon = Association::new("127.0.0.1:1", "", false);
        assert!(!anon.is_authenticated());
    }
}
