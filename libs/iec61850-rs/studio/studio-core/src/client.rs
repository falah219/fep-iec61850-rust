//! MMS client associations to real IEDs and RTUs: connect, browse, read,
//! write, reporting and control.
//!
//! Ported from `studio/client.go`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iec61850_mms::report::{opt, reason};
use iec61850_mms::{Client, ClientConfig, ObjectName, Report, TypeKind, TypedResult};
use iec61850_model::{AddCause, ControlCommand};
use iec61850_security::{client_config, CertificateKeyPair};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::state::Studio;
use crate::values::{
    annotate, last_name, opt_flds_text, parse_value, to_jvalue, trg_ops_text, trunc, type_label,
    write_kind, JTypeSpec, JValue,
};
use crate::StudioError;

/// How to reach an IED or RTU (Go `ConnConfig`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConnConfig {
    /// A display name; defaults to the address.
    pub name: String,
    /// Host name or IP address.
    pub host: String,
    /// TCP port; 0 means 102.
    pub port: u16,
    /// Use Session + Presentation + ACSE, which real IEDs require.
    pub full_stack: bool,
    /// Dial and request timeout in milliseconds; 0 means 5000.
    pub timeout_ms: u64,
    /// Connect with TLS (IEC 62351-4).
    pub tls: bool,
    /// PEM file holding the CA that signed the server certificate.
    pub ca_file: String,
    /// PEM file holding the client certificate, for mutual TLS.
    pub cert_file: String,
    /// PEM file holding the client private key.
    pub key_file: String,
    /// The name to validate the server certificate against; defaults to `host`.
    pub server_name: String,
    /// Accept any server certificate.
    pub skip_verify: bool,
    /// Browse the model right after connecting.
    pub auto_discover: bool,
}

/// The frontend's view of an open association (Go `ConnInfo`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnInfo {
    /// Identifier, e.g. `C1`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// The address connected to.
    pub addr: String,
    /// Whether the full OSI upper stack is in use.
    pub full_stack: bool,
    /// Whether TLS is in use.
    pub tls: bool,
    /// When the association was established, as local time.
    pub connected_at: String,
    /// Whether the association still appears usable.
    pub alive: bool,
    /// How many reports arrived.
    pub reports: u64,
    /// How many requests were sent.
    pub requests: u64,
    /// How many requests failed.
    pub errors: u64,
}

/// One dataset member carried in a report (Go `ReportEntry`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportEntry {
    /// Position in the dataset.
    pub index: usize,
    /// The member's reference, when it is known.
    pub r#ref: String,
    /// The reported value.
    pub value: JValue,
    /// Why it was included.
    pub reason: String,
}

/// A received report, as emitted to the frontend (Go `ReportEvent`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportEvent {
    /// Which association it arrived on.
    pub conn_id: String,
    /// When it arrived, as local time.
    pub received: String,
    /// The report identifier.
    pub rpt_id: String,
    /// The dataset reference.
    pub data_set: String,
    /// The sequence number.
    pub seq_num: u32,
    /// The time of entry, when reported.
    pub time: String,
    /// The configuration revision.
    pub conf_rev: u32,
    /// The entry identifier, as hex.
    pub entry_id: String,
    /// Whether the buffer overflowed.
    pub buf_ovfl: bool,
    /// Which optional fields the report carries.
    pub opt_flds: Vec<String>,
    /// The reported members.
    pub entries: Vec<ReportEntry>,
    /// The reasons, joined.
    pub reasons: String,
    /// Segmentation detail, when segmented.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub segment: String,
}

/// The browsed content of one logical device (Go `DomainModel`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainModel {
    /// The logical device (MMS domain) name.
    pub name: String,
    /// Every variable it holds.
    pub items: Vec<String>,
    /// Its datasets.
    pub data_sets: Vec<String>,
    /// Its report control blocks.
    pub rcbs: Vec<String>,
    /// Its controllable objects, as `LN$CO$DO`.
    pub controls: Vec<String>,
    /// Maps a control object to its `ctlModel`; -1 when unknown.
    pub ctl_models: HashMap<String, i32>,
    /// Why browsing failed, when it did.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// The result of a full discovery (Go `ServerModel`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerModel {
    /// Which association was browsed.
    pub conn_id: String,
    /// The logical devices found.
    pub domains: Vec<DomainModel>,
    /// How long browsing took, in milliseconds.
    pub ms: u64,
    /// How many variables were found in total.
    pub total: usize,
}

/// Addresses an MMS variable (Go `ItemRef`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemRef {
    /// The logical device (MMS domain).
    pub domain: String,
    /// The item, as `LN$FC$DO$DA`.
    pub item: String,
}

/// The outcome of a read (Go `ReadResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReadResult {
    /// The logical device read from.
    pub domain: String,
    /// The item read.
    pub item: String,
    /// Whether the read succeeded.
    pub ok: bool,
    /// The value read.
    pub value: JValue,
    /// Why the read failed, when it did.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// How long the request took, in milliseconds.
    pub ms: u64,
}

/// A read enriched with the variable's type description
/// (Go `DetailResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailResult {
    /// The read itself.
    #[serde(flatten)]
    pub read: ReadResult,
    /// The type description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#type: Option<JTypeSpec>,
    /// The type, rendered compactly.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub type_label: String,
    /// Which write kind suits this variable.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub write_kind: String,
    /// Why the type could not be read, when it could not.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub type_error: String,
}

/// A control service request from the UI (Go `ControlReq`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ControlReq {
    /// Which association to use.
    pub conn_id: String,
    /// The logical device.
    pub domain: String,
    /// The control object, as `LN$CO$DO`.
    pub item: String,
    /// `direct`, `sbow`, `sbo`, `select`, `selectw`, `operate` or `cancel`.
    pub mode: String,
    /// How to parse `value`.
    pub value_kind: String,
    /// The control value.
    pub value: String,
    /// Originator category.
    pub or_cat: i32,
    /// Originator identity.
    pub or_ident: String,
    /// Control sequence number.
    pub ctl_num: u8,
    /// Whether this is a test command.
    pub test: bool,
    /// Request the interlock check.
    pub interlock_check: bool,
    /// Request the synchro check.
    pub synchro_check: bool,
}

