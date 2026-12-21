# Security model (IEC 62443 / IEC 62351)

These crates treat the IEC 61850 stack as an industrial automation and control system (IACS) component and implements controls drawn from **IEC 62443-4-2** (technical security requirements for components) and **IEC 62351** (data and communications security for power systems). This document maps the implemented controls to the relevant foundational requirements (FRs) and system requirements (SRs).

## Threat model

The protected assets are the IEC 61850 data model (measurements, statuses) and the ability to write data and issue controls. The primary threats are:

1. Unauthorised read of process data (confidentiality).
2. Unauthorised write / control — e.g. opening a breaker (integrity, most critical).
3. Spoofing of a client or server (authentication).
4. Tampering with audit evidence after an incident.
5. Denial of service via connection or request floods.
6. Malformed-input attacks against the protocol parsers.

GOOSE and Sampled Values are multicast, latency-critical (< 4 ms) layer-2 protocols; IEC 62351-6 favours signing over encryption there. The 62351-6 authentication extension is implemented by `security::HmacAuthenticator` (shared-key HMAC-SHA256, configurable tag length) wired into the GOOSE and SV publishers and subscribers (`auth` / `require_auth`), in addition to the `confRev` integrity check.

## Control mapping

### FR 1 — Identification & Authentication Control

| Control | Implementation | Requirement |
|---|---|---|
| Transport authentication | TLS 1.2+ with strong AEAD cipher suites and P-256/X25519 curves (`security::server_config` / `client_config`, IEC 62351-4). | SR 1.1, SR 1.2 |
| Mutual authentication | A client-certificate verifier built from the trusted root store — every client must present a certificate signed by that CA. The certificate Common Name becomes the peer identity. | SR 1.1 (RE 1), SR 1.5 |
| Certificate management | `security::Ca` issues device and user certificates for lab and bootstrap use; a production PKI plugs in through a `rustls::ClientConfig` / `ServerConfig` of your own, or `CertificateKeyPair::from_pem`. | SR 1.8, SR 1.9 |

### FR 2 — Use Control (Authorization)

| Control | Implementation | Requirement |
|---|---|---|
| Role-based access control | `security::Rbac` maps identities → roles → permissions over object-reference globs. Roles model the IEC 62351-8 profile: `viewer()`, `operator()`, `engineer()`, `secadm()`. | SR 2.1 |
| Least privilege / deny by default | An identity with no role, or a role with no matching grant, is denied. Reads, writes, controls and browse are separately gated (`security::Permission`). | SR 2.1 (RE 1) |
| Auditable events | Every access decision (allow **and** deny) emits a `security::AuditEvent` to the configured `AuditLogger`. | SR 2.8 |
| Protection of audit information | `security::AuditLog` writes SHA-256 hash-chained JSON records; each entry commits to the previous hash, so any edit or deletion breaks the chain. `security::audit::verify_chain` detects tampering. | SR 2.8, SR 3.9 |
| Continuous monitoring | `AuditLog::with_on_deny` fires a callback on every denial, for alarming and metrics. | SR 6.2 |

### FR 3 — System Integrity

| Control | Implementation | Requirement |
|---|---|---|
| Communication integrity | TLS record MAC protects MMS in transit; GOOSE/SV carry an IEC 62351-6 HMAC-SHA256 authentication tag (`security::HmacAuthenticator`) plus a `confRev` integrity check, both enforced by the subscribers. | SR 3.1, SR 3.4 |
| Control authorization & auditability | Direct-operate and select-before-operate control services are gated by the `Authorizer` (`Permission::Control`) and fully audited; the SBO state machine binds a selection to one association and expires it. | SR 2.1 |
| Input validation | `security::validate_object_ref` / `validate_identifier` enforce the permitted character set and length bounds; the BER reader rejects truncated and over-long TLVs; MMS length is bounded by TPKT's 16-bit field. | SR 3.5 |
| Malformed input handling | Decoders return `Result` rather than panicking, and `#![forbid(unsafe_code)]` holds everywhere but the raw layer-2 sockets, so a malformed frame cannot corrupt memory. A decode error on an association closes it rather than propagating. | SR 3.5 |

### FR 5 — Restricted Data Flow

TLS `ServerName`/SAN verification binds a client to the intended server identity, preventing redirection. Object-reference globs let a policy constrain a role to specific logical devices (e.g. `SENSORS/*`).

### FR 6 — Timely Response to Events

The hash-chained audit log plus `OnDeny` alarms provide the evidence trail and real-time signal needed to respond to and investigate security events (SR 6.1, SR 6.2).

### FR 7 — Resource Availability

| Control | Implementation | Requirement |
|---|---|---|
| DoS protection | `security::RateLimiter` (per-peer token bucket) throttles connections and requests; `ServerConfig::with_max_conns` caps concurrent associations; `with_read_timeout` bounds slow-loris style stalls. | SR 7.1, SR 7.2 |

## Secure deployment checklist

1. Issue a unique client certificate per user/role; never share private keys. Store keys with `0600` permissions (`security::tls::write_private_file` does this).
2. Enable mutual TLS on the server: `server_config(&cert, Some(ca.root_store()?))`, where passing the root store is what requires a client certificate.
3. Define roles with the narrowest object-reference patterns each role needs; rely on deny-by-default.
4. Send the audit log to append-only storage or a SIEM; periodically run `verify_chain` and alert on failure.
5. Set `with_max_conns` and `with_read_timeout`, and front the server with a `RateLimiter` sized to the expected client load.
6. Segment GOOSE/SV onto a dedicated process-bus VLAN; validate `confRev` and `smpSynch`/timeouts in subscribers.
7. Keep the CA offline where possible; rotate device and user certificates on your PKI's schedule.

## Residual items / extension points

- GOOSE/SV IEC 62351-6 authentication is implemented (shared-key HMAC-SHA256); automated group-key distribution (IEC 62351-9 / GDOI) is left to the operator.
- Certificate revocation (CRL/OCSP) is delegated to the caller's own `rustls` configuration, which accepts a custom verifier; note that rustls has no "accept any certificate" mode, so there is no way to disable verification by accident.
- MMS Reporting and Control (direct + SBO) are implemented and inherit the `Authorizer`/`Audit` gating; Logging (LCB) and command-termination reports remain extensions.
