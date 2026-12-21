//! IED simulators driven by SCL files, and the simulated data model the UI
//! edits.
//!
//! Ported from `studio/simulator.go`.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use iec61850_l2::{RawTransport, SharedTransport, Transport};
use iec61850_model::{AttrRef, BasicType};
use iec61850_scl::Scl;
use iec61850_security::Permission;
use iec61850_sim::{
    AuditRecord, ControlEvent, ControlInfo, GooseInfo, RcbInfo, SclIed, SclIedConfig,
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::goose_mon::open_transport;
use crate::state::Studio;
use crate::values::{plain_to_jvalue, JValue};
use crate::StudioError;

/// The bundled bay-controller example (Go's embedded `assets/`).
pub const SAMPLE_ICD: &str = include_str!("../assets/bay_controller.icd");
/// The bundled 150/20 kV substation example.
pub const SAMPLE_GI: &str = include_str!("../assets/substation_gi.scd");

/// An IED found in an SCL file (Go `SCLIEDInfo`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SclIedInfo {
    /// The IED name.
    pub name: String,
    /// Its type.
    pub r#type: String,
    /// Its manufacturer.
    pub manufacturer: String,
    /// Its configuration version.
    pub config_version: String,
    /// Its logical devices, with the IED name prefixed.
    pub lds: Vec<String>,
    /// Its IP address, from the Communication section.
    pub ip: String,
    /// The access point the address belongs to.
    pub ap: String,
}

/// A summary of an SCL file (Go `SCLInfo`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SclInfo {
    /// The path it was loaded from, or `builtin`.
    pub path: String,
    /// The file name, for display.
    pub file: String,
    /// The header identifier.
    pub header: String,
    /// The SCL version.
    pub version: String,
    /// The IEDs it describes.
    pub ieds: Vec<SclIedInfo>,
    /// How many GOOSE control blocks it configures.
    pub goose: usize,
    /// Whether it has a Substation section, so a single-line diagram can be
    /// drawn from it.
    pub substation: bool,
    /// How many Sampled Value control blocks it configures.
    pub sv: usize,
}

/// Starts a simulated IED (Go `SimConfig`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SimConfig {
    /// SCL path; empty or `builtin` selects the bundled example.
    pub path: String,
    /// Which IED to simulate; empty selects the first.
    pub ied: String,
    /// Listen address; empty means `0.0.0.0`.
    pub bind: String,
    /// Listen port; 0 means 102.
    pub port: u16,
    /// `none`, `udp` or `raw`.
    pub goose_mode: String,
    /// Which interface to publish GOOSE on.
    pub goose_iface: String,
    /// The multicast group for UDP GOOSE.
    pub udp_group: String,
    /// Drift the measured values.
    pub drift: bool,
}

/// The frontend's view of a running simulator (Go `SimInfo`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimInfo {
    /// Identifier, e.g. `S1`.
    pub id: String,
    /// The simulated IED's name.
    pub ied: String,
    /// The file it was built from.
    pub file: String,
    /// The address it listens on.
    pub addr: String,
    /// Whether it is still running.
    pub running: bool,
    /// Why it stopped, when it failed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// The clients currently associated.
    pub clients: Vec<String>,
    /// Its controllable objects.
    pub controls: Vec<ControlInfo>,
    /// Its report control blocks.
    pub rcbs: Vec<RcbInfo>,
    /// Its GOOSE publications.
    pub goose: Vec<GooseInfo>,
    /// Which GOOSE transport is in use.
    #[serde(rename = "gooseMode")]
    pub goose_mode: String,
    /// Whether controls are being refused.
    pub blocked: bool,
    /// Whether the measured values drift.
    pub drift: bool,
    /// When it started, as local time.
    pub started: String,
}

/// The peers currently associated with a simulator, shared with the
/// connection hook that maintains it.
type Clients = Arc<Mutex<BTreeSet<String>>>;

/// A running simulated IED (Go `Sim`).
pub struct Sim {
    /// Its identifier.
    pub id: String,
    cfg: SimConfig,
    file: String,
    addr: String,
    ied: Arc<SclIed>,
    transport: Option<SharedTransport>,
    cancel: CancellationToken,
    start: chrono::DateTime<chrono::Local>,
    running: AtomicBool,
    error: Mutex<String>,
    clients: Clients,
    blocked: AtomicBool,
    drift: AtomicBool,
}

