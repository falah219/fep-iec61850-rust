//! An IED simulator driven by an SCL description (ICD/CID/SCD).
//!
//! The resulting device serves the IED's full data model over MMS, registers
//! every controllable data object, instantiates the configured datasets and
//! report control blocks, and publishes the configured GOOSE control blocks.
//!
//! Ported from `pkg/sim/sclied.go`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use iec61850_goose::DEFAULT_DST_MAC;
use iec61850_goose::{data_set_source, Publisher as GoosePublisher, PublisherConfig};
use iec61850_l2::SharedTransport;
use iec61850_mms::report::{opt, reason};
use iec61850_mms::{ReportControl, Server as MmsServer, ServerConfig};
use iec61850_model::{
    AttrRef, BasicType as T, ControlCommand, ControlModel, ControlObject, DataObject, DataSet,
    FunctionalConstraint as FC, LogicalDevice, LogicalNode, Server as ModelServer, Timestamp,
    Value,
};
use iec61850_scl::{Fcda, Scl};
use iec61850_security::{AuditEvent, AuditLogger};
use tokio_util::sync::CancellationToken;

use crate::coerce::{set_model_value, touch, LooseValue};
use crate::{Logger, SimError};

/// Receives control events from a simulator.
pub type ControlSink = Arc<dyn Fn(ControlEvent) + Send + Sync>;

/// Receives connection events, with the peer address and whether it connected.
pub type ConnSink = Arc<dyn Fn(&str, bool) + Send + Sync>;

/// Receives audit records from a simulator's MMS server.
pub type AuditSink = Arc<dyn Fn(AuditRecord) + Send + Sync>;

/// Describes a control service executed against the simulator.
#[derive(Debug, Clone)]
pub struct ControlEvent {
    /// When the service ran.
    pub time: chrono::DateTime<chrono::Utc>,
    /// The control object reference `LD/LN.DO`.
    pub reference: String,
    /// The control value.
    pub ctl_val: Value,
    /// Whether the command was a test.
    pub test: bool,
    /// Originator category.
    pub or_cat: i32,
    /// Whether the command was applied to the model.
    pub applied: bool,
    /// Why it was not applied, when it was not.
    pub error: String,
}

/// Describes a controllable object of the simulator.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlInfo {
    /// The control object reference.
    pub reference: String,
    /// The `ctlModel` code.
    pub model: i32,
}

/// The runtime state of a simulated GOOSE control block.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GooseInfo {
    /// The control block reference.
    pub gocb_ref: String,
    /// The application identifier.
    pub go_id: String,
    /// The dataset reference.
    pub data_set: String,
    /// The APPID.
    pub app_id: u16,
    /// The destination MAC, formatted `01-0C-CD-01-00-01`.
    pub mac: String,
    /// The VLAN identifier.
    pub vlan_id: u16,
    /// The current state number.
    pub st_num: u32,
    /// The current sequence number.
    pub sq_num: u32,
    /// Number of dataset members.
    pub members: usize,
}

/// Describes a simulated report control block.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RcbInfo {
    /// The logical device.
    pub domain: String,
    /// The RCB item name.
    pub name: String,
    /// The report identifier.
    pub rpt_id: String,
    /// The dataset reference.
    pub data_set: String,
    /// Whether the RCB is buffered.
    pub buffered: bool,
    /// The integrity period in milliseconds.
    pub intg_pd_ms: i64,
}

/// Configures an IED simulator built from an SCL file.
#[derive(Clone)]
pub struct SclIedConfig {
    /// The parsed SCL document.
    pub doc: Arc<Scl>,
    /// The IED to simulate; empty selects the first IED in the file.
    pub ied_name: String,
    /// MMS listen address, e.g. `0.0.0.0:102`.
    pub mms_addr: String,
    /// When set, the MMS server requires TLS.
    #[cfg(feature = "tls")]
    pub tls: Option<Arc<rustls::ServerConfig>>,
    /// Carries the GOOSE publications: UDP multicast for simulation, a raw
    /// transport for a real LAN. `None` disables GOOSE.
    pub goose: Option<SharedTransport>,
    /// The source MAC written into GOOSE frames, the NIC's address on a real
    /// LAN. Zero leaves it to the transport.
    pub goose_src_mac: [u8; 6],
    /// Receives log lines.
    pub log: Option<Logger>,
    /// Receives control events.
    pub on_control: Option<ControlSink>,
    /// Receives connection events, with the peer address.
    pub on_conn: Option<ConnSink>,
    /// Receives every MMS access the server performs.
    pub on_audit: Option<AuditSink>,
}

/// A copy of an audit event, owned so it can cross a callback boundary.
///
/// Go passed `mms.AuditEvent` by value, with a pointer to the live
/// association; this carries the fields a UI needs without borrowing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRecord {
    /// When the access happened.
    pub time: chrono::DateTime<chrono::Utc>,
    /// The peer address.
    pub remote_addr: String,
    /// The authenticated identity, empty when unauthenticated.
    pub identity: String,
    /// What was attempted.
    pub permission: String,
    /// The object acted on.
    pub object_ref: String,
    /// Whether the access was allowed.
    pub allowed: bool,
    /// Free-form detail.
    pub detail: String,
}