/// The outcome of a control sequence (Go `ControlResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlResult {
    /// Whether the whole sequence succeeded.
    pub ok: bool,
    /// The `AddCause` code of the last step.
    pub cause: i32,
    /// The `AddCause`, named.
    pub cause_text: String,
    /// Which step was last run.
    pub phase: String,
    /// The error, when a step failed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// How long the sequence took, in milliseconds.
    pub ms: u64,
    /// One line per step.
    pub steps: Vec<String>,
}

/// One MMS association to a device (Go `Conn`).
pub struct Conn {
    app: Arc<Studio>,
    cfg: ConnConfig,
    id: String,
    addr: String,
    client: Arc<Client>,
    at: chrono::DateTime<chrono::Local>,
    alive: AtomicBool,
    reports: AtomicU64,
    requests: AtomicU64,
    errors: AtomicU64,
    /// Caches `LD/LLN0$ds` → member references.
    ds_members: Mutex<HashMap<String, Vec<String>>>,
    /// Carries reports to the UI and to any waiting test step.
    tx: broadcast::Sender<ReportEvent>,
}

/// How many reports are buffered before the slowest reader loses the oldest.
const REPORT_QUEUE: usize = 256;

impl std::fmt::Debug for Conn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Conn")
            .field("id", &self.id)
            .field("addr", &self.addr)
            .field("alive", &self.alive.load(Ordering::Relaxed))
            .finish()
    }
}

impl Conn {
    /// The association's identifier.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The address connected to.
    pub fn addr(&self) -> &str {
        &self.addr
    }

    /// The configuration in use.
    pub fn config(&self) -> &ConnConfig {
        &self.cfg
    }

    /// The underlying MMS client.
    pub fn client(&self) -> &Arc<Client> {
        &self.client
    }

    /// The frontend's view of this association (Go `info`).
    pub fn info(&self) -> ConnInfo {
        ConnInfo {
            id: self.id.clone(),
            name: self.cfg.name.clone(),
            addr: self.addr.clone(),
            full_stack: self.cfg.full_stack,
            tls: self.cfg.tls,
            connected_at: self.at.format("%H:%M:%S").to_string(),
            alive: self.alive.load(Ordering::Relaxed),
            reports: self.reports.load(Ordering::Relaxed),
            requests: self.requests.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
        }
    }

    /// Releases the association (Go `close`).
    pub async fn close(&self) {
        if !self.alive.swap(false, Ordering::AcqRel) {
            return;
        }
        let _ = self.client.close().await;
    }

    /// Subscribes to this association's reports (Go `subscribe`).
    pub fn subscribe(&self) -> broadcast::Receiver<ReportEvent> {
        self.tx.subscribe()
    }