impl std::fmt::Debug for Sim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sim")
            .field("id", &self.id)
            .field("addr", &self.addr)
            .field("running", &self.running.load(Ordering::Relaxed))
            .finish()
    }
}

impl Sim {
    /// The simulated IED.
    pub fn ied(&self) -> &Arc<SclIed> {
        &self.ied
    }

    /// Stops the simulator and releases its transport (Go `stop`).
    pub async fn stop(&self) {
        self.cancel.cancel();
        self.running.store(false, Ordering::Release);
        if let Some(t) = &self.transport {
            let _ = t.close().await;
        }
    }

    /// The frontend's view of this simulator (Go `info`).
    pub fn info(&self) -> SimInfo {
        SimInfo {
            id: self.id.clone(),
            ied: self.ied.ied_name().to_string(),
            file: self.file.clone(),
            addr: self.addr.clone(),
            running: self.running.load(Ordering::Acquire),
            error: self.error.lock().expect("sim lock poisoned").clone(),
            clients: self
                .clients
                .lock()
                .expect("sim lock poisoned")
                .iter()
                .cloned()
                .collect(),
            controls: self.ied.controls().to_vec(),
            rcbs: self.ied.report_controls().to_vec(),
            goose: self.ied.goose_controls(),
            goose_mode: self.cfg.goose_mode.clone(),
            blocked: self.blocked.load(Ordering::Acquire),
            drift: self.drift.load(Ordering::Acquire),
            started: self.start.format("%H:%M:%S").to_string(),
        }
    }
}

/// A node of the simulated data model tree (Go `SimNode`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimNode {
    /// The node's own name.
    pub name: String,
    /// Its full object reference.
    pub r#ref: String,
    /// The functional constraint, for data attributes.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fc: String,
    /// The attribute's basic type, or the logical node's class.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub r#type: String,
    /// The common data class, for data objects.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cdc: String,
    /// The current value, for leaf attributes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<JValue>,
    /// Child nodes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SimNode>,
}

impl SimNode {
    fn new(name: impl Into<String>, reference: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            r#ref: reference.into(),
            fc: String::new(),
            r#type: String::new(),
            cdc: String::new(),
            value: None,
            children: Vec::new(),
        }
    }
}

/// Parses an SCL file; an empty path or `builtin` selects a bundled example
/// (Go `loadSCL`).
pub fn load_scl(path: &str) -> Result<Scl, StudioError> {
    match path {
        "" | "builtin" => Ok(Scl::parse(SAMPLE_ICD)?),
        "builtin-gi" => Ok(Scl::parse(SAMPLE_GI)?),
        p => Ok(Scl::parse_file(p)?),
    }
}

fn file_label(path: &str) -> String {
    match path {
        "" | "builtin" => "bay_controller.icd (contoh bawaan)".into(),
        "builtin-gi" => "substation_gi.scd (contoh GI 150/20 kV)".into(),
        p => std::path::Path::new(p)
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.to_string()),
    }
}

impl Studio {
    /// Summarises an SCL file (Go `InspectSCL`).
    pub fn inspect_scl(&self, path: &str) -> Result<SclInfo, StudioError> {
        let doc = load_scl(path)?;
        let mut info = SclInfo {
            path: if path.is_empty() {
                "builtin".into()
            } else {
                path.to_string()
            },
            file: file_label(path),
            header: doc.header.id.clone(),
            version: doc.header.version.clone(),
            goose: doc.gse_configs().len(),
            sv: doc.smv_configs().len(),
            substation: !doc.substations.is_empty(),
            ieds: Vec::new(),
        };

        // IP addresses come from the Communication section, keyed by IED.
        let mut ips: HashMap<String, (String, String)> = HashMap::new();
        for sn in &doc.communication.sub_networks {
            for cap in &sn.connected_aps {
                if let Some(ip) = cap.address.get("IP") {
                    ips.insert(
                        cap.ied_name.clone(),
                        (ip.trim().to_string(), cap.ap_name.clone()),
                    );
                }
            }
        }
        for ied in &doc.ieds {
            let (ip, ap) = ips.get(&ied.name).cloned().unwrap_or_default();
            let mut ii = SclIedInfo {
                name: ied.name.clone(),
                r#type: ied.ty.clone(),
                manufacturer: ied.manufacturer.clone(),
                config_version: ied.config_version.clone(),
                ip,
                ap,
                lds: Vec::new(),
            };
            for apt in &ied.access_points {
                if let Some(server) = &apt.server {
                    for ld in &server.ldevices {
                        ii.lds.push(format!("{}{}", ied.name, ld.inst));
                    }
                }
            }
            info.ieds.push(ii);
        }
        Ok(info)
    }