impl std::fmt::Debug for SclIedConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SclIedConfig")
            .field("ied_name", &self.ied_name)
            .field("mms_addr", &self.mms_addr)
            .field("goose", &self.goose.is_some())
            .finish()
    }
}

impl SclIedConfig {
    /// Builds a configuration over a document.
    pub fn new(doc: Arc<Scl>) -> Self {
        Self {
            doc,
            ied_name: String::new(),
            mms_addr: "0.0.0.0:102".into(),
            #[cfg(feature = "tls")]
            tls: None,
            goose: None,
            goose_src_mac: [0; 6],
            log: None,
            on_control: None,
            on_conn: None,
            on_audit: None,
        }
    }

    /// Selects the IED to simulate.
    pub fn with_ied(mut self, name: impl Into<String>) -> Self {
        self.ied_name = name.into();
        self
    }

    /// Sets the MMS listen address.
    pub fn with_mms_addr(mut self, addr: impl Into<String>) -> Self {
        self.mms_addr = addr.into();
        self
    }

    /// Carries GOOSE over the given transport.
    pub fn with_goose(mut self, t: SharedTransport) -> Self {
        self.goose = Some(t);
        self
    }

    /// Sets the log sink.
    pub fn with_log(mut self, log: Logger) -> Self {
        self.log = Some(log);
        self
    }
}

struct AuditBridge {
    sink: AuditSink,
}

impl AuditLogger for AuditBridge {
    fn log(&self, event: &AuditEvent<'_>) {
        (self.sink)(AuditRecord {
            time: event.time,
            remote_addr: event
                .assoc
                .map(|a| a.remote_addr.clone())
                .unwrap_or_default(),
            identity: event
                .assoc
                .map(|a| a.peer_identity.clone())
                .unwrap_or_default(),
            permission: event.permission.as_str().to_string(),
            object_ref: event.object_ref.clone(),
            allowed: event.allowed,
            detail: event.detail.clone(),
        });
    }
}

struct SimGoose {
    info: Mutex<GooseInfo>,
    publisher: Option<Arc<GoosePublisher>>,
    data_set: Arc<DataSet>,
    last: Mutex<Vec<Value>>,
}

/// An IED simulator driven by an SCL description.
pub struct SclIed {
    cfg: SclIedConfig,
    ied: String,
    model: Arc<ModelServer>,
    server: Arc<MmsServer>,
    /// Built once, after the `Arc` exists, so the control closures can hold a
    /// weak reference back to the simulator.
    controls: OnceLock<Vec<ControlInfo>>,
    rcbs: OnceLock<Vec<RcbInfo>>,
    gooses: OnceLock<Vec<Arc<SimGoose>>>,
    block_ctl: AtomicBool,
    drift: AtomicBool,
    running: AtomicBool,
    cancel: Mutex<Option<CancellationToken>>,
    /// Load measurements of bays whose breaker is open, with the value to
    /// restore when it closes again, keyed by logical-device name.
    ///
    /// Go keyed this by `*model.LogicalDevice` and `*model.DataAttribute`
    /// pointers; names and handles are clearer and do not depend on identity.
    dead: Mutex<HashMap<String, Vec<(AttrRef, f32)>>>,
    /// Seeded per simulator so the analog drift is reproducible in tests.
    rng: Mutex<u64>,
}

impl std::fmt::Debug for SclIed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SclIed")
            .field("ied", &self.ied)
            .field("controls", &self.controls().len())
            .field("rcbs", &self.report_controls().len())
            .field("gooses", &self.gooses().len())
            .finish()
    }
}

impl SclIed {
    /// Builds the simulator, not yet listening (Go `NewSCLIED`).
    pub fn new(mut cfg: SclIedConfig) -> Result<Arc<Self>, SimError> {
        if cfg.ied_name.is_empty() {
            cfg.ied_name = cfg
                .doc
                .ieds
                .first()
                .map(|i| i.name.clone())
                .ok_or(SimError::MissingDocument)?;
        }
        let model = cfg.doc.build_server(&cfg.ied_name)?;

        let mut server_cfg = ServerConfig::new(Arc::clone(&model));
        #[cfg(feature = "tls")]
        if let Some(tls) = &cfg.tls {
            server_cfg = server_cfg.with_tls(Arc::clone(tls));
        }
        if let Some(sink) = &cfg.on_audit {
            server_cfg = server_cfg.with_audit(Arc::new(AuditBridge {
                sink: Arc::clone(sink),
            }));
        }
        if let Some(hook) = &cfg.on_conn {
            let hook = Arc::clone(hook);
            server_cfg.conn_hook = Some(Arc::new(move |assoc, connected| {
                hook(assoc.remote_addr(), connected);
            }));
        }
        let server = MmsServer::new(server_cfg);

        let ied = Arc::new(Self {
            ied: cfg.ied_name.clone(),
            cfg,
            model: Arc::clone(&model),
            server,
            controls: OnceLock::new(),
            rcbs: OnceLock::new(),
            gooses: OnceLock::new(),
            block_ctl: AtomicBool::new(false),
            drift: AtomicBool::new(false),
            running: AtomicBool::new(false),
            cancel: Mutex::new(None),
            dead: Mutex::new(HashMap::new()),
            rng: Mutex::new(0x2545F491_4F6CDD1D),
        });

        // The control closures hold a weak reference to the simulator, so the
        // tables are filled in after the `Arc` exists rather than before.
        let _ = ied.controls.set(register_controls(&ied));
        attach_control_closures(&ied);
        let (rcbs, gooses) = build_data_sets_and_reports(&ied);
        let _ = ied.rcbs.set(rcbs);
        let _ = ied.gooses.set(gooses);

        for ld in ied.model.logical_devices() {
            ied.follow_breaker(&ld);
        }
        Ok(ied)
    }

