# iec61850-rs

A pure-Rust IEC 61850 library with full protocol coverage and IEC 62443 / IEC 62351 security controls built in. No `unsafe` outside the raw layer-2 sockets, and no C dependencies.

The library implements the three IEC 61850 communication profiles end to end, projected from a single transport-agnostic ACSI information model:

- **MMS client & server** (IEC 61850-8-1 / ISO 9506) over the ISO stack: TPKT (RFC 1006) + COTP class 0, with ASN.1 BER encoded MMS PDUs. Read, Write, GetNameList, **Reporting (BRCB/URCB)** and **Control (direct + select-before-operate)** are implemented, over either a compact association or the **full OSI upper stack (Session + Presentation + ACSE)** for third-party interoperability.
- **GOOSE** (IEC 61850-8-1) publish/subscribe: real BER-encoded `goosePdu` in Ethertype `0x88B8` frames, with correct `stNum`/`sqNum` semantics, retransmission timing and `timeAllowedToLive` supervision.
- **Sampled Values** (IEC 61850-9-2 / 9-2LE): BER-encoded `savPdu` in Ethertype `0x88BA` frames, with `smpCnt` sequencing and gap detection.
- **SCL parser** (IEC 61850-6): parse SCD/ICD/CID/SSD and project an IED onto the runtime model, including GOOSE/SV network addressing from the `Communication` section.

Security is not a bolt-on. The MMS server accepts an `Authorizer` and an `AuditLogger`, and the `security` crate provides mutual-TLS transport protection, role-based access control, a tamper-evident hash-chained audit log, input validation / rate limiting aligned to IEC 62443, and **IEC 62351-6 HMAC authentication for GOOSE and Sampled Values** frames.

This is a port of the Go library `github.com/darysp/iec61850`; [MIGRATION.md](MIGRATION.md) records what changed and why.

## Install

```toml
[dependencies]
iec61850-mms = { path = "crates/mms" }
iec61850-model = { path = "crates/model" }
```

Requires Rust 1.82+ and a tokio runtime.

## Crate layout

| Crate | Responsibility |
|---|---|
| `iec61850-model` | ACSI information model: Server → LogicalDevice → LogicalNode → DataObject → DataAttribute, datasets, quality, timestamps, and Common Data Class constructors (SPS, DPC, SPC, MV, CMV, INS). |
| `iec61850-scl` | IEC 61850-6 SCL parser and projection onto `model::Server`. |
| `iec61850-mms` | MMS client & server: Read/Write/GetNameList, Reporting, Control, over compact COTP+MMS or the full Session+Presentation+ACSE stack. |
| `iec61850-goose` | GOOSE publisher & subscriber. |
| `iec61850-sv` | Sampled Values publisher & subscriber. |
| `iec61850-l2` | Layer-2 transport: in-process `LoopbackBus` (tests and demos), UDP multicast (simulation) and `RawTransport` for real LANs (Linux AF_PACKET, macOS BPF). |
| `iec61850-security` | IEC 62443/62351 controls: TLS/mTLS, RBAC, audit, validation, rate limiting, GOOSE/SV HMAC auth, and the `Authorizer`/`AuditLogger`/`Authenticator` traits the protocol crates accept. |
| `iec61850-sim` | Reusable IED (device) and SCADA (master) simulators, and `SclIed`: an IED simulator built from any ICD/CID/SCD. |
| `iec61850-data` | The shared MMS `Data` CHOICE codec (encoding, decoding, `UtcTime`, `BinaryTime`, quality octets). |
| `iec61850-ber` | Minimal ASN.1 BER TLV primitives shared by the protocol encoders. |

## Quick start

### MMS server

```rust
let model = model::Server::new("IED1");
let mmxu = LogicalNode::new("MMXU1", "MMXU").with_do(cdc::mv("PhV", 230.0));
model.add_logical_device(LogicalDevice::new("SENSORS").with_ln(mmxu));

let server = mms::Server::new(mms::ServerConfig::new(model));
server.listen_and_serve("0.0.0.0:102").await?;
```