    /// Records request statistics and marks dead associations
    /// (Go `track`).
    fn track<T, E: std::fmt::Display>(&self, r: &Result<T, E>) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        if let Err(e) = r {
            self.errors.fetch_add(1, Ordering::Relaxed);
            let msg = e.to_string();
            // These are the errors a torn-down association produces.
            if ["closed", "EOF", "reset", "broken pipe"]
                .iter()
                .any(|m| msg.contains(m))
            {
                self.alive.store(false, Ordering::Relaxed);
            }
        }
    }

    /// The member references of a dataset, cached
    /// (Go `dataSetMembers`).
    pub async fn data_set_members(&self, reference: &str) -> Result<Vec<String>, StudioError> {
        if let Some(m) = self
            .ds_members
            .lock()
            .expect("dataset lock poisoned")
            .get(reference)
        {
            return Ok(m.clone());
        }
        let (domain, item) = reference.split_once('/').ok_or_else(|| {
            StudioError::Message(format!("referensi dataset tidak valid: {reference}"))
        })?;
        let r = self.client.get_data_set_directory(domain, item).await;
        self.track(&r);
        let members: Vec<String> = r?
            .into_iter()
            .map(|m| format!("{}/{}", m.domain, m.item))
            .collect();
        self.ds_members
            .lock()
            .expect("dataset lock poisoned")
            .insert(reference.to_string(), members.clone());
        Ok(members)
    }

    fn cached_members(&self, data_set: &str) -> Option<Vec<String>> {
        let map = self.ds_members.lock().expect("dataset lock poisoned");
        map.get(&data_set.replacen('.', "$", 1))
            .or_else(|| map.get(data_set))
            .cloned()
    }

    /// Converts a report into the event the frontend consumes
    /// (Go `toEvent`).
    fn to_event(&self, r: &Report) -> ReportEvent {
        let mut ev = ReportEvent {
            conn_id: self.id.clone(),
            received: chrono::Local::now().format("%H:%M:%S%.3f").to_string(),
            rpt_id: r.rpt_id.clone(),
            data_set: r.data_set.clone(),
            seq_num: r.seq_num,
            time: String::new(),
            conf_rev: r.conf_rev,
            entry_id: String::new(),
            buf_ovfl: r.buf_ovfl,
            opt_flds: opt_flds_text(&iec61850_mms::report::opt_flds_bits(r.opt_flds)),
            entries: Vec::new(),
            reasons: String::new(),
            segment: String::new(),
        };
        // A zero time of entry means the report carried none.
        if r.time_of_entry.time.timestamp() != 0 {
            ev.time = r
                .time_of_entry
                .time
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S%.3f")
                .to_string();
        }
        if !r.entry_id.is_empty() {
            ev.entry_id = r.entry_id.iter().map(|b| format!("{b:02X}")).collect();
        }
        if r.opt_flds & opt::SEGMENTATION != 0 {
            ev.segment = format!("sub={} more={}", r.sub_seq_num, r.more_seg_flw);
        }

        let members = if r.data_set.is_empty() {
            None
        } else {
            self.cached_members(&r.data_set)
        };
        let mut reasons = std::collections::BTreeSet::new();
        let mut k = 0usize;
        for (i, included) in r.inclusion.iter().enumerate() {
            if !included {
                continue;
            }
            let mut e = ReportEntry {
                index: i,
                r#ref: String::new(),
                value: JValue::default(),
                reason: String::new(),
            };
            if let Some(d) = r.data_refs.get(k) {
                e.r#ref = d.clone();
            } else if let Some(m) = members.as_ref().and_then(|m| m.get(i)) {
                e.r#ref = m.clone();
            }
            if let Some(td) = r.typed.get(k) {
                e.value = to_jvalue(td, last_name(&e.r#ref));
            }
            if let Some(&code) = r.reasons.get(k) {
                e.reason = reason_text(code);
                reasons.insert(e.reason.clone());
            }
            ev.entries.push(e);
            k += 1;
        }
        ev.reasons = reasons.into_iter().collect::<Vec<_>>().join(",");
        ev
    }
}

/// Names the reasons carried in a reason code (Go `reasonText`).
pub fn reason_text(r: u8) -> String {
    let mut out = Vec::new();
    for (bit, name) in [
        (reason::DATA_CHANGE, "dchg"),
        (reason::QUALITY_CHANGE, "qchg"),
        (reason::DATA_UPDATE, "dupd"),
        (reason::INTEGRITY, "integrity"),
        (reason::GI, "GI"),
        (reason::APPLICATION, "app"),
    ] {
        if r & bit != 0 {
            out.push(name);
        }
    }
    out.join("+")
}

/// Builds the TLS client configuration (Go `buildTLS`).
///
/// `skip_verify` is refused rather than honoured: rustls has no "accept any
/// certificate" switch, and a silent downgrade on a substation network would
/// defeat IEC 62351-4. The UI's checkbox therefore reports this instead.
fn build_tls(cfg: &ConnConfig) -> Result<Arc<rustls::ClientConfig>, StudioError> {
    if cfg.skip_verify {
        return Err(StudioError::Message(
            "TLS tanpa verifikasi sertifikat tidak didukung; isi file CA".into(),
        ));
    }
    if cfg.ca_file.is_empty() {
        return Err(StudioError::Message(
            "TLS memerlukan file CA (PEM) untuk memverifikasi sertifikat server".into(),
        ));
    }
    let pem = std::fs::read(&cfg.ca_file).map_err(|e| StudioError::Message(format!("CA: {e}")))?;
    let mut roots = rustls::RootCertStore::empty();
    let certs: Vec<_> = rustls_pemfile::certs(&mut pem.as_slice())
        .collect::<Result<_, _>>()
        .map_err(|e| StudioError::Message(format!("CA: {e}")))?;
    if certs.is_empty() {
        return Err(StudioError::Message(
            "CA: tidak ada sertifikat PEM yang valid".into(),
        ));
    }
    for c in certs {
        roots
            .add(c)
            .map_err(|e| StudioError::Message(format!("CA: {e}")))?;
    }
    let client_cert = if cfg.cert_file.is_empty() && cfg.key_file.is_empty() {
        None
    } else {
        Some(
            CertificateKeyPair::from_pem(
                &std::fs::read_to_string(&cfg.cert_file)
                    .map_err(|e| StudioError::Message(format!("sertifikat klien: {e}")))?,
                &std::fs::read_to_string(&cfg.key_file)
                    .map_err(|e| StudioError::Message(format!("kunci klien: {e}")))?,
            )
            .map_err(|e| StudioError::Message(format!("sertifikat klien: {e}")))?,
        )
    };
    client_config(client_cert.as_ref(), roots)
        .map_err(|e| StudioError::Message(format!("TLS: {e}")))
}

impl Studio {
    /// Opens an MMS association to a device (Go `Connect`).
    pub async fn connect(self: &Arc<Self>, mut cfg: ConnConfig) -> Result<ConnInfo, StudioError> {
        if cfg.port == 0 {
            cfg.port = 102;
        }
        if cfg.timeout_ms == 0 {
            cfg.timeout_ms = 5000;
        }
        if cfg.host.trim().is_empty() {
            return Err(StudioError::Message("alamat IP / host wajib diisi".into()));
        }
        let host = cfg.host.trim().to_string();
        // An IPv6 literal needs brackets, as Go's JoinHostPort added.
        let addr = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]:{}", cfg.port)
        } else {
            format!("{host}:{}", cfg.port)
        };

        let timeout = Duration::from_millis(cfg.timeout_ms);
        let mut ccfg = ClientConfig {
            full_stack: cfg.full_stack,
            dial_timeout: timeout,
            request_timeout: timeout,
            ..Default::default()
        };
        if cfg.tls {
            let server_name = if cfg.server_name.is_empty() {
                host.clone()
            } else {
                cfg.server_name.clone()
            };
            ccfg = ccfg.with_tls(build_tls(&cfg)?, server_name);
        }

        let stack = if cfg.full_stack {
            "full OSI"
        } else {
            "compact"
        };
        let tls_note = if cfg.tls { ", TLS" } else { "" };
        self.log(
            "tx",
            "client",
            format!("Menghubungkan ke {addr} ({stack}{tls_note})..."),
        );
        let start = Instant::now();
        let client = match Client::dial(&addr, ccfg).await {
            Ok(c) => c,
            Err(e) => {
                self.log("error", "client", format!("Gagal terhubung ke {addr}: {e}"));
                return Err(StudioError::Message(format!(
                    "gagal terhubung ke {addr}: {e}"
                )));
            }
        };

        let id = self.next_id("C");
        if cfg.name.is_empty() {
            cfg.name = addr.clone();
        }
        let (tx, _) = broadcast::channel(REPORT_QUEUE);
        let conn = Arc::new(Conn {
            app: Arc::clone(self),
            cfg,
            id: id.clone(),
            addr: addr.clone(),
            client: Arc::clone(&client),
            at: chrono::Local::now(),
            alive: AtomicBool::new(true),
            reports: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            ds_members: Mutex::new(HashMap::new()),
            tx,
        });

        // Reports are converted and fanned out on the client's reader task;
        // Go needed its own pump goroutine plus a queue for this.
        {
            let conn = Arc::clone(&conn);
            client.on_report(move |r| {
                let ev = conn.to_event(&r);
                conn.reports.fetch_add(1, Ordering::Relaxed);
                conn.app.log(
                    "rx",
                    &conn.id,
                    format!(
                        "Report {} seq={} {} ({} entri)",
                        ev.rpt_id,
                        ev.seq_num,
                        ev.reasons,
                        ev.entries.len()
                    ),
                );
                conn.app
                    .emit("report", serde_json::to_value(&ev).unwrap_or_default());
                // An error only means nobody is listening right now.
                let _ = conn.tx.send(ev);

                // A report whose dataset members are not cached yet: resolve
                // them so the next report carries member names.
                if !ev_needs_members(&r) {
                    return;
                }
                let conn = Arc::clone(&conn);
                let reference = r.data_set.replacen('.', "$", 1);
                tokio::spawn(async move {
                    let _ = conn.data_set_members(&reference).await;
                });
            });
        }
        {
            let (app, id) = (Arc::clone(self), id.clone());
            client.on_last_appl_error(move |e| {
                app.log(
                    "warn",
                    &id,
                    format!(
                        "LastApplError {}: AddCause={} ({}), Error={}, ctlNum={}",
                        e.cntrl_obj,
                        e.add_cause,
                        e.add_cause.standard(),
                        e.error,
                        e.ctl_num
                    ),
                );
            });
        }
        {
            let (app, id) = (Arc::clone(self), id.clone());
            client.on_information_report(move |r| {
                let vals: Vec<String> = r.values.iter().map(|v| v.to_string()).collect();
                app.log(
                    "rx",
                    &id,
                    format!(
                        "InformationReport {}: {}",
                        r.names.join(","),
                        vals.join(" | ")
                    ),
                );
            });
        }

        self.add_conn(Arc::clone(&conn));
        self.log(
            "ok",
            &id,
            format!(
                "Terhubung ke {} [{addr}] dalam {} ms",
                conn.cfg.name,
                start.elapsed().as_millis()
            ),
        );
        self.emit_connections();
        Ok(conn.info())
    }

    fn emit_connections(&self) {
        let list = self.list_connections();
        self.emit(
            "connections",
            serde_json::to_value(&list).unwrap_or_default(),
        );
    }

    /// Releases an association (Go `Disconnect`).
    pub async fn disconnect(&self, id: &str) -> Result<(), StudioError> {
        let conn = self.conn(id)?;
        conn.close().await;
        self.remove_conn(id);
        self.log("info", id, format!("Koneksi ke {} ditutup", conn.addr));
        self.emit_connections();
        Ok(())
    }

    /// All open associations (Go `ListConnections`).
    pub fn list_connections(&self) -> Vec<ConnInfo> {
        self.conns().iter().map(|c| c.info()).collect()
    }

    /// Browses the logical devices, variables, datasets, report control blocks
    /// and controllable objects of a device (Go `Discover`).
    pub async fn discover(&self, id: &str) -> Result<ServerModel, StudioError> {
        let conn = self.conn(id)?;
        let start = Instant::now();
        self.log("tx", id, "GetNameList (domain) ...");
        let r = conn.client.get_domain_names().await;
        conn.track(&r);
        let lds = match r {
            Ok(l) => l,
            Err(e) => {
                self.log("error", id, format!("GetNameList domain gagal: {e}"));
                return Err(e.into());
            }
        };

        let mut model = ServerModel {
            conn_id: id.to_string(),
            ..Default::default()
        };
        for ld in lds.iter() {
            let mut dm = DomainModel {
                name: ld.clone(),
                ..Default::default()
            };
            let r = conn.client.get_name_list(ld).await;
            conn.track(&r);
            match r {
                Ok(items) => dm.items = items,
                Err(e) => {
                    dm.error = e.to_string();
                    self.log("error", id, format!("GetNameList {ld} gagal: {e}"));
                }
            }
            let r = conn.client.get_data_set_names(ld).await;
            conn.track(&r);
            if let Ok(ds) = r {
                dm.data_sets = ds;
            }

            let mut controls = std::collections::BTreeSet::new();
            for it in &dm.items {
                let p: Vec<&str> = it.split('$').collect();
                if p.len() == 3 && (p[1] == "BR" || p[1] == "RP") {
                    dm.rcbs.push(it.clone());
                }
                if p.len() == 4 && p[1] == "CO" && p[3] == "Oper" {
                    controls.insert(format!("{}$CO${}", p[0], p[2]));
                }
            }
            dm.controls = controls.into_iter().collect();
            dm.ctl_models = read_ctl_models(&conn, ld, &dm.controls).await;
            model.total += dm.items.len();
            model.domains.push(dm);
        }
        model.ms = start.elapsed().as_millis() as u64;
        self.log(
            "ok",
            id,
            format!(
                "Discovery selesai: {} LD, {} variabel, {} ms",
                lds.len(),
                model.total,
                model.ms
            ),
        );
        Ok(model)
    }

    /// The member references of a dataset (Go `DataSetDirectory`).
    pub async fn data_set_directory(
        &self,
        id: &str,
        domain: &str,
        item: &str,
    ) -> Result<Vec<String>, StudioError> {
        self.conn(id)?
            .data_set_members(&format!("{domain}/{item}"))
            .await
    }

    /// Reads one variable (Go `Read`).
    pub async fn read(
        &self,
        id: &str,
        domain: &str,
        item: &str,
    ) -> Result<ReadResult, StudioError> {
        let refs = vec![ItemRef {
            domain: domain.to_string(),
            item: item.to_string(),
        }];
        let mut res = self.read_many(id, refs, true).await?;
        Ok(res.remove(0))
    }

    /// Reads several variables in one request (Go `ReadMany`).
    pub async fn read_many(
        &self,
        id: &str,
        refs: Vec<ItemRef>,
        log_it: bool,
    ) -> Result<Vec<ReadResult>, StudioError> {
        let conn = self.conn(id)?;
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let names: Vec<ObjectName> = refs
            .iter()
            .map(|r| ObjectName::new(r.domain.as_str(), r.item.as_str()))
            .collect();
        let start = Instant::now();
        let r = conn.client.read_typed(&names).await;
        conn.track(&r);
        let ms = start.elapsed().as_millis() as u64;
        let res = match r {
            Ok(res) => res,
            Err(e) => {
                if log_it {
                    self.log(
                        "error",
                        id,
                        format!("Read {}/{} gagal: {e}", refs[0].domain, refs[0].item),
                    );
                }
                return Err(e.into());
            }
        };

        let mut out = Vec::with_capacity(refs.len());
        for (i, r) in refs.iter().enumerate() {
            let mut rr = ReadResult {
                domain: r.domain.clone(),
                item: r.item.clone(),
                ms,
                ..Default::default()
            };
            match res.get(i) {
                None => rr.error = "tidak ada hasil".into(),
                Some(TypedResult::Failure(code)) => {
                    rr.error = iec61850_mms::data_access_error::name(*code).to_string()
                }
                Some(TypedResult::Success(data)) => {
                    rr.ok = true;
                    rr.value = to_jvalue(data, last_name(&r.item));
                }
            }
            if log_it {
                if rr.ok {
                    self.log(
                        "rx",
                        id,
                        format!(
                            "Read {}/{} = {} ({ms} ms)",
                            r.domain,
                            r.item,
                            trunc(&rr.value.text, 300)
                        ),
                    );
                } else {
                    self.log(
                        "warn",
                        id,
                        format!("Read {}/{} ditolak: {}", r.domain, r.item, rr.error),
                    );
                }
            }
            out.push(rr);
        }
        Ok(out)
    }

    /// Reads a variable and its type description, so the UI can show a named
    /// tree and pick the write kind (Go `ReadDetail`).
    pub async fn read_detail(
        &self,
        id: &str,
        domain: &str,
        item: &str,
    ) -> Result<DetailResult, StudioError> {
        let conn = self.conn(id)?;
        let mut d = DetailResult::default();
        let mut type_spec = None;
        let r = conn
            .client
            .get_variable_access_attributes(domain, item)
            .await;
        conn.track(&r);
        match r {
            Err(e) => d.type_error = e.to_string(),
            Ok(mut ts) => {
                ts.name = last_name(item).to_string();
                d.type_label = type_label(&ts);
                if ts.kind != TypeKind::Structure && ts.kind != TypeKind::Array {
                    d.write_kind = write_kind(&ts).to_string();
                }
                type_spec = Some(ts);
            }
        }
        d.read = self.read(id, domain, item).await?;
        if d.read.ok {
            if let Some(ts) = &type_spec {
                annotate(&mut d.read.value, ts);
            }
        }
        d.r#type = type_spec.as_ref().map(JTypeSpec::from);
        Ok(d)
    }

    /// Writes a value of the given kind (Go `Write`).
    pub async fn write(
        &self,
        id: &str,
        domain: &str,
        item: &str,
        kind: &str,
        value: &str,
    ) -> Result<(), StudioError> {
        let conn = self.conn(id)?;
        let v = parse_value(kind, value)?;
        let start = Instant::now();
        let r = conn.client.write_value(domain, item, v).await;
        conn.track(&r);
        match r {
            Err(e) => {
                self.log(
                    "error",
                    id,
                    format!("Write {domain}/{item} = {value} ({kind}) gagal: {e}"),
                );
                Err(e.into())
            }
            Ok(()) => {
                self.log(
                    "ok",
                    id,
                    format!(
                        "Write {domain}/{item} = {value} ({kind}) OK ({} ms)",
                        start.elapsed().as_millis()
                    ),
                );
                Ok(())
            }
        }
    }

    /// Reads every attribute of a report control block (Go `ReadRCB`).
    pub async fn read_rcb(
        &self,
        id: &str,
        domain: &str,
        rcb: &str,
    ) -> Result<HashMap<String, JValue>, StudioError> {
        let conn = self.conn(id)?;
        let mut attrs: Vec<&str> = vec![
            "RptID", "RptEna", "DatSet", "ConfRev", "OptFlds", "BufTm", "SqNum", "TrgOps",
            "IntgPd", "GI",
        ];
        if rcb.contains("$BR$") {
            attrs.extend(["PurgeBuf", "EntryID", "TimeOfEntry", "ResvTms"]);
        } else {
            attrs.push("Resv");
        }
        let names: Vec<ObjectName> = attrs
            .iter()
            .map(|a| ObjectName::new(domain, format!("{rcb}${a}")))
            .collect();

        let first = conn.client.read_typed(&names).await;
        let results: Vec<Option<TypedResult>> = match &first {
            Ok(res) if res.len() == names.len() => {
                conn.track(&first);
                res.iter().cloned().map(Some).collect()
            }
            _ => {
                // Some IEDs refuse a multi-variable read as a whole, because an
                // optional attribute such as ResvTms is missing or the request
                // is too large. One read per attribute still shows the rest.
                let why = match &first {
                    Err(e) => e.to_string(),
                    Ok(res) => format!("{} dari {} hasil", res.len(), names.len()),
                };
                self.log(
                    "error",
                    id,
                    format!("Read RCB {domain}/{rcb} gabungan gagal ({why}), mencoba per atribut"),
                );
                let mut out = Vec::with_capacity(names.len());
                let mut ok = 0;
                let mut last_err = None;
                for (name, attr) in names.iter().zip(&attrs) {
                    match conn.client.read_typed(std::slice::from_ref(name)).await {
                        Ok(mut r) if r.len() == 1 => {
                            out.push(Some(r.remove(0)));
                            ok += 1;
                        }
                        Ok(_) => {
                            self.log(
                                "error",
                                id,
                                format!("Read {rcb}${attr} gagal: respons kosong"),
                            );
                            last_err = Some(StudioError::Message("respons kosong".into()));
                            out.push(None);
                        }
                        Err(e) => {
                            self.log("error", id, format!("Read {rcb}${attr} gagal: {e}"));
                            last_err = Some(e.into());
                            out.push(None);
                        }
                    }
                }
                if ok == 0 {
                    let err = last_err
                        .unwrap_or_else(|| StudioError::Message("RCB tidak dapat dibaca".into()));
                    conn.errors.fetch_add(1, Ordering::Relaxed);
                    return Err(err);
                }
                out
            }
        };

        let mut out = HashMap::new();
        for (attr, result) in attrs.iter().zip(results) {
            let jv = match result {
                None => JValue::new("error", "gagal dibaca (lihat log)"),
                Some(TypedResult::Failure(code)) => {
                    JValue::new("error", iec61850_mms::data_access_error::name(code))
                }
                Some(TypedResult::Success(data)) => {
                    let mut jv = to_jvalue(&data, attr);
                    if let iec61850_mms::TypedData::BitString { bits, .. } = &data {
                        if !bits.is_empty() {
                            if *attr == "TrgOps" {
                                jv.hint = trg_ops_text(bits);
                            } else if *attr == "OptFlds" {
                                jv.hint = opt_flds_text(bits).join(" ");
                            }
                        }
                    }
                    jv
                }
            };
            out.insert((*attr).to_string(), jv);
        }
        Ok(out)
    }

    /// Enables or disables a report control block (Go `SetReport`).
    pub async fn set_report(
        &self,
        id: &str,
        domain: &str,
        rcb: &str,
        enable: bool,
    ) -> Result<(), StudioError> {
        let conn = self.conn(id)?;
        if enable {
            // Resolve the dataset first, so incoming reports carry member names.
            if let Ok(res) = conn
                .client
                .read_typed(&[ObjectName::new(domain, format!("{rcb}$DatSet"))])
                .await
            {
                if let Some(TypedResult::Success(iec61850_mms::TypedData::VisibleString(ds))) =
                    res.first()
                {
                    if !ds.is_empty() {
                        let conn = Arc::clone(&conn);
                        let reference = ds.replacen('.', "$", 1);
                        tokio::spawn(async move {
                            let _ = conn.data_set_members(&reference).await;
                        });
                    }
                }
            }
        }
        let r = if enable {
            conn.client.enable_report(domain, rcb).await
        } else {
            conn.client.disable_report(domain, rcb).await
        };
        conn.track(&r);
        let verb = if enable { "Enable" } else { "Disable" };
        match r {
            Err(e) => {
                self.log(
                    "error",
                    id,
                    format!("{verb} report {domain}/{rcb} gagal: {e}"),
                );
                Err(e.into())
            }
            Ok(()) => {
                self.log("ok", id, format!("{verb} report {domain}/{rcb} OK"));
                Ok(())
            }
        }
    }

    /// Triggers a general interrogation (Go `GeneralInterrogation`).
    pub async fn general_interrogation(
        &self,
        id: &str,
        domain: &str,
        rcb: &str,
    ) -> Result<(), StudioError> {
        let conn = self.conn(id)?;
        let r = conn.client.general_interrogation(domain, rcb).await;
        conn.track(&r);
        match r {
            Err(e) => {
                self.log("error", id, format!("GI {domain}/{rcb} gagal: {e}"));
                Err(e.into())
            }
            Ok(()) => {
                self.log("tx", id, format!("GI {domain}/{rcb} dikirim"));
                Ok(())
            }
        }
    }

    /// Writes a configuration attribute of a report control block
    /// (Go `WriteRCB`).
    pub async fn write_rcb(
        &self,
        id: &str,
        domain: &str,
        rcb: &str,
        attr: &str,
        kind: &str,
        value: &str,
    ) -> Result<(), StudioError> {
        self.write(id, domain, &format!("{rcb}${attr}"), kind, value)
            .await
    }

    /// Runs a control service sequence (Go `Control`).
    pub async fn control(&self, req: ControlReq) -> Result<ControlResult, StudioError> {
        let conn = self.conn(&req.conn_id)?;
        Ok(self.run_control(&conn, req).await)
    }

    /// Runs a control sequence against an association (Go `control`).
    pub(crate) async fn run_control(&self, conn: &Arc<Conn>, req: ControlReq) -> ControlResult {
        let mut res = ControlResult::default();
        let start = Instant::now();

        let kind = if req.value_kind.is_empty() {
            "boolean"
        } else {
            &req.value_kind
        };
        let val = match parse_value(kind, &req.value) {
            Ok(v) => v,
            Err(e) => {
                res.error = e.to_string();
                res.ms = start.elapsed().as_millis() as u64;
                return res;
            }
        };
        let mut check = 0u8;
        if req.synchro_check {
            check |= 1;
        }
        if req.interlock_check {
            check |= 2;
        }
        let cmd = ControlCommand {
            ctl_val: val,
            or_cat: req.or_cat,
            or_ident: req.or_ident.clone().into_bytes(),
            ctl_num: req.ctl_num,
            t: iec61850_model::Timestamp::now(),
            test: req.test,
            check,
        };
        let reference = format!("{}/{}", req.domain, req.item);
        let desc = format!(
            "{reference} ctlVal={} orCat={} ctlNum={} test={}",
            req.value, req.or_cat, req.ctl_num, req.test
        );

        let mode = if req.mode.is_empty() {
            "direct"
        } else {
            req.mode.as_str()
        };
        // Which services the mode runs, in order.
        let phases: &[&str] = match mode {
            "direct" | "operate" => &["Oper"],
            "sbow" => &["SBOw", "Oper"],
            "sbo" => &["SBO (read)", "Oper"],
            "selectw" => &["SBOw"],
            "select" => &["SBO (read)"],
            "cancel" => &["Cancel"],
            other => {
                res.error = format!("mode kontrol tidak dikenal: {other}");
                res.ms = start.elapsed().as_millis() as u64;
                return res;
            }
        };

        res.ok = true;
        for phase in phases {
            res.phase = (*phase).to_string();
            let t0 = Instant::now();
            let outcome = match *phase {
                "Oper" => conn.client.operate(&req.domain, &req.item, &cmd).await,
                "SBOw" => conn.client.select(&req.domain, &req.item, &cmd).await,
                "Cancel" => conn.client.cancel(&req.domain, &req.item, &cmd).await,
                // Normal select reads the SBO attribute; a non-empty value is
                // the grant.
                _ => select_normal(conn, &req).await,
            };
            conn.track(&outcome);
            let (cause, error) = match outcome {
                Ok(c) => (c, None),
                Err(e) => (AddCause::Unknown, Some(e.to_string())),
            };
            res.cause = cause.standard();
            res.cause_text = cause.to_string();
            match &error {
                None => res.steps.push(format!(
                    "{phase} → {} ({} ms)",
                    res.cause_text,
                    t0.elapsed().as_millis()
                )),
                Some(e) => {
                    res.steps.push(format!("{phase} → {}: {e}", res.cause_text));
                    res.error = e.clone();
                }
            }
            if error.is_none() && cause == AddCause::Success {
                self.log("ok", &conn.id, format!("Control {phase} {desc} OK"));
                continue;
            }
            self.log(
                "warn",
                &conn.id,
                format!(
                    "Control {phase} {desc} DITOLAK: {} {}",
                    res.cause_text, res.error
                ),
            );
            res.ok = false;
            break;
        }
        res.ms = start.elapsed().as_millis() as u64;
        res
    }
}