    /// The simulated data model (Go `Model`).
    pub fn model(&self) -> &Arc<ModelServer> {
        &self.model
    }

    /// The underlying MMS server.
    pub fn mms_server(&self) -> &Arc<MmsServer> {
        &self.server
    }

    /// The simulated IED name (Go `IEDName`).
    pub fn ied_name(&self) -> &str {
        &self.ied
    }

    /// The registered controllable objects (Go `Controls`).
    pub fn controls(&self) -> &[ControlInfo] {
        self.controls.get().map(Vec::as_slice).unwrap_or(&[])
    }

    /// The configured report control blocks (Go `ReportControls`).
    pub fn report_controls(&self) -> &[RcbInfo] {
        self.rcbs.get().map(Vec::as_slice).unwrap_or(&[])
    }

    fn gooses(&self) -> &[Arc<SimGoose>] {
        self.gooses.get().map(Vec::as_slice).unwrap_or(&[])
    }

    /// The GOOSE publications and their counters (Go `GOOSEControls`).
    pub fn goose_controls(&self) -> Vec<GooseInfo> {
        self.gooses()
            .iter()
            .map(|g| {
                let mut info = g.info.lock().expect("goose lock poisoned").clone();
                if let Some(p) = &g.publisher {
                    let (st, sq) = p.state_numbers();
                    info.st_num = st;
                    info.sq_num = sq;
                }
                info
            })
            .collect()
    }

    /// Makes every subsequent operate fail, simulating an interlock or local
    /// mode, to test how a master handles a rejected command
    /// (Go `SetBlockControls`).
    pub fn set_block_controls(&self, on: bool) {
        self.block_ctl.store(on, Ordering::Release);
    }

    /// Reports whether controls are blocked.
    pub fn controls_blocked(&self) -> bool {
        self.block_ctl.load(Ordering::Acquire)
    }

    /// Enables a random walk of all measured (MX) float values
    /// (Go `SetAnalogDrift`).
    pub fn set_analog_drift(&self, on: bool) {
        self.drift.store(on, Ordering::Release);
    }