### MMS client

```rust
let c = mms::Client::dial("127.0.0.1:102", mms::ClientConfig::default()).await?;

let names = c.get_name_list("SENSORS").await?;                       // browse
let v = c.read_value("SENSORS", "MMXU1$MX$PhV$mag$f").await?;        // read a leaf
c.write_value("SENSORS", "XCBR1$ST$Pos$stVal", Value::Int(1)).await?; // write
c.close().await?;
```

Item identifiers use the standard MMS form `LN$FC$DO$DA1$DA2`. The library maps them to model object references automatically.

### GOOSE publisher

```rust
let bus = LoopbackBus::new();   // or RawTransport::open("eth0", &[goose::ETHER_TYPE])?
let publisher = goose::Publisher::new(
    goose::PublisherConfig {
        gocb_ref: "IED1SENSORS/LLN0$GO$gcb01".into(),
        go_id: "gcb01".into(),
        conf_rev: 1,
        app_id: 1,
        ..Default::default()
    },
    bus.port(),
    Arc::new(move || vec![Value::Bool(trip), Value::Float32(current), Value::Quality(Quality::good())]),
);
tokio::spawn({ let p = Arc::clone(&publisher); async move { p.run(cancel).await } });
publisher.trigger(); // on an event: bumps stNum, resets sqNum, restarts the fast burst
```

### Sampled Values publisher

```rust
let publisher = sv::Publisher::new(
    sv::PublisherConfig {
        sv_id: "IED1_SV".into(), conf_rev: 1, app_id: 0x4000,
        sample_rate: 4000, smp_rate: 80, ..Default::default()
    },
    transport,
    Arc::new(move || vec![sv::Channel { value: ia, quality: Quality::good() } /* ... */]),
);
tokio::spawn(async move { publisher.run(cancel).await });
```

### Control (select-before-operate)

```rust
// Server: register a controllable object with a state machine.
model.add_control(
    ControlObject::new("SENSORS/XCBR1.Pos", ControlModel::SboEnhanced)
        .with_apply(|cmd| { /* move the breaker */ Ok(()) }),
);

// Client: full select-before-operate.
let cmd = ControlCommand::new(true).with_or_cat(3).with_ctl_num(1);
let cause = c.select_before_operate("SENSORS", "XCBR1$CO$Pos", &cmd).await?;
// cause == AddCause::Success on success; direct operate uses c.operate(...).
```

Every control is gated by the `Authorizer` (`Permission::Control`) and recorded in the audit log; the `test` flag validates without affecting the process.

### Reporting (BRCB / URCB)

```rust
// Server: expose a report control block over a dataset.
let mut rc = mms::ReportControl::new("SENSORS", "LLN0$BR$brcb01", data_set);
rc.conf_rev = 1;
rc.trg_ops = reason::DATA_CHANGE | reason::GI;
rc.integrity_period = Duration::from_secs(1);
server.add_report_control(rc);

// Client: subscribe and receive data-change / integrity / GI reports.
c.on_report(|r| println!("{} {:?} {:?}", r.seq_num, r.values, r.reasons));
c.enable_report("SENSORS", "LLN0$BR$brcb01").await?;
c.general_interrogation("SENSORS", "LLN0$BR$brcb01").await?;
```

Trigger options (`TrgOps`) and reason codes (`ReasonCode`):

| Code | Meaning | Bit | Constant |
|---|---|---|---|
| `dchg` | data value changed | 1 | `reason::DATA_CHANGE` |
| `qchg` | only the quality (`q`) changed — e.g. good → invalid | 2 | `reason::QUALITY_CHANGE` |
| `dupd` | data updated (refreshed) even though the value is the same | 3 | `reason::DATA_UPDATE` |
| `integrity` | periodic report of all members, sent without any change | 4 | `reason::INTEGRITY` |
| `GI` | general interrogation — the client requests the full picture | 5 | `reason::GI` |
| `app` | application trigger | 6 | `reason::APPLICATION` |

