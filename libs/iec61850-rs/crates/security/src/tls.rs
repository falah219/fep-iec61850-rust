//! TLS and mutual-TLS transport protection, plus a minimal CA for lab and test
//! deployments.
//!
//! Ported from `pkg/security/tls.go`. Go built `*tls.Config` values from
//! `crypto/tls`; here the same roles are filled by `rustls` configurations.
//!
//! Hardening follows the IEC 62351 recommendations: TLS 1.2 minimum with 1.3
//! preferred, strong AEAD cipher suites only, and no renegotiation. `rustls`
//! enforces most of this by construction — it implements no weak suites, no
//! renegotiation and no protocol version below TLS 1.2 — so the Go
//! `CipherSuites` and `CurvePreferences` lists have no counterpart to set.

use std::sync::Arc;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use thiserror::Error;

/// Errors from PKI and TLS configuration.
#[derive(Debug, Error)]
pub enum TlsError {
    /// Certificate generation failed.
    #[error("tls: certificate generation: {0}")]
    Generate(String),
    /// PEM material could not be parsed.
    #[error("tls: parse PEM: {0}")]
    Pem(String),
    /// A rustls configuration was rejected.
    #[error("tls: {0}")]
    Rustls(#[from] rustls::Error),
    /// A server name was not a valid DNS name or IP address.
    #[error("tls: invalid server name {0:?}")]
    ServerName(String),
    /// Writing key material failed.
    #[error("tls: io: {0}")]
    Io(#[from] std::io::Error),
}

/// A certificate chain with its private key, ready to present in a handshake.
///
/// Stands in for Go's `tls.Certificate`.
#[derive(Debug)]
pub struct CertificateKeyPair {
    /// The certificate chain, leaf first.
    pub chain: Vec<CertificateDer<'static>>,
    /// The private key.
    pub key: PrivateKeyDer<'static>,
    /// The certificate in PEM form.
    pub cert_pem: String,
    /// The private key in PEM form.
    pub key_pem: String,
}

impl Clone for CertificateKeyPair {
    /// `PrivateKeyDer` is deliberately not `Clone` in rustls, so the key is
    /// duplicated through its own `clone_key`.
    fn clone(&self) -> Self {
        Self {
            chain: self.chain.clone(),
            key: self.key.clone_key(),
            cert_pem: self.cert_pem.clone(),
            key_pem: self.key_pem.clone(),
        }
    }
}

impl CertificateKeyPair {
    /// Parses a PEM certificate chain and private key.
    pub fn from_pem(cert_pem: &str, key_pem: &str) -> Result<Self, TlsError> {
        let chain = rustls_pemfile::certs(&mut cert_pem.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| TlsError::Pem(e.to_string()))?;
        if chain.is_empty() {
            return Err(TlsError::Pem("no CERTIFICATE block found".into()));
        }
        let key = rustls_pemfile::private_key(&mut key_pem.as_bytes())
            .map_err(|e| TlsError::Pem(e.to_string()))?
            .ok_or_else(|| TlsError::Pem("no PRIVATE KEY block found".into()))?;
        Ok(Self {
            chain,
            key,
            cert_pem: cert_pem.to_string(),
            key_pem: key_pem.to_string(),
        })
    }

    /// Writes the certificate and key to the given paths with `0600`
    /// permissions on Unix (Go `WriteFile`).
    pub fn write_pem_files(
        &self,
        cert_path: impl AsRef<std::path::Path>,
        key_path: impl AsRef<std::path::Path>,
    ) -> Result<(), TlsError> {
        write_private_file(cert_path.as_ref(), self.cert_pem.as_bytes())?;
        write_private_file(key_path.as_ref(), self.key_pem.as_bytes())?;
        Ok(())
    }
}

/// Writes PEM material to a file, readable only by its owner on Unix
/// (Go `WriteFile`, which used mode `0600`).
pub fn write_private_file(path: &std::path::Path, data: &[u8]) -> Result<(), TlsError> {
    std::fs::write(path, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// A minimal certificate authority for issuing the device and client
/// certificates that mutual TLS needs.
///
/// It bootstraps lab and test deployments; production systems should use their
/// existing PKI.
pub struct Ca {
    cert: rcgen::Certificate,
    key: rcgen::KeyPair,
    cert_pem: String,
}

impl std::fmt::Debug for Ca {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ca")
            .field("cert_pem_len", &self.cert_pem.len())
            .finish()
    }
}

impl Ca {
    /// Creates a self-signed EC P-256 certificate authority (Go `NewCA`).
    pub fn new(common_name: &str) -> Result<Self, TlsError> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .map_err(|e| TlsError::Generate(e.to_string()))?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new())
            .map_err(|e| TlsError::Generate(e.to_string()))?;
        params.distinguished_name = distinguished_name(common_name);
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
        params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
            rcgen::KeyUsagePurpose::DigitalSignature,
        ];
        params.not_before = rcgen::date_time_ymd(2020, 1, 1);
        params.not_after = rcgen::date_time_ymd(2040, 1, 1);
        let cert = params
            .self_signed(&key)
            .map_err(|e| TlsError::Generate(e.to_string()))?;
        let cert_pem = cert.pem();
        Ok(Self {
            cert,
            key,
            cert_pem,
        })
    }