    /// Reports whether the simulator is running.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn log(&self, line: &str) {
        if let Some(log) = &self.cfg.log {
            log(line);
        }
    }

    /// Maps an SCL `ldInst` to the model logical-device name (Go `ldName`).
    fn ld_name(&self, inst: &str) -> String {
        format!("{}{inst}", self.ied)
    }

    /// Serves MMS and publishes GOOSE until `cancel` is triggered
    /// (Go `Run`).
    pub async fn run(self: &Arc<Self>, cancel: CancellationToken) -> Result<(), SimError> {
        *self.cancel.lock().expect("cancel lock poisoned") = Some(cancel.clone());
        self.running.store(true, Ordering::Release);

        let listener = MmsServer::bind(&self.cfg.mms_addr).await?;
        let bound = listener
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| self.cfg.mms_addr.clone());
        let server_task = {
            let s = Arc::clone(&self.server);
            tokio::spawn(async move { s.serve(listener).await })
        };

        let mut tasks = Vec::new();
        for g in self.gooses() {
            if let Some(p) = &g.publisher {
                *g.last.lock().expect("goose lock poisoned") = g.data_set.values();
                let p = Arc::clone(p);
                let c = cancel.clone();
                tasks.push(tokio::spawn(async move { p.run(c).await }));
            }
        }
        let watch = {
            let ied = Arc::clone(self);
            let c = cancel.clone();
            tokio::spawn(async move { ied.watch(c).await })
        };

        self.log(&format!(
            "[{}] simulator running: MMS {bound}, {} LD, {} controls, {} RCB, {} GOOSE",
            self.ied,
            self.model.logical_devices().len(),
            self.controls().len(),
            self.report_controls().len(),
            self.gooses().len()
        ));

        cancel.cancelled().await;
        self.server.close();
        watch.abort();
        for t in tasks {
            t.abort();
        }
        server_task.abort();
        self.running.store(false, Ordering::Release);
        Ok(())
    }

    /// Cancels a running simulator (Go `Stop`).
    pub fn stop(&self) {
        if let Some(c) = self.cancel.lock().expect("cancel lock poisoned").as_ref() {
            c.cancel();
        }
    }

    /// Triggers GOOSE on dataset changes and drives analog drift
    /// (Go `watch`).
    async fn watch(self: Arc<Self>, cancel: CancellationToken) {
        let mut ticker = tokio::time::interval(Duration::from_millis(10));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_drift = Instant::now();
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = ticker.tick() => {}
            }
            self.poll_goose();
            if self.drift.load(Ordering::Acquire) && last_drift.elapsed() >= Duration::from_secs(1)
            {
                last_drift = Instant::now();
                self.drift_once();
            }
        }
    }

    /// Triggers any GOOSE control block whose dataset changed.
    ///
    /// Exposed so tests need not wait for the watch ticker.
    pub fn poll_goose(&self) {
        for g in self.gooses() {
            let Some(p) = &g.publisher else { continue };
            let cur = g.data_set.values();
            let mut last = g.last.lock().expect("goose lock poisoned");
            if *last != cur {
                *last = cur;
                drop(last);
                p.trigger();
            }
        }
    }

    /// Applies a control to the model (Go `applyControl`).
    fn apply_control(
        &self,
        ld: &Arc<LogicalDevice>,
        ln: &Arc<LogicalNode>,
        obj: &Arc<DataObject>,
        reference: &str,
        cmd: &ControlCommand,
    ) -> Result<(), iec61850_model::ApplyError> {
        let mut event = ControlEvent {
            time: chrono::Utc::now(),
            reference: reference.to_string(),
            ctl_val: cmd.ctl_val.clone(),
            test: cmd.test,
            or_cat: cmd.or_cat,
            applied: false,
            error: String::new(),
        };
        if self.controls_blocked() {
            event.error = "blocked by simulator (interlock/local)".into();
            self.notify_control(event.clone());
            return Err(iec61850_model::ApplyError(event.error));
        }
        if let Err(e) = apply_ctl_val(obj, cmd) {
            event.error = e.clone();
            self.notify_control(event);
            return Err(iec61850_model::ApplyError(e));
        }
        // A switch controller drives the circuit breaker or disconnector of the
        // same instance, as a real bay does.
        if ln.class == "CSWI" && obj.name == "Pos" {
            let inst = ln.name.strip_prefix("CSWI").unwrap_or("");
            for class in ["XCBR", "XSWI"] {
                if let Some(peer) = ld.logical_node(&format!("{class}{inst}")) {
                    if let Some(pos) = peer.data_object("Pos") {
                        let _ = apply_ctl_val(&pos, cmd);
                    }
                }
            }
        }
        self.follow_breaker(ld);
        event.applied = true;
        self.notify_control(event);
        self.log(&format!(
            "[{}] control {reference} ctlVal={} applied",
            self.ied, cmd.ctl_val
        ));
        Ok(())
    }

    fn notify_control(&self, event: ControlEvent) {
        if let Some(cb) = &self.cfg.on_control {
            cb(event);
        }
    }

    /// Makes the load measurements of a logical device drop to zero while its
    /// circuit breaker is open, and come back when it closes
    /// (Go `followBreaker`).
    pub fn follow_breaker(&self, ld: &Arc<LogicalDevice>) {
        let Some(cb) = ld.logical_nodes.iter().find(|ln| ln.class == "XCBR") else {
            return;
        };
        let Some(state) = cb
            .data_object("Pos")
            .and_then(|p| p.attr("stVal"))
            .and_then(|a| a.get().as_i64())
        else {
            return;
        };
        let open = state != crate::ied::POS_CLOSED;

        let mut dead = self.dead.lock().expect("dead lock poisoned");
        let is_dead = dead.contains_key(&ld.name);
        if open && !is_dead {
            let mut saved = Vec::new();
            for ln in &ld.logical_nodes {
                if ln.class != "MMXU" {
                    continue;
                }
                for obj in &ln.data_objects {
                    if !matches!(
                        obj.name.as_str(),
                        "TotW" | "TotVAr" | "TotVA" | "A" | "W" | "VAr" | "VA"
                    ) {
                        continue;
                    }
                    each_mag_f(obj, &mut |f: &AttrRef| {
                        let prev = f.get().as_f32().unwrap_or(0.0);
                        saved.push((Arc::clone(f), prev));
                        let _ = f.set(Value::Float32(0.0));
                    });
                    touch(obj);
                }
            }
            dead.insert(ld.name.clone(), saved);
        } else if !open && is_dead {
            if let Some(saved) = dead.remove(&ld.name) {
                for (f, val) in saved {
                    let _ = f.set(Value::Float32(val));
                }
            }
            for ln in &ld.logical_nodes {
                if ln.class == "MMXU" {
                    for obj in &ln.data_objects {
                        touch(obj);
                    }
                }
            }
        }
    }

    /// Reports whether a logical device's load measurements are zeroed because
    /// its breaker is open.
    pub fn is_dead(&self, ld_name: &str) -> bool {
        self.dead
            .lock()
            .expect("dead lock poisoned")
            .contains_key(ld_name)
    }

    /// Applies one step of the analog random walk (Go `driftOnce`).
    pub fn drift_once(&self) {
        let dead: Vec<String> = self
            .dead
            .lock()
            .expect("dead lock poisoned")
            .keys()
            .cloned()
            .collect();
        for ld in self.model.logical_devices() {
            if dead.contains(&ld.name) {
                continue;
            }
            for ln in &ld.logical_nodes {
                for obj in &ln.data_objects {
                    let mut changed = false;
                    for a in &obj.attributes {
                        if self.drift_attr(a, a.fc.as_ref() == Some(&FC::Measurand)) {
                            changed = true;
                        }
                    }
                    if changed {
                        touch(obj);
                    }
                }
            }
        }
    }

    fn drift_attr(&self, a: &AttrRef, mut mx: bool) -> bool {
        if let Some(fc) = &a.fc {
            mx = *fc == FC::Measurand;
        }
        if !mx {
            if a.fc.is_none() {
                let mut changed = false;
                for c in &a.children {
                    if self.drift_attr(c, false) {
                        changed = true;
                    }
                }
                return changed;
            }
            return false;
        }
        if a.ty == T::Float32 && a.name == "f" {
            let v = a.get().as_f32().unwrap_or(0.0);
            let step = self.normal() as f32 * 0.003 * (v.abs() + 1.0);
            let _ = a.set(Value::Float32(v + step));
            return true;
        }
        // Only the magnitude drifts; angles stay fixed.
        let mut changed = false;
        for c in &a.children {
            if self.drift_attr(c, true) {
                changed = true;
            }
        }
        changed
    }

    /// A standard-normal sample from a small xorshift generator.
    ///
    /// Go used `math/rand.NormFloat64`; keeping the generator inside the
    /// simulator makes drift reproducible and avoids a random-number crate.
    fn normal(&self) -> f64 {
        let mut s = self.rng.lock().expect("rng lock poisoned");
        let mut next = || {
            *s ^= *s << 13;
            *s ^= *s >> 7;
            *s ^= *s << 17;
            (*s >> 11) as f64 / (1u64 << 53) as f64
        };
        // Box-Muller, with the uniform sample kept away from zero.
        let u1 = next().max(f64::MIN_POSITIVE);
        let u2 = next();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }

    /// Writes a value into the model as the process would, refreshing the data
    /// object's timestamp so reports and GOOSE see the change
    /// (Go `SetValue`).
    pub fn set_value(&self, reference: &str, v: impl Into<LooseValue>) -> Result<(), SimError> {
        set_model_value(&self.model, reference, v)
    }
}