The bit column is the position in the MMS `TrgOps` / `ReasonCode` bit string on the wire. The library constants are internal masks with different values, and they are mapped to these positions when encoding.

### GOOSE / SV authentication (IEC 62351-6)

```rust
let auth: Arc<dyn Authenticator> = Arc::new(HmacAuthenticator::new(group_key, 16));
let publisher = goose::Publisher::new(
    goose::PublisherConfig { auth: Some(Arc::clone(&auth)), ..cfg }, transport, source);
let subscriber = goose::Subscriber::new(
    goose::SubscriberConfig { auth: Some(auth), require_auth: true, ..Default::default() },
    transport, handler);
// The same HmacAuthenticator works for sv::PublisherConfig / sv::SubscriberConfig.
```

### Full OSI stack (third-party interoperability)

```rust
let c = mms::Client::dial(addr, mms::ClientConfig::full_stack()).await?; // Session+Presentation+ACSE
```

The server auto-detects compact and full-stack clients on the first payload, so one server serves both.

### IED & SCADA simulators

Run a whole substation scenario in one process:

```sh
cargo run -p iec61850-examples --bin simulation_demo
```

Two IED simulators interlock each other over GOOSE while a SCADA master receives their reports and operates their breakers. See [SIMULATORS.md](SIMULATORS.md) for the multi-process version and the interactive SCADA shell.

### Browsing a third-party IED

```rust
let lds = c.get_domain_names().await?;                          // logical devices (VMD scope)
let names = c.get_name_list("IED1LD0").await?;                  // follows moreFollows paging
let ds = c.get_data_set_names("IED1LD0").await?;                // "LLN0$DataSet1", ...
let members = c.get_data_set_directory("IED1LD0", "LLN0$DataSet1").await?;
let ts = c.get_variable_access_attributes("IED1LD0", "XCBR1$ST$Pos").await?; // names + types
let res = c.read_typed(&[ObjectName::new("IED1LD0", "XCBR1$ST$Pos")]).await?; // wire types
c.on_last_appl_error(|e| println!("{} {}", e.cntrl_obj, e.add_cause));
```

Reports are decoded according to their `OptFlds` (sequence number, BinaryTime entry time, dataset, buffer overflow, EntryID, conf-rev, segmentation, data references, reason codes), so reports from commercial IEDs parse correctly.

### Simulate an IED from SCL

```rust
let doc = Arc::new(scl::Scl::parse_file("bay.icd")?);
let ied = sim::SclIed::new(sim::SclIedConfig::new(doc).with_mms_addr("0.0.0.0:102"))?;
tokio::spawn({ let i = Arc::clone(&ied); async move { i.run(cancel).await } });
ied.set_value("BCU1CTRL/GGIO1.Ind1.stVal", true)?;  // model from DataTypeTemplates,
                                                     // datasets, RCBs, controls, GOOSE
```

### Load an SCL file

```rust
let doc = scl::Scl::parse_file("station.scd")?;
let srv = doc.build_server("IED1")?;      // runtime model, DAI values applied
for g in doc.gse_configs() {              // GOOSE MAC/APPID/VLAN from Communication
    println!("{} {:?} {:#06x}", g.cb_name, g.mac, g.app_id);
}
```

## IEC 61850 Studio (desktop app)

[`studio/`](studio/README.md) is a desktop application (Tauri 2) built on this library for testing existing IEDs and RTUs — browse, read/write, reporting, control (SBO/SBOw/direct) with LastApplError causes, GOOSE sniffing and publishing, automated test scenarios with HTML reports — and for simulating IEDs from SCL files. Its whole backend is the `iec61850-studio-core` crate, which is unit-tested without a window; `cd studio/src-tauri && cargo tauri build` produces the app.

## Security (IEC 62443 / IEC 62351)

See [SECURITY.md](SECURITY.md) for the full control mapping. In brief:

```rust
let ca = security::Ca::new("Substation CA")?;
let server_cert = ca.issue("ied1.local", &["ied1.local"], &[])?;

let rbac = Arc::new(security::Rbac::new());
rbac.add_role(security::viewer()).add_role(security::engineer());
rbac.assign("engineer@ops", &["ENGINEER"]);   // identity = client-certificate CN

let audit = Arc::new(security::AuditLog::new(log_file)); // tamper-evident hash chain

let server = mms::Server::new(
    mms::ServerConfig::new(model)
        .with_tls(security::server_config(&server_cert, Some(ca.root_store()?))?) // require mTLS
        .with_authorizer(rbac)   // deny-by-default RBAC
        .with_audit(audit)       // every access logged
        .with_max_conns(50),     // resource-exhaustion guard
);
```

A client presents a certificate whose Common Name is its identity; the RBAC policy maps identities to roles, and the server denies any access not explicitly granted. Every read, write and browse — allowed or denied — is appended to a SHA-256 hash-chained audit log that `security::audit::verify_chain` can validate to detect tampering.

## Examples

Runnable programs in `examples/src/bin/` (each has a header comment):

- `mms_server` / `mms_client` — plain MMS browse/read/write over TCP.
- `control_client` — select-before-operate on a breaker, with audit output.
- `report_client` — enable a BRCB and stream data-change / integrity / GI reports.
- `secure_server` — mutual TLS + RBAC + audit, with an in-process viewer (denied write) and engineer (allowed write).
- `goose_publisher` / `goose_subscriber` — GOOSE with a loopback demo, or a real NIC on Linux.
- `sv_publisher` — a synthesised 50 Hz three-phase 9-2LE stream.
- `scl_load` — parse an SCD and print the model and network configuration.
- `ied_simulator` / `scada_simulator` — a device simulator and a SCADA master (see [SIMULATORS.md](SIMULATORS.md)).
- `simulation_demo` — two IEDs and a SCADA master in one process, showing the GOOSE interlock and MMS reporting/control together.
- `zzprobe` — read every status and measurand object of a third-party IED over the full OSI stack.

```sh
cargo run -p iec61850-examples --bin scl_load -- --file testdata/example.scd
cargo run -p iec61850-examples --bin goose_publisher
cargo run -p iec61850-examples --bin secure_server
```

Real GOOSE/SV on a physical interface uses an AF_PACKET raw socket on Linux (needs `CAP_NET_RAW`, typically root) or BPF on macOS (needs access to `/dev/bpf*`):

```sh
sudo cargo run -p iec61850-examples --bin goose_subscriber -- --iface eth0
```

## Testing

```sh
cargo test --workspace      # unit + end-to-end (MMS over loopback TCP, mTLS+RBAC)
cargo clippy --workspace --all-targets
cargo fmt --check
```

The suite is 405 tests across the ten library crates and the Studio backend, including full MMS associations over loopback TCP, two IEDs interlocking over GOOSE, and SCL files projected onto running servers. Tests do not need hardware, root or a network.

## Scope & interoperability notes

The MMS PDU encoding (Initiate, Read, Write, GetNameList, Reporting, Control, Data CHOICE, domain-specific ObjectName) follows ISO 9506-2 / IEC 61850-8-1 and is inspectable with Wireshark's MMS dissector. Two association modes are supported: a compact COTP+MMS handshake (default), and the full OSI upper stack — ISO 8327 Session, ISO 8823 Presentation and ISO 8650 ACSE (`crates/mms/src/osi.rs`) — selected with `ClientConfig::full_stack()`; the server auto-detects which a client uses. The full-stack encoders are structurally faithful to the standards (MMS application-context OID `1.0.9506.2.3`, ACSE + MMS presentation contexts) and are verified end to end between this library's endpoints; byte-exact interop with a specific third-party stack (for example libiec61850) should be validated against that stack.

Remaining natural extensions on top of the existing model and PDU layer: buffered-report entry buffering/EntryID resumption, logging (LCB), command-termination reports for enhanced-security control, GOOSE/SV IEC 62351-9 automated key distribution, and MMS file transfer.

## License

MIT — see [LICENSE](LICENSE).