    /// The CA certificate in PEM form (Go `CA.CertPEM`).
    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    /// The CA certificate in DER form.
    pub fn cert_der(&self) -> CertificateDer<'static> {
        CertificateDer::from(self.cert.der().to_vec())
    }

    /// Creates a certificate/key pair signed by the CA (Go `Issue` and
    /// `IssueKeyPair`, which are one call here).
    ///
    /// `common_name` becomes the peer identity used by RBAC; `dns_sans` and
    /// `ip_sans` bind the certificate to hosts.
    pub fn issue(
        &self,
        common_name: &str,
        dns_sans: &[&str],
        ip_sans: &[std::net::IpAddr],
    ) -> Result<CertificateKeyPair, TlsError> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .map_err(|e| TlsError::Generate(e.to_string()))?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new())
            .map_err(|e| TlsError::Generate(e.to_string()))?;
        params.distinguished_name = distinguished_name(common_name);
        params.key_usages = vec![
            rcgen::KeyUsagePurpose::DigitalSignature,
            rcgen::KeyUsagePurpose::KeyEncipherment,
        ];
        params.extended_key_usages = vec![
            rcgen::ExtendedKeyUsagePurpose::ServerAuth,
            rcgen::ExtendedKeyUsagePurpose::ClientAuth,
        ];
        let mut sans = Vec::with_capacity(dns_sans.len() + ip_sans.len());
        for d in dns_sans {
            let name: rcgen::Ia5String = (*d)
                .try_into()
                .map_err(|_| TlsError::ServerName((*d).to_string()))?;
            sans.push(rcgen::SanType::DnsName(name));
        }
        sans.extend(ip_sans.iter().map(|ip| rcgen::SanType::IpAddress(*ip)));
        params.subject_alt_names = sans;
        params.not_before = rcgen::date_time_ymd(2020, 1, 1);
        params.not_after = rcgen::date_time_ymd(2040, 1, 1);

        let cert = params
            .signed_by(&key, &self.cert, &self.key)
            .map_err(|e| TlsError::Generate(e.to_string()))?;
        let cert_pem = cert.pem();
        let key_pem = key.serialize_pem();
        CertificateKeyPair::from_pem(&cert_pem, &key_pem)
    }

    /// Returns a root store trusting this CA (Go `CertPool`).
    pub fn root_store(&self) -> Result<RootCertStore, TlsError> {
        let mut store = RootCertStore::empty();
        store
            .add(self.cert_der())
            .map_err(|e| TlsError::Pem(e.to_string()))?;
        Ok(store)
    }
}

fn distinguished_name(common_name: &str) -> rcgen::DistinguishedName {
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, common_name);
    dn.push(rcgen::DnType::OrganizationName, "IEC61850");
    dn
}