/// Collects the controllable data objects of a model (Go `registerControls`,
/// first half).
fn register_controls(ied: &SclIed) -> Vec<ControlInfo> {
    let mut out = Vec::new();
    for ld in ied.model.logical_devices() {
        for ln in &ld.logical_nodes {
            for obj in &ln.data_objects {
                let reference = format!("{}/{}.{}", ld.name, ln.name, obj.name);
                let ctl_model = obj
                    .attr("ctlModel")
                    .and_then(|a| a.get().as_i64())
                    .map(|n| n as i32);
                let has_oper = obj.attr("Oper").is_some();
                match ctl_model {
                    Some(0) => continue,           // status-only
                    None if !has_oper => continue, // not controllable
                    _ => {}
                }
                let model_code = ctl_model.unwrap_or(ControlModel::DirectNormal.code());
                out.push(ControlInfo {
                    reference,
                    model: model_code,
                });
            }
        }
    }
    out.sort_by(|a, b| a.reference.cmp(&b.reference));
    out
}

/// Registers each control object with a closure that applies it
/// (Go `registerControls`, second half).
fn attach_control_closures(ied: &Arc<SclIed>) {
    for info in ied.controls() {
        let Some((ld_name, rest)) = info.reference.split_once('/') else {
            continue;
        };
        let Some((ln_name, do_name)) = rest.split_once('.') else {
            continue;
        };
        let Some(ld) = ied.model.logical_device(ld_name) else {
            continue;
        };
        let Some(ln) = ld.logical_node(ln_name) else {
            continue;
        };
        let Some(obj) = ln.data_object(do_name) else {
            continue;
        };

        let mut co = ControlObject::new(&info.reference, ControlModel::from_code(info.model));
        if let Some(n) = obj.attr("sboTimeout").and_then(|a| a.get().as_i64()) {
            if n > 0 {
                co = co.with_select_timeout(Duration::from_millis(n as u64));
            }
        }
        let weak = Arc::downgrade(ied);
        let reference = info.reference.clone();
        let (ld, ln, obj) = (Arc::clone(&ld), Arc::clone(&ln), Arc::clone(&obj));
        ied.model
            .add_control(co.with_apply(move |cmd| match weak.upgrade() {
                None => Err(iec61850_model::ApplyError("simulator stopped".into())),
                Some(ied) => ied.apply_control(&ld, &ln, &obj, &reference, cmd),
            }));
    }
}

/// Updates the status of a data object from a control value
/// (Go `applyCtlVal`).
fn apply_ctl_val(obj: &Arc<DataObject>, cmd: &ControlCommand) -> Result<(), String> {
    // APC: an analogue setpoint.
    if let Some(mx) = obj.attr("mxVal") {
        if let Some(f) = mx.child("f") {
            if let Some(v) = cmd.ctl_val.as_f64() {
                let _ = f.set(Value::Float32(v as f32));
            }
        }
        touch(obj);
        return Ok(());
    }
    let Some(st) = obj.attr("stVal") else {
        return Err(format!("no stVal on {}", obj.name));
    };
    match st.ty {
        T::CodedEnum => {
            // Dbpos: a close is state 2, an open state 1.
            let closed = cmd.ctl_val.as_bool().unwrap_or(false);
            let _ = st.set(Value::Int(if closed {
                crate::ied::POS_CLOSED
            } else {
                crate::ied::POS_OPEN
            }));
        }
        T::Boolean => {
            let _ = st.set(Value::Bool(cmd.ctl_val.as_bool().unwrap_or(false)));
        }
        _ => {
            if let Some(n) = cmd.ctl_val.as_i64() {
                let _ = st.set(crate::coerce::coerce_to_attr(&st, &LooseValue::Int(n)));
            } else if let Some(b) = cmd.ctl_val.as_bool() {
                let _ = st.set(crate::coerce::coerce_to_attr(&st, &LooseValue::Bool(b)));
            }
        }
    }
    if let Some(cn) = obj.attr("ctlNum") {
        let _ = cn.set(crate::coerce::coerce_to_attr(
            &cn,
            &LooseValue::Int(cmd.ctl_num as i64),
        ));
    }
    touch(obj);
    Ok(())
}