    /// Builds and starts a simulated IED (Go `StartSimulator`).
    pub async fn start_simulator(
        self: &Arc<Self>,
        mut cfg: SimConfig,
    ) -> Result<SimInfo, StudioError> {
        let doc =
            Arc::new(load_scl(&cfg.path).map_err(|e| StudioError::Message(format!("SCL: {e}")))?);
        if cfg.port == 0 {
            cfg.port = 102;
        }
        if cfg.bind.is_empty() {
            cfg.bind = "0.0.0.0".into();
        }
        let addr = format!("{}:{}", cfg.bind, cfg.port);
        // Fail fast while the port is taken, as binding later would only log.
        match tokio::net::TcpListener::bind(&addr).await {
            Ok(l) => drop(l),
            Err(e) => {
                return Err(StudioError::Message(format!(
                    "port {addr} tidak bisa dipakai: {e}"
                )))
            }
        }

        let transport: Option<SharedTransport> = match cfg.goose_mode.as_str() {
            "udp" => {
                let group = if cfg.udp_group.is_empty() {
                    "239.192.0.1:8102"
                } else {
                    &cfg.udp_group
                };
                Some(
                    open_transport("udp", &cfg.goose_iface, group, &[])
                        .await
                        .map_err(|e| StudioError::Message(format!("GOOSE UDP: {e}")))?,
                )
            }
            "raw" => Some(Arc::new(
                RawTransport::open(&cfg.goose_iface, &[iec61850_goose::ETHER_TYPE]).map_err(
                    |e| StudioError::Message(format!("GOOSE raw ({}): {e}", cfg.goose_iface)),
                )?,
            ) as SharedTransport),
            _ => None,
        };

        // A real NIC's own address goes into the frames it publishes.
        let src_mac = if cfg.goose_mode == "raw" {
            crate::host::mac_of(&cfg.goose_iface).unwrap_or([0; 6])
        } else {
            [0; 6]
        };

        let id = self.next_id("S");
        let mut sim_cfg = SclIedConfig::new(doc)
            .with_ied(cfg.ied.clone())
            .with_mms_addr(addr.clone());
        sim_cfg.goose_src_mac = src_mac;
        if let Some(t) = &transport {
            sim_cfg.goose = Some(Arc::clone(t));
        }
        {
            let (app, sid) = (Arc::clone(self), id.clone());
            sim_cfg.log = Some(Arc::new(move |line: &str| {
                app.log("info", &sid, line);
            }));
        }
        {
            let (app, sid) = (Arc::clone(self), id.clone());
            sim_cfg.on_control = Some(Arc::new(move |ev: ControlEvent| {
                if ev.applied {
                    app.log(
                        "ok",
                        &sid,
                        format!(
                            "Kontrol diterima {} ctlVal={} orCat={} test={}",
                            ev.reference, ev.ctl_val, ev.or_cat, ev.test
                        ),
                    );
                } else {
                    app.log(
                        "warn",
                        &sid,
                        format!(
                            "Kontrol ditolak {} ctlVal={}: {}",
                            ev.reference, ev.ctl_val, ev.error
                        ),
                    );
                }
                app.emit("sim-changed", serde_json::Value::String(sid.clone()));
            }));
        }
        {
            let (app, sid) = (Arc::clone(self), id.clone());
            sim_cfg.on_audit = Some(Arc::new(move |e: AuditRecord| {
                // Only the accesses an operator cares about.
                let interesting = e.permission == Permission::Control.as_str()
                    || e.permission == Permission::Write.as_str()
                    || !e.allowed;
                if !interesting {
                    return;
                }
                let level = if e.allowed { "rx" } else { "warn" };
                app.log(
                    level,
                    &sid,
                    format!(
                        "{} {} {} {}",
                        e.remote_addr, e.permission, e.object_ref, e.detail
                    ),
                );
            }));
        }

        // The connection hook and the simulator share one client set.
        let clients: Clients = Arc::new(Mutex::new(BTreeSet::new()));
        {
            let (app, sid, shared) = (Arc::clone(self), id.clone(), Arc::clone(&clients));
            sim_cfg.on_conn = Some(Arc::new(move |remote: &str, connected: bool| {
                {
                    let mut set = shared.lock().expect("clients lock poisoned");
                    if connected {
                        set.insert(remote.to_string());
                    } else {
                        set.remove(remote);
                    }
                }
                app.log(
                    "info",
                    &sid,
                    format!(
                        "Klien {remote} {}",
                        if connected { "terhubung" } else { "terputus" }
                    ),
                );
                app.emit_simulators();
            }));
        }

        let ied = match SclIed::new(sim_cfg) {
            Ok(ied) => ied,
            Err(e) => {
                // The transport belonged to this simulator alone.
                if let Some(t) = &transport {
                    let _ = t.close().await;
                }
                return Err(e.into());
            }
        };

        let sim = Arc::new(Sim {
            id: id.clone(),
            file: file_label(&cfg.path),
            addr: addr.clone(),
            cancel: CancellationToken::new(),
            start: chrono::Local::now(),
            running: AtomicBool::new(true),
            error: Mutex::new(String::new()),
            clients,
            blocked: AtomicBool::new(false),
            drift: AtomicBool::new(cfg.drift),
            transport,
            ied,
            cfg: cfg.clone(),
        });

        sim.ied.set_analog_drift(cfg.drift);
        {
            let (app, s, sid) = (Arc::clone(self), Arc::clone(&sim), id.clone());
            let cancel = sim.cancel.clone();
            tokio::spawn(async move {
                let result = s.ied.run(cancel).await;
                s.running.store(false, Ordering::Release);
                if let Err(e) = result {
                    *s.error.lock().expect("sim lock poisoned") = e.to_string();
                    app.log("error", &sid, format!("Simulator berhenti: {e}"));
                }
                app.emit_simulators();
            });
        }

        self.add_sim(Arc::clone(&sim));
        let goose = if cfg.goose_mode.is_empty() {
            "none"
        } else {
            &cfg.goose_mode
        };
        self.log(
            "ok",
            &id,
            format!(
                "Simulator {} berjalan di {addr} (GOOSE: {goose})",
                sim.ied.ied_name()
            ),
        );
        self.emit_simulators();
        Ok(sim.info())
    }