/// Installs the process-wide cryptography provider once.
///
/// `rustls` 0.23 requires an explicit provider; Go's `crypto/tls` had none to
/// choose. Calling this more than once is harmless.
fn install_provider() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Builds a server configuration (Go `ServerTLSConfig`).
///
/// When `client_ca` is `Some`, mutual TLS is enforced: every client must
/// present a certificate signed by that CA (IEC 62443 SR 1.1/1.2 — device and
/// user authentication).
pub fn server_config(
    cert: &CertificateKeyPair,
    client_ca: Option<RootCertStore>,
) -> Result<Arc<ServerConfig>, TlsError> {
    install_provider();
    let builder = ServerConfig::builder();
    let cfg = match client_ca {
        Some(roots) => {
            let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
                .build()
                .map_err(|e| TlsError::Generate(e.to_string()))?;
            builder
                .with_client_cert_verifier(verifier)
                .with_single_cert(cert.chain.clone(), cert.key.clone_key())?
        }
        None => builder
            .with_no_client_auth()
            .with_single_cert(cert.chain.clone(), cert.key.clone_key())?,
    };
    Ok(Arc::new(cfg))
}

/// Builds a client configuration that verifies the server against `roots` and,
/// for mutual TLS, presents `cert` (Go `ClientTLSConfig`).
///
/// The server name the caller later connects with must match a SAN of the
/// server certificate.
pub fn client_config(
    cert: Option<&CertificateKeyPair>,
    roots: RootCertStore,
) -> Result<Arc<ClientConfig>, TlsError> {
    install_provider();
    let builder = ClientConfig::builder().with_root_certificates(roots);
    let cfg = match cert {
        Some(c) => builder.with_client_auth_cert(c.chain.clone(), c.key.clone_key())?,
        None => builder.with_no_client_auth(),
    };
    Ok(Arc::new(cfg))
}

/// Parses a server name for a client handshake, accepting a DNS name or an IP
/// address.
pub fn server_name(name: &str) -> Result<ServerName<'static>, TlsError> {
    ServerName::try_from(name.to_string()).map_err(|_| TlsError::ServerName(name.to_string()))
}

/// Extracts the Common Name from a peer certificate, which RBAC uses as the
/// peer identity.
///
/// In Go this was `conn.ConnectionState().PeerCertificates[0].Subject.CommonName`.
pub fn peer_common_name(cert: &CertificateDer<'_>) -> Option<String> {
    use x509_parser::prelude::*;
    let (_, parsed) = X509Certificate::from_der(cert.as_ref()).ok()?;
    let cn = parsed.subject().iter_common_name().next()?;
    let text = cn.as_str().ok()?.to_string();
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ca_issues_usable_certificates() {
        let ca = Ca::new("Substation CA").expect("CA");
        assert!(ca.cert_pem().starts_with("-----BEGIN CERTIFICATE-----"));

        let server = ca
            .issue(
                "ied1.local",
                &["ied1.local", "localhost"],
                &["127.0.0.1".parse().unwrap()],
            )
            .expect("issue server cert");
        assert!(server.cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(!server.chain.is_empty());

        // The CN is what RBAC uses as the identity.
        assert_eq!(
            peer_common_name(&server.chain[0]).as_deref(),
            Some("ied1.local")
        );
    }

    #[test]
    fn configs_build_for_mutual_tls() {
        let ca = Ca::new("Substation CA").unwrap();
        let server_cert = ca.issue("ied1.local", &["ied1.local"], &[]).unwrap();
        let client_cert = ca.issue("engineer@ops", &[], &[]).unwrap();

        // Mutual TLS: the server demands a client certificate from this CA.
        let s = server_config(&server_cert, Some(ca.root_store().unwrap())).unwrap();
        assert!(s.max_fragment_size.is_none());

        let c = client_config(Some(&client_cert), ca.root_store().unwrap()).unwrap();
        assert!(!c.alpn_protocols.iter().any(|p| p.is_empty()));

        // Server-only authentication and an anonymous client also build.
        server_config(&server_cert, None).unwrap();
        client_config(None, ca.root_store().unwrap()).unwrap();
    }

    #[test]
    fn server_names_are_validated() {
        assert!(server_name("ied1.local").is_ok());
        assert!(server_name("127.0.0.1").is_ok());
        assert!(server_name("not a host name").is_err());
    }

    #[test]
    fn pem_round_trip() {
        let ca = Ca::new("CA").unwrap();
        let pair = ca.issue("device", &["device.local"], &[]).unwrap();
        let again = CertificateKeyPair::from_pem(&pair.cert_pem, &pair.key_pem).unwrap();
        assert_eq!(again.chain, pair.chain);
    }

    #[test]
    fn rejects_garbage_pem() {
        assert!(CertificateKeyPair::from_pem("not pem", "not pem").is_err());
    }
}