/// Calls `f` for every `mag.f` float of a measured data object
/// (Go `eachMagF`).
fn each_mag_f(obj: &Arc<DataObject>, f: &mut impl FnMut(&AttrRef)) {
    fn walk(a: &AttrRef, in_mag: bool, f: &mut impl FnMut(&AttrRef)) {
        if in_mag && a.name == "f" && a.ty == T::Float32 {
            f(a);
            return;
        }
        for c in &a.children {
            walk(c, in_mag || a.name == "mag", f);
        }
    }
    for a in &obj.attributes {
        walk(a, a.name == "mag", f);
    }
}

/// Renders an FCDA as a model reference with the IED name prefixed
/// (Go `fcdaRef`).
fn fcda_ref(ied: &str, f: &Fcda) -> String {
    let ln = if f.ln_class == "LLN0" {
        "LLN0".to_string()
    } else {
        format!("{}{}{}", f.prefix, f.ln_class, f.ln_inst)
    };
    let mut r = format!("{ied}{}/{ln}.{}", f.ld_inst, f.do_name);
    if !f.da_name.is_empty() {
        r.push('.');
        r.push_str(&f.da_name);
    }
    r
}

/// Instantiates the datasets, report control blocks and GOOSE control blocks
/// described by the SCL (Go `buildDataSetsAndReports`).
fn build_data_sets_and_reports(ied: &SclIed) -> (Vec<RcbInfo>, Vec<Arc<SimGoose>>) {
    let mut rcbs = Vec::new();
    let mut gooses = Vec::new();
    let gses = ied.cfg.doc.gse_configs();

    for scl_ied in ied.cfg.doc.ieds.iter().filter(|i| i.name == ied.ied) {
        for ap in &scl_ied.access_points {
            let Some(server) = &ap.server else { continue };
            for ld in &server.ldevices {
                let ld_name = ied.ld_name(&ld.inst);
                let Some(mld) = ied.model.logical_device(&ld_name) else {
                    continue;
                };
                for ln in ld.all_lns() {
                    if ln.ln_class.is_empty() {
                        continue;
                    }
                    let Some(mln) = mld.logical_node(&ln.name()) else {
                        continue;
                    };

                    // Datasets.
                    let mut by_name: HashMap<String, Arc<DataSet>> = HashMap::new();
                    for d in &ln.data_sets {
                        let ds = DataSet::new(&d.name);
                        for f in &d.fcdas {
                            let reference = fcda_ref(&ied.ied, f);
                            if !ds.add_member(&ied.model, &reference, f.functional_constraint()) {
                                ied.log(&format!(
                                    "[{}] dataset {}: unresolved member {reference}",
                                    ied.ied, d.name
                                ));
                            }
                        }
                        mln.add_data_set(Arc::clone(&ds));
                        by_name.insert(d.name.clone(), ds);
                    }

                    // Report control blocks.
                    for rc in &ln.report_controls {
                        let Some(ds) = by_name.get(&rc.dat_set) else {
                            continue;
                        };
                        let buffered = rc.is_buffered();
                        let fc = if buffered { "BR" } else { "RP" };

                        let mut trg = 0u8;
                        if iec61850_scl::is_true(&rc.trg_ops.dchg) {
                            trg |= reason::DATA_CHANGE;
                        }
                        if iec61850_scl::is_true(&rc.trg_ops.qchg) {
                            trg |= reason::QUALITY_CHANGE;
                        }
                        if iec61850_scl::is_true(&rc.trg_ops.dupd) {
                            trg |= reason::DATA_UPDATE;
                        }
                        if iec61850_scl::is_true(&rc.trg_ops.gi) || trg == 0 {
                            trg |= reason::GI;
                        }
                        let mut intg = Duration::ZERO;
                        if iec61850_scl::is_true(&rc.trg_ops.period) {
                            intg = Duration::from_millis(atoi_def(&rc.intg_pd, 0) as u64);
                            trg |= reason::INTEGRITY;
                        }
                        let mut opt_flds = 0u16;
                        if iec61850_scl::is_true(&rc.opt_fields.data_ref) {
                            opt_flds |= opt::DATA_REF;
                        }
                        if iec61850_scl::is_true(&rc.opt_fields.buf_ovfl) && buffered {
                            opt_flds |= opt::BUF_OVFL;
                        }

                        let max = atoi_def(&rc.rpt_enabled.max, 1).max(1);
                        for i in 1..=max {
                            let name = if max > 1 {
                                format!("{}{i:02}", rc.name)
                            } else {
                                rc.name.clone()
                            };
                            let item = format!("{}${fc}${name}", mln.name);
                            let rpt_id = if rc.rpt_id.is_empty() {
                                format!("{ld_name}/{item}")
                            } else {
                                rc.rpt_id.clone()
                            };
                            let mut control = ReportControl::new(&ld_name, &item, Arc::clone(ds));
                            control.rpt_id = rpt_id.clone();
                            control.conf_rev = atoi_def(&rc.conf_rev, 1) as u32;
                            control.trg_ops = trg;
                            control.integrity_period = intg;
                            control.opt_flds = opt_flds;
                            control.buf_time =
                                Duration::from_millis(atoi_def(&rc.buf_time, 20) as u64);
                            ied.server.add_report_control(control);
                            rcbs.push(RcbInfo {
                                domain: ld_name.clone(),
                                name: item,
                                rpt_id,
                                data_set: format!("{ld_name}/{}${}", mln.name, ds.name),
                                buffered,
                                intg_pd_ms: intg.as_millis() as i64,
                            });
                        }
                    }

                    // GOOSE control blocks.
                    for gc in &ln.gse_controls {
                        let Some(ds) = by_name.get(&gc.dat_set) else {
                            continue;
                        };
                        let gocb_ref = format!("{ld_name}/{}$GO${}", mln.name, gc.name);
                        let go_id = if gc.app_id.is_empty() {
                            gocb_ref.clone()
                        } else {
                            gc.app_id.clone()
                        };
                        let mut mac = DEFAULT_DST_MAC;
                        let mut app_id = 0x0001u16;
                        let mut vlan = 0u16;
                        let mut prio = 4u8;
                        for g in &gses {
                            if g.ied_name == ied.ied && g.ld_inst == ld.inst && g.cb_name == gc.name
                            {
                                mac = g.mac;
                                app_id = g.app_id;
                                vlan = g.vlan_id;
                                prio = g.vlan_pri;
                            }
                        }
                        let info = GooseInfo {
                            gocb_ref: gocb_ref.clone(),
                            go_id: go_id.clone(),
                            data_set: format!("{ld_name}/{}${}", mln.name, ds.name),
                            app_id,
                            mac: format_mac(&mac),
                            vlan_id: vlan,
                            st_num: 0,
                            sq_num: 0,
                            members: ds.len(),
                        };
                        let publisher = ied.cfg.goose.as_ref().map(|transport| {
                            GoosePublisher::new(
                                PublisherConfig {
                                    gocb_ref,
                                    go_id,
                                    data_set: info.data_set.clone(),
                                    conf_rev: atoi_def(&gc.conf_rev, 1) as u32,
                                    app_id,
                                    dst_mac: mac,
                                    src_mac: ied.cfg.goose_src_mac,
                                    vlan_id: vlan,
                                    vlan_prio: prio,
                                    ..Default::default()
                                },
                                Arc::clone(transport),
                                data_set_source(Arc::clone(ds)),
                            )
                        });
                        gooses.push(Arc::new(SimGoose {
                            info: Mutex::new(info),
                            publisher,
                            data_set: Arc::clone(ds),
                            last: Mutex::new(Vec::new()),
                        }));
                    }
                }
            }
        }
    }
    (rcbs, gooses)
}