    pub(crate) fn emit_simulators(&self) {
        let list = self.list_simulators();
        self.emit(
            "simulators",
            serde_json::to_value(&list).unwrap_or_default(),
        );
    }

    /// Stops and removes a simulator (Go `StopSimulator`).
    pub async fn stop_simulator(&self, id: &str) -> Result<(), StudioError> {
        let sim = self.sim(id)?;
        sim.stop().await;
        self.remove_sim(id);
        self.log("info", id, "Simulator dihentikan");
        self.emit_simulators();
        Ok(())
    }

    /// The running simulators (Go `ListSimulators`).
    pub fn list_simulators(&self) -> Vec<SimInfo> {
        self.sims().iter().map(|s| s.info()).collect()
    }

    /// Toggles control blocking and analog drift (Go `SimSetOptions`).
    pub fn sim_set_options(
        &self,
        id: &str,
        block_controls: bool,
        drift: bool,
    ) -> Result<(), StudioError> {
        let sim = self.sim(id)?;
        sim.ied.set_block_controls(block_controls);
        sim.ied.set_analog_drift(drift);
        sim.blocked.store(block_controls, Ordering::Release);
        sim.drift.store(drift, Ordering::Release);
        self.log(
            "info",
            id,
            format!("Opsi simulator: blokir kontrol={block_controls}, drift analog={drift}"),
        );
        Ok(())
    }