/// Reads the SBO attribute of a normal-security select (Go `selectNormal`).
async fn select_normal(
    conn: &Arc<Conn>,
    req: &ControlReq,
) -> Result<AddCause, iec61850_mms::MmsError> {
    let name = ObjectName::new(req.domain.as_str(), format!("{}$SBO", req.item));
    let res = conn.client.read_typed(std::slice::from_ref(&name)).await?;
    match res.first() {
        None => Err(iec61850_mms::MmsError::Protocol("select ditolak".into())),
        Some(TypedResult::Failure(code)) => Err(iec61850_mms::MmsError::Protocol(format!(
            "select ditolak: {}",
            iec61850_mms::data_access_error::name(*code)
        ))),
        Some(TypedResult::Success(iec61850_mms::TypedData::VisibleString(s))) if s.is_empty() => {
            Err(iec61850_mms::MmsError::Protocol(
                "select ditolak (SBO kosong)".into(),
            ))
        }
        Some(_) => Ok(AddCause::Success),
    }
}

/// Reads `LN$CF$DO$ctlModel` for every control object (Go `readCtlModels`).
async fn read_ctl_models(
    conn: &Arc<Conn>,
    domain: &str,
    controls: &[String],
) -> HashMap<String, i32> {
    let mut out: HashMap<String, i32> = controls.iter().map(|c| (c.clone(), -1)).collect();
    for page in controls.chunks(50) {
        let names: Vec<ObjectName> = page
            .iter()
            .map(|c| {
                ObjectName::new(
                    domain,
                    format!("{}$ctlModel", c.replacen("$CO$", "$CF$", 1)),
                )
            })
            .collect();
        let r = conn.client.read_typed(&names).await;
        conn.track(&r);
        let Ok(res) = r else { continue };
        for (c, result) in page.iter().zip(res) {
            if let TypedResult::Success(iec61850_mms::TypedData::Integer(n)) = result {
                out.insert(c.clone(), n as i32);
            }
        }
    }
    out
}