fn format_mac(mac: &[u8; 6]) -> String {
    format!(
        "{:02X}-{:02X}-{:02X}-{:02X}-{:02X}-{:02X}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    )
}

fn atoi_def(s: &str, default: i64) -> i64 {
    s.trim().parse().unwrap_or(default)
}

/// Re-exported so a UI can stamp a timestamp as the simulator does.
pub fn now() -> Timestamp {
    Timestamp::now()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_l2::LoopbackBus;

    fn testdata(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata")
            .join(name)
    }

    fn sclied(file: &str) -> Arc<SclIed> {
        let doc = Arc::new(Scl::parse_file(testdata(file)).expect("parse"));
        SclIed::new(
            SclIedConfig::new(doc)
                .with_mms_addr("127.0.0.1:0")
                .with_goose(LoopbackBus::new().port()),
        )
        .expect("build")
    }

    #[test]
    fn builds_from_the_bay_controller_icd() {
        let s = sclied("bay_controller.icd");
        assert!(!s.ied_name().is_empty());
        assert!(
            !s.model().logical_devices().is_empty(),
            "the ICD should yield logical devices"
        );
        // Every control reference resolves in the model.
        for c in s.controls() {
            assert!(
                s.model().control(&c.reference).is_some(),
                "{} should be registered",
                c.reference
            );
        }
    }

    #[test]
    fn builds_datasets_reports_and_goose_from_the_scd() {
        let s = sclied("example.scd");
        assert_eq!(s.ied_name(), "IED1");

        // The SCD declares one GSE control block with APPID 1 and a MAC.
        let gooses = s.goose_controls();
        assert_eq!(gooses.len(), 1, "one GSEControl");
        assert_eq!(gooses[0].app_id, 0x0001);
        assert_eq!(gooses[0].mac, "01-0C-CD-01-00-01");
        assert_eq!(gooses[0].vlan_id, 1);
        assert!(gooses[0].members > 0);

        // Report control blocks are instantiated from the SCL.
        for rcb in s.report_controls() {
            assert!(rcb.name.contains("$BR$") || rcb.name.contains("$RP$"));
            assert!(!rcb.rpt_id.is_empty());
            assert!(rcb
                .data_set
                .starts_with(&format!("{}SENSORS/", s.ied_name())));
        }
    }

    #[test]
    fn set_value_writes_and_touches() {
        let s = sclied("example.scd");
        let reference = format!("{}SENSORS/MMXU1.PhV.cVal.mag.f", s.ied_name());
        s.set_value(&reference, 231.5f32).expect("set");
        assert_eq!(s.model().read(&reference), Some(Value::Float32(231.5)));
        // Text is coerced too.
        s.set_value(&reference, "232.0").expect("set from text");
        assert_eq!(s.model().read(&reference), Some(Value::Float32(232.0)));
        assert!(s.set_value("NOPE/X.y", 1.0f32).is_err());
    }

    #[test]
    fn block_controls_rejects_operates() {
        let s = sclied("example.scd");
        let Some(info) = s.controls().first().cloned() else {
            return; // the SCD declares no controllable object
        };
        let co = s.model().control(&info.reference).expect("control");
        let cmd = ControlCommand::new(true).with_ctl_num(1);

        s.set_block_controls(true);
        assert!(s.controls_blocked());
        if ControlModel::from_code(info.model).is_sbo() {
            assert!(co.select("op", &cmd).is_success());
        }
        let cause = co.operate("op", &cmd);
        assert_eq!(cause, iec61850_model::AddCause::InvalidPosition);

        s.set_block_controls(false);
        if ControlModel::from_code(info.model).is_sbo() {
            assert!(co.select("op", &cmd).is_success());
        }
        assert!(co.operate("op", &cmd).is_success());
    }

    #[test]
    fn control_events_are_reported() {
        let doc = Arc::new(Scl::parse_file(testdata("example.scd")).unwrap());
        let events = Arc::new(Mutex::new(Vec::<ControlEvent>::new()));
        let e = Arc::clone(&events);
        let mut cfg = SclIedConfig::new(doc).with_mms_addr("127.0.0.1:0");
        cfg.on_control = Some(Arc::new(move |ev| e.lock().unwrap().push(ev)));
        let s = SclIed::new(cfg).unwrap();

        let Some(info) = s.controls().first().cloned() else {
            return;
        };
        let co = s.model().control(&info.reference).unwrap();
        let cmd = ControlCommand::new(true).with_ctl_num(3).with_or_cat(2);
        if ControlModel::from_code(info.model).is_sbo() {
            co.select("op", &cmd);
        }
        co.operate("op", &cmd);

        let got = events.lock().unwrap();
        assert!(!got.is_empty(), "an operate should raise an event");
        let last = got.last().unwrap();
        assert_eq!(last.reference, info.reference);
        assert_eq!(last.or_cat, 2);
        assert!(last.applied);
    }

    #[test]
    fn analog_drift_moves_measurands_only() {
        let s = sclied("example.scd");
        let mag = format!("{}SENSORS/MMXU1.PhV.cVal.mag.f", s.ied_name());
        let before = s.model().read(&mag).unwrap();
        s.drift_once();
        let after = s.model().read(&mag).unwrap();
        assert_ne!(before, after, "a measurand should drift");
    }

    #[test]
    fn fcda_references_carry_the_ied_prefix() {
        let f = Fcda {
            ld_inst: "SENSORS".into(),
            ln_class: "MMXU".into(),
            ln_inst: "1".into(),
            do_name: "A".into(),
            da_name: "cVal.mag.f".into(),
            fc: "MX".into(),
            ..Default::default()
        };
        assert_eq!(fcda_ref("IED1", &f), "IED1SENSORS/MMXU1.A.cVal.mag.f");

        let on_ln0 = Fcda {
            ld_inst: "LD0".into(),
            ln_class: "LLN0".into(),
            do_name: "Mod".into(),
            ..Default::default()
        };
        assert_eq!(fcda_ref("IED1", &on_ln0), "IED1LD0/LLN0.Mod");
    }

    #[test]
    fn mac_formatting() {
        assert_eq!(
            format_mac(&[0x01, 0x0C, 0xCD, 0x01, 0x00, 0x01]),
            "01-0C-CD-01-00-01"
        );
    }

    #[test]
    fn atoi_with_default() {
        assert_eq!(atoi_def("42", 7), 42);
        assert_eq!(atoi_def(" 8 ", 7), 8);
        assert_eq!(atoi_def("", 7), 7);
        assert_eq!(atoi_def("x", 7), 7);
    }

    #[test]
    fn normal_samples_are_finite_and_vary() {
        let s = sclied("example.scd");
        let a = s.normal();
        let b = s.normal();
        assert!(a.is_finite() && b.is_finite());
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn runs_and_serves_mms() {
        let s = sclied("example.scd");
        let cancel = CancellationToken::new();
        let runner = {
            let s = Arc::clone(&s);
            let c = cancel.clone();
            tokio::spawn(async move { s.run(c).await })
        };
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(s.is_running());
        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), runner).await;
    }
}
