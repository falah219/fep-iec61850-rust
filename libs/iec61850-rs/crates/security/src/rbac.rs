//! Role-based access control, modelling the IEC 62351-8 RBAC profile.
//!
//! Ported from `pkg/security/rbac.go`.

use std::collections::HashMap;
use std::sync::RwLock;

use crate::{AccessDenied, Association, Authorizer, Permission};

/// A named set of permissions over object-reference patterns (e.g. `VIEWER`,
/// `OPERATOR`, `ENGINEER`, `SECADM`).
#[derive(Debug, Clone, Default)]
pub struct Role {
    /// Role name, as referenced by an assignment.
    pub name: String,
    /// Maps a permission to the object-reference glob patterns it applies to.
    ///
    /// `*` matches any object. A permission with no patterns is denied.
    pub grants: HashMap<Permission, Vec<String>>,
}

impl Role {
    /// Builds an empty role.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            grants: HashMap::new(),
        }
    }

    /// Grants `perm` over the given patterns.
    pub fn grant(mut self, perm: Permission, patterns: &[&str]) -> Self {
        self.grants
            .entry(perm)
            .or_default()
            .extend(patterns.iter().map(|p| p.to_string()));
        self
    }

    /// Grants `perm` over every object.
    pub fn grant_all(self, perm: Permission) -> Self {
        self.grant(perm, &["*"])
    }

    /// Reports whether the role permits `perm` on `object_ref` (Go `Allows`).
    pub fn allows(&self, perm: Permission, object_ref: &str) -> bool {
        match self.grants.get(&perm) {
            None => false,
            Some(patterns) => patterns.iter().any(|p| match_glob(p, object_ref)),
        }
    }
}

/// An [`Authorizer`] that maps authenticated identities (client certificate
/// CNs) to roles and evaluates role permissions.
///
/// It denies by default: an identity with no roles, or a role with no matching
/// grant, is rejected (IEC 62443 SR 2.1 — authorization enforcement, least
/// privilege).
#[derive(Debug, Default)]
pub struct Rbac {
    inner: RwLock<Inner>,
    /// When true, the `anonymous` identity's roles apply to associations with
    /// no authenticated identity (non-mTLS). Off by default.
    allow_anonymous: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Default)]
struct Inner {
    roles: HashMap<String, Role>,
    identity: HashMap<String, Vec<String>>,
}

/// Identity used for unauthenticated associations when anonymous access is on.
pub const ANONYMOUS: &str = "anonymous";

impl Rbac {
    /// Creates an empty policy (Go `NewRBAC`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces a role (Go `AddRole`).
    pub fn add_role(&self, role: Role) -> &Self {
        self.inner
            .write()
            .expect("rbac lock poisoned")
            .roles
            .insert(role.name.clone(), role);
        self
    }

    /// Maps an identity (certificate CN) to one or more roles (Go `Assign`).
    pub fn assign(&self, identity: &str, roles: &[&str]) -> &Self {
        self.inner
            .write()
            .expect("rbac lock poisoned")
            .identity
            .entry(identity.to_string())
            .or_default()
            .extend(roles.iter().map(|r| r.to_string()));
        self
    }

    /// Returns the role names assigned to an identity (Go `RolesFor`).
    pub fn roles_for(&self, identity: &str) -> Vec<String> {
        self.inner
            .read()
            .expect("rbac lock poisoned")
            .identity
            .get(identity)
            .cloned()
            .unwrap_or_default()
    }

    /// Enables or disables anonymous access.
    pub fn set_allow_anonymous(&self, allow: bool) -> &Self {
        self.allow_anonymous
            .store(allow, std::sync::atomic::Ordering::Release);
        self
    }

    /// Reports whether anonymous access is enabled.
    pub fn allow_anonymous(&self) -> bool {
        self.allow_anonymous
            .load(std::sync::atomic::Ordering::Acquire)
    }
}

impl Authorizer for Rbac {
    fn authorize(
        &self,
        assoc: &Association,
        perm: Permission,
        object_ref: &str,
    ) -> Result<(), AccessDenied> {
        let inner = self.inner.read().expect("rbac lock poisoned");

        let id = if assoc.peer_identity.is_empty() {
            if !self.allow_anonymous() {
                return Err(AccessDenied::new("unauthenticated association"));
            }
            ANONYMOUS
        } else {
            assoc.peer_identity.as_str()
        };

        let role_names = match inner.identity.get(id) {
            Some(r) if !r.is_empty() => r.clone(),
            _ => return Err(AccessDenied::new(format!("identity {id:?} has no roles"))),
        };
        assoc.set_roles(role_names.clone());

        for rn in &role_names {
            if let Some(role) = inner.roles.get(rn) {
                if role.allows(perm, object_ref) {
                    return Ok(());
                }
            }
        }
        Err(AccessDenied::new(format!(
            "{perm} on {object_ref:?} not permitted for roles {role_names:?}"
        )))
    }
}

// --- Standard IEC 62351-8 style roles -------------------------------------

/// May read and browse anything but change nothing.
pub fn viewer() -> Role {
    Role::new("VIEWER")
        .grant_all(Permission::Read)
        .grant_all(Permission::Browse)
}

/// May read, browse and issue controls, but not write configuration.
pub fn operator() -> Role {
    Role::new("OPERATOR")
        .grant_all(Permission::Read)
        .grant_all(Permission::Browse)
        .grant_all(Permission::Control)
}