/// Reports whether a report's dataset members still need resolving.
fn ev_needs_members(r: &Report) -> bool {
    !r.data_set.is_empty() && r.data_refs.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{RecordingSink, Studio};
    use iec61850_sim::{Ied, IedConfig};
    use tokio_util::sync::CancellationToken;

    #[test]
    fn reason_codes_are_named() {
        assert_eq!(reason_text(reason::DATA_CHANGE), "dchg");
        assert_eq!(reason_text(reason::INTEGRITY), "integrity");
        assert_eq!(
            reason_text(reason::DATA_CHANGE | reason::GI),
            "dchg+GI",
            "several reasons are joined"
        );
        assert_eq!(reason_text(0), "");
    }

    #[test]
    fn tls_without_a_ca_is_refused_rather_than_insecure() {
        let err = build_tls(&ConnConfig {
            tls: true,
            ..Default::default()
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("CA"), "{err}");

        let err = build_tls(&ConnConfig {
            tls: true,
            skip_verify: true,
            ca_file: "/tmp/ca.pem".into(),
            ..Default::default()
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("tanpa verifikasi"), "{err}");
    }

    #[tokio::test]
    async fn connect_requires_a_host() {
        let app = Studio::headless();
        let err = app.connect(ConnConfig::default()).await.unwrap_err();
        assert!(err.to_string().contains("host wajib diisi"), "{err}");
        assert!(app.list_connections().is_empty());
    }

    /// Starts an IED simulator on an ephemeral port.
    async fn start_ied() -> (Arc<Ied>, String, CancellationToken) {
        let listener = iec61850_mms::Server::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        drop(listener);
        let bus = iec61850_l2::LoopbackBus::new();
        let ied = Ied::new(
            IedConfig::new("IED1", &addr)
                .with_app_id(0x3001)
                .with_transport(bus.port()),
        )
        .unwrap();
        let cancel = CancellationToken::new();
        {
            let (ied, c) = (Arc::clone(&ied), cancel.clone());
            tokio::spawn(async move {
                let _ = ied.run(c).await;
            });
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        (ied, addr, cancel)
    }

    #[tokio::test]
    async fn browse_read_write_and_control_a_device() {
        let (ied, addr, cancel) = start_ied().await;
        let sink = Arc::new(RecordingSink::default());
        let app = Studio::new(sink.clone(), Arc::new(crate::state::NoDialogs));

        let info = app
            .connect(ConnConfig {
                name: "IED1".into(),
                host: "127.0.0.1".into(),
                port: addr.rsplit(':').next().unwrap().parse().unwrap(),
                timeout_ms: 3000,
                ..Default::default()
            })
            .await
            .expect("connect");
        assert_eq!(info.id, "C1");
        assert!(info.alive);
        assert_eq!(app.list_connections().len(), 1);
        assert!(
            sink.names().contains(&"connections".to_string()),
            "connecting notifies the UI"
        );

        // Discovery finds the logical device, its variables and its control.
        let model = app.discover("C1").await.expect("discover");
        assert_eq!(model.conn_id, "C1");
        let ld = model
            .domains
            .iter()
            .find(|d| d.name == "IED1")
            .expect("the IED1 logical device");
        assert!(ld.items.iter().any(|i| i == "MMXU1$MX$Hz$mag$f"));
        assert!(
            ld.controls.contains(&"XCBR1$CO$Pos".to_string()),
            "the breaker is controllable: {:?}",
            ld.controls
        );
        assert_eq!(
            ld.ctl_models.get("XCBR1$CO$Pos"),
            Some(&-1),
            "the hand-built IED publishes no CF$Pos$ctlModel, so it reads as unknown"
        );
        assert!(ld.rcbs.iter().any(|r| r.contains("$BR$")));
        assert!(model.total > 0);

        // Read one and several variables.
        let r = app.read("C1", "IED1", "MMXU1$MX$Hz$mag$f").await.unwrap();
        assert!(r.ok, "{r:?}");
        assert!(r.value.as_number().unwrap() > 49.0);

        let many = app
            .read_many(
                "C1",
                vec![
                    ItemRef {
                        domain: "IED1".into(),
                        item: "MMXU1$MX$Hz$mag$f".into(),
                    },
                    ItemRef {
                        domain: "IED1".into(),
                        item: "XCBR1$ST$Pos$stVal".into(),
                    },
                    ItemRef {
                        domain: "IED1".into(),
                        item: "NOPE$ST$x".into(),
                    },
                ],
                false,
            )
            .await
            .expect("read many");
        assert_eq!(many.len(), 3);
        assert!(many[0].ok && many[1].ok);
        assert!(!many[2].ok, "an unknown item fails individually");
        assert!(!many[2].error.is_empty());

        // The type description drives the write kind.
        let d = app
            .read_detail("C1", "IED1", "MMXU1$MX$Hz$mag$f")
            .await
            .expect("read detail");
        assert_eq!(d.type_label, "float(32)");
        assert_eq!(d.write_kind, "float");
        assert_eq!(d.read.value.name, "f");

        // Write, then read back.
        app.write("C1", "IED1", "GGIO1$ST$IntLo$stVal", "boolean", "true")
            .await
            .expect("write");
        let r = app
            .read("C1", "IED1", "GGIO1$ST$IntLo$stVal")
            .await
            .unwrap();
        assert_eq!(r.value.text, "true");
        // A bad value is rejected before any request is sent.
        let err = app
            .write("C1", "IED1", "GGIO1$ST$IntLo$stVal", "boolean", "mungkin")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("boolean"), "{err}");

        // Select-before-operate closes the breaker.
        let res = app
            .control(ControlReq {
                conn_id: "C1".into(),
                domain: "IED1".into(),
                item: "XCBR1$CO$Pos".into(),
                mode: "sbow".into(),
                value_kind: "boolean".into(),
                value: "true".into(),
                or_cat: 3,
                ctl_num: 1,
                ..Default::default()
            })
            .await
            .expect("control");
        assert!(res.ok, "{res:?}");
        assert_eq!(res.cause_text, "success");
        assert_eq!(res.steps.len(), 2, "SBOw then Oper: {:?}", res.steps);
        assert!(ied.breaker_closed());

        // A direct operate on an SBO model is refused, and the refusal is
        // reported rather than raised as an error.
        let res = app
            .control(ControlReq {
                conn_id: "C1".into(),
                domain: "IED1".into(),
                item: "XCBR1$CO$Pos".into(),
                mode: "direct".into(),
                value: "false".into(),
                ctl_num: 2,
                ..Default::default()
            })
            .await
            .expect("control");
        assert!(!res.ok);
        assert_ne!(res.cause_text, "success");
        assert!(ied.breaker_closed(), "the breaker did not move");

        // An unknown mode is reported, not panicked on.
        let res = app
            .control(ControlReq {
                conn_id: "C1".into(),
                domain: "IED1".into(),
                item: "XCBR1$CO$Pos".into(),
                mode: "nonsense".into(),
                value: "true".into(),
                ..Default::default()
            })
            .await
            .expect("control");
        assert!(res.error.contains("mode kontrol"), "{res:?}");
        assert!(res.steps.is_empty(), "nothing was sent: {res:?}");

        // A value that cannot be parsed is refused before anything is sent.
        let res = app
            .control(ControlReq {
                conn_id: "C1".into(),
                domain: "IED1".into(),
                item: "XCBR1$CO$Pos".into(),
                mode: "direct".into(),
                value: "mungkin".into(),
                ..Default::default()
            })
            .await
            .expect("control");
        assert!(res.error.contains("boolean"), "{res:?}");

        app.disconnect("C1").await.expect("disconnect");
        assert!(app.list_connections().is_empty());
        assert!(app.conn("C1").is_err());
        cancel.cancel();
    }

    #[tokio::test]
    async fn reports_reach_the_frontend_and_subscribers() {
        let (_ied, addr, cancel) = start_ied().await;
        let sink = Arc::new(RecordingSink::default());
        let app = Studio::new(sink.clone(), Arc::new(crate::state::NoDialogs));
        app.connect(ConnConfig {
            host: "127.0.0.1".into(),
            port: addr.rsplit(':').next().unwrap().parse().unwrap(),
            timeout_ms: 3000,
            ..Default::default()
        })
        .await
        .expect("connect");

        let conn = app.conn("C1").unwrap();
        let mut reports = conn.subscribe();

        // The RCB attributes read back, including the decoded bit fields.
        let attrs = app
            .read_rcb("C1", "IED1", "LLN0$BR$brcb01")
            .await
            .expect("read RCB");
        assert_eq!(attrs["RptID"].kind, "visible-string");
        assert!(attrs.contains_key("TrgOps"));
        assert!(
            attrs["TrgOps"].hint.contains("dchg"),
            "trigger options are named: {:?}",
            attrs["TrgOps"]
        );
        assert!(attrs.contains_key("EntryID"), "a BRCB has EntryID");

        app.set_report("C1", "IED1", "LLN0$BR$brcb01", true)
            .await
            .expect("enable");
        app.general_interrogation("C1", "IED1", "LLN0$BR$brcb01")
            .await
            .expect("GI");

        let ev = tokio::time::timeout(Duration::from_secs(3), reports.recv())
            .await
            .expect("a report should arrive")
            .expect("a report value");
        assert_eq!(ev.conn_id, "C1");
        assert_eq!(ev.entries.len(), 5, "the StatusDS has five members");
        assert!(ev.reasons.contains("GI"), "reasons: {}", ev.reasons);
        assert!(
            ev.opt_flds.contains(&"seqNum".to_string()),
            "optional fields: {:?}",
            ev.opt_flds
        );
        assert!(
            sink.names().contains(&"report".to_string()),
            "the report reaches the UI"
        );
        assert!(conn.info().reports >= 1);

        app.set_report("C1", "IED1", "LLN0$BR$brcb01", false)
            .await
            .expect("disable");
        cancel.cancel();
    }
}