    /// The simulated data model, with current values (Go `SimModel`).
    pub fn sim_model(&self, id: &str) -> Result<Vec<SimNode>, StudioError> {
        let sim = self.sim(id)?;
        let mut out = Vec::new();
        for ld in sim.ied.model().logical_devices() {
            let mut ldn = SimNode::new(&ld.name, &ld.name);
            for ln in &ld.logical_nodes {
                let mut lnn = SimNode::new(&ln.name, format!("{}/{}", ld.name, ln.name));
                lnn.r#type = ln.class.clone();
                for obj in &ln.data_objects {
                    let mut don = SimNode::new(&obj.name, format!("{}.{}", lnn.r#ref, obj.name));
                    don.cdc = obj.cdc.clone();
                    for attr in &obj.attributes {
                        don.children.push(sim_attr_node(attr, &don.r#ref));
                    }
                    lnn.children.push(don);
                }
                ldn.children.push(lnn);
            }
            out.push(ldn);
        }
        Ok(out)
    }

    /// Every leaf's reference and value, for refreshing (Go `SimValues`).
    pub fn sim_values(&self, id: &str) -> Result<HashMap<String, JValue>, StudioError> {
        let nodes = self.sim_model(id)?;
        let mut out = HashMap::new();
        fn walk(n: &SimNode, out: &mut HashMap<String, JValue>) {
            if let Some(v) = &n.value {
                out.insert(n.r#ref.clone(), v.clone());
            }
            for c in &n.children {
                walk(c, out);
            }
        }
        for n in &nodes {
            walk(n, &mut out);
        }
        Ok(out)
    }

    /// Sets a leaf value in the simulated model, as the process would
    /// (Go `SimSetValue`).
    pub fn sim_set_value(&self, id: &str, reference: &str, value: &str) -> Result<(), StudioError> {
        let sim = self.sim(id)?;
        match sim.ied.set_value(reference, value) {
            Err(e) => {
                self.log("error", id, format!("Set {reference} = {value} gagal: {e}"));
                Err(e.into())
            }
            Ok(()) => {
                self.log("ok", id, format!("Set {reference} = {value}"));
                Ok(())
            }
        }
    }
}

/// Converts a data attribute and its children into tree nodes
/// (Go `simAttrNode`).
fn sim_attr_node(attr: &AttrRef, parent: &str) -> SimNode {
    let mut n = SimNode::new(&attr.name, format!("{parent}.{}", attr.name));
    n.fc = attr
        .fc
        .as_ref()
        .map(|fc| fc.as_str().to_string())
        .unwrap_or_default();
    n.r#type = attr.ty.as_str().to_string();
    if attr.ty == BasicType::Struct {
        for c in &attr.children {
            n.children.push(sim_attr_node(c, &n.r#ref));
        }
        return n;
    }
    let value = attr.get();
    let mut v = plain_to_jvalue(&value);
    // A Dbpos is stored as a coded-enum integer; name the state.
    if attr.ty == BasicType::CodedEnum && attr.name == "stVal" {
        if let Some(i) = value.as_i64() {
            v.hint = ["intermediate", "off", "on", "bad-state"][(i & 3) as usize].to_string();
        }
    }
    n.value = Some(v);
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ConnConfig;

    use std::time::Duration;

    /// How long a simulator's listener needs before a client can connect.
    const START_GRACE: Duration = Duration::from_millis(120);

    fn testdata(name: &str) -> String {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn the_bundled_examples_parse() {
        for path in ["", "builtin", "builtin-gi"] {
            let doc = load_scl(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
            assert!(!doc.ieds.is_empty(), "{path:?} describes an IED");
        }
        assert!(load_scl("/nope/missing.scd").is_err());
    }

    #[test]
    fn scl_files_are_summarised() {
        let app = Studio::headless();

        let info = app.inspect_scl("builtin").expect("inspect builtin");
        assert_eq!(info.path, "builtin");
        assert!(info.file.contains("bay_controller"));
        assert!(!info.ieds.is_empty());
        assert!(!info.ieds[0].lds.is_empty());

        let info = app.inspect_scl("builtin-gi").expect("inspect builtin-gi");
        assert!(
            info.substation,
            "the substation example carries a Substation section"
        );

        let info = app.inspect_scl(&testdata("example.scd")).expect("inspect");
        assert_eq!(info.file, "example.scd");
        assert_eq!(info.header, "ExampleSubstation");
        assert_eq!(info.ieds.len(), 1);
        assert_eq!(info.ieds[0].name, "IED1");
        assert_eq!(
            info.ieds[0].ip, "192.168.1.10",
            "the IP comes from the Communication section"
        );
        assert_eq!(info.ieds[0].ap, "AP1");
        assert_eq!(info.goose, 1);
        assert_eq!(info.sv, 1);

        assert!(app.inspect_scl("/nope/missing.scd").is_err());
    }

    #[tokio::test]
    async fn start_browse_edit_and_stop_a_simulator() {
        let app = Studio::headless();
        let info = app
            .start_simulator(SimConfig {
                path: "builtin".into(),
                bind: "127.0.0.1".into(),
                port: 0, // 0 becomes 102, which is privileged, so pick a port
                ..Default::default()
            })
            .await;
        // Port 102 needs privileges in most environments; fall back to a high
        // port, which is what the UI's default would do on a developer machine.
        let info = match info {
            Ok(i) => i,
            Err(_) => app
                .start_simulator(SimConfig {
                    path: "builtin".into(),
                    bind: "127.0.0.1".into(),
                    port: 10502,
                    drift: true,
                    ..Default::default()
                })
                .await
                .expect("start on a high port"),
        };
        assert_eq!(info.id, "S1");
        assert!(info.running);
        assert!(!info.ied.is_empty());
        assert_eq!(app.list_simulators().len(), 1);

        // The model tree carries values at its leaves.
        let model = app.sim_model("S1").expect("model");
        assert!(!model.is_empty(), "the simulator has logical devices");
        let values = app.sim_values("S1").expect("values");
        assert!(!values.is_empty(), "leaves carry values");
        let (reference, _) = values
            .iter()
            .find(|(r, v)| r.ends_with("mag.f") && v.kind == "float")
            .map(|(r, v)| (r.clone(), v.clone()))
            .expect("a measured float");

        app.sim_set_value("S1", &reference, "123.5").expect("set");
        let values = app.sim_values("S1").expect("values");
        assert_eq!(values[&reference].text, "123.5");
        assert!(app.sim_set_value("S1", "NOPE/X.y", "1").is_err());

        // Options are applied to the running simulator.
        app.sim_set_options("S1", true, false).expect("options");
        let info = app.list_simulators().remove(0);
        assert!(info.blocked && !info.drift);

        app.stop_simulator("S1").await.expect("stop");
        assert!(app.list_simulators().is_empty());
        assert!(app.sim("S1").is_err());
        assert!(app.stop_simulator("S1").await.is_err());
    }

    #[tokio::test]
    async fn a_taken_port_is_reported_rather_than_logged() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = Studio::headless();
        let err = app
            .start_simulator(SimConfig {
                path: "builtin".into(),
                bind: "127.0.0.1".into(),
                port,
                ..Default::default()
            })
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("tidak bisa dipakai"), "{err}");
        assert!(app.list_simulators().is_empty());
    }

    #[tokio::test]
    async fn a_client_can_browse_a_running_simulator() {
        let app = Studio::headless();
        let info = app
            .start_simulator(SimConfig {
                path: "builtin".into(),
                bind: "127.0.0.1".into(),
                port: 10503,
                ..Default::default()
            })
            .await
            .expect("start");
        tokio::time::sleep(START_GRACE).await;

        // One counter serves both prefixes, so the simulator took S1 and this
        // association is C2.
        let conn = app
            .connect(ConnConfig {
                host: "127.0.0.1".into(),
                port: 10503,
                timeout_ms: 3000,
                ..Default::default()
            })
            .await
            .expect("connect to the simulator");
        let model = app.discover(&conn.id).await.expect("discover");
        assert!(!model.domains.is_empty());
        assert!(model.total > 0);

        // The simulator sees the client.
        let sims = app.list_simulators();
        assert_eq!(sims[0].id, info.id);
        assert!(
            !sims[0].clients.is_empty(),
            "the association shows in the simulator"
        );

        app.disconnect(&conn.id).await.expect("disconnect");
        app.stop_simulator("S1").await.expect("stop");
    }
}