/// May do everything an operator can, plus write data and configuration.
pub fn engineer() -> Role {
    Role::new("ENGINEER")
        .grant_all(Permission::Read)
        .grant_all(Permission::Browse)
        .grant_all(Permission::Control)
        .grant_all(Permission::Write)
}

/// Security administrator: full access, including writes.
///
/// Added here for completeness of the IEC 62351-8 role set the Go doc comment
/// named; it has the same grants as [`engineer`] in this library, which has no
/// separate security-configuration objects.
pub fn secadm() -> Role {
    Role::new("SECADM")
        .grant_all(Permission::Read)
        .grant_all(Permission::Browse)
        .grant_all(Permission::Control)
        .grant_all(Permission::Write)
}

/// Matches an object reference against a pattern supporting `*` wildcards
/// (e.g. `SENSORS/*`, `*/XCBR1.*`) (Go `matchGlob`).
pub fn match_glob(pattern: &str, s: &str) -> bool {
    if pattern == "*" || pattern == s {
        return true;
    }
    if !pattern.contains('*') {
        return pattern == s;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let mut pos = 0usize;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        let Some(idx) = s[pos..].find(part) else {
            return false;
        };
        if i == 0 && idx != 0 {
            return false;
        }
        pos += idx + part.len();
    }
    // When the pattern does not end with `*`, the last part must reach the end.
    if !pattern.ends_with('*') {
        return s.ends_with(parts[parts.len() - 1]);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matching() {
        assert!(match_glob("*", "anything"));
        assert!(match_glob("SENSORS/XCBR1.Pos", "SENSORS/XCBR1.Pos"));
        assert!(!match_glob("SENSORS/XCBR1.Pos", "SENSORS/XCBR2.Pos"));
        assert!(match_glob("SENSORS/*", "SENSORS/XCBR1.Pos"));
        assert!(!match_glob("SENSORS/*", "OTHER/XCBR1.Pos"));
        assert!(match_glob("*/XCBR1.*", "SENSORS/XCBR1.Pos"));
        assert!(!match_glob("*/XCBR1.*", "SENSORS/MMXU1.A"));
        assert!(match_glob("*.stVal", "SENSORS/XCBR1.Pos.stVal"));
        assert!(!match_glob("*.stVal", "SENSORS/XCBR1.Pos.q"));
    }

    #[test]
    fn deny_by_default() {
        let rbac = Rbac::new();
        rbac.add_role(viewer());
        let assoc = Association::new("1.2.3.4:1", "nobody@ops", true);
        // Identity with no roles.
        assert!(rbac
            .authorize(&assoc, Permission::Read, "SENSORS/MMXU1.Hz")
            .is_err());
        rbac.assign("nobody@ops", &["VIEWER"]);
        assert!(rbac
            .authorize(&assoc, Permission::Read, "SENSORS/MMXU1.Hz")
            .is_ok());
        // A viewer may not write.
        let err = rbac
            .authorize(&assoc, Permission::Write, "SENSORS/MMXU1.Hz")
            .unwrap_err();
        assert!(err.to_string().contains("WRITE"), "got {err}");
    }

    #[test]
    fn unauthenticated_is_denied_unless_anonymous_enabled() {
        let rbac = Rbac::new();
        rbac.add_role(viewer());
        rbac.assign(ANONYMOUS, &["VIEWER"]);
        let anon = Association::new("1.2.3.4:1", "", false);

        let err = rbac
            .authorize(&anon, Permission::Read, "X/Y.z")
            .unwrap_err();
        assert!(err.to_string().contains("unauthenticated"), "got {err}");

        rbac.set_allow_anonymous(true);
        assert!(rbac.authorize(&anon, Permission::Read, "X/Y.z").is_ok());
    }

    #[test]
    fn authorize_records_roles_on_association() {
        let rbac = Rbac::new();
        rbac.add_role(engineer());
        rbac.assign("eng@ops", &["ENGINEER"]);
        let assoc = Association::new("1.2.3.4:1", "eng@ops", true);
        rbac.authorize(&assoc, Permission::Write, "X/Y.z").unwrap();
        assert_eq!(assoc.roles(), vec!["ENGINEER".to_string()]);
    }

    #[test]
    fn standard_roles_have_expected_grants() {
        assert!(viewer().allows(Permission::Read, "any"));
        assert!(!viewer().allows(Permission::Control, "any"));
        assert!(operator().allows(Permission::Control, "any"));
        assert!(!operator().allows(Permission::Write, "any"));
        assert!(engineer().allows(Permission::Write, "any"));
        assert!(secadm().allows(Permission::Write, "any"));
    }

    #[test]
    fn scoped_grant_limits_objects() {
        let rbac = Rbac::new();
        rbac.add_role(Role::new("BAY1").grant(Permission::Control, &["BAY1/*"]));
        rbac.assign("op@bay1", &["BAY1"]);
        let assoc = Association::new("1.2.3.4:1", "op@bay1", true);
        assert!(rbac
            .authorize(&assoc, Permission::Control, "BAY1/XCBR1.Pos")
            .is_ok());
        assert!(rbac
            .authorize(&assoc, Permission::Control, "BAY2/XCBR1.Pos")
            .is_err());
    }

    #[test]
    fn multiple_roles_are_tried_in_order() {
        let rbac = Rbac::new();
        rbac.add_role(viewer()).add_role(operator());
        rbac.assign("both@ops", &["VIEWER", "OPERATOR"]);
        let assoc = Association::new("1.2.3.4:1", "both@ops", true);
        // Control comes only from OPERATOR, the second role.
        assert!(rbac.authorize(&assoc, Permission::Control, "X/Y.z").is_ok());
    }
}
