//! The command surface the frontend calls.
//!
//! Each command is a thin wrapper over `iec61850-studio-core`, so the
//! behaviour stays testable without a window. The frontend's bridge
//! (`dist/tauri-bridge.js`) maps the Wails-style `App.Method(a, b)` calls to
//! these names and their arguments, which is why the signatures match the Go
//! methods one for one.

use std::sync::Arc;

use iec61850_studio_core::client::{
    ConnConfig, ConnInfo, ControlReq, ControlResult, DetailResult, ItemRef, ReadResult, ServerModel,
};
use iec61850_studio_core::goose_mon::{GooseEntry, GoosePubConfig, GooseStream};
use iec61850_studio_core::host::NetInterface;
use iec61850_studio_core::simulator::{SclInfo, SimConfig, SimInfo, SimNode};
use iec61850_studio_core::sld::{SldDiagram, SldProbe, SldState};
use iec61850_studio_core::testrunner::{TestPlan, TestReport};
use iec61850_studio_core::{JValue, LogEntry, Studio, StudioError};
use std::collections::HashMap;
use tauri::State;

/// The backend, shared by every command.
type App<'a> = State<'a, Arc<Studio>>;

type Result<T> = core::result::Result<T, StudioError>;

// --- Log ---

/// The event log (Go `GetLogs`).
#[tauri::command]
pub fn get_logs(app: App<'_>) -> Vec<LogEntry> {
    app.logs()
}

/// Empties the event log (Go `ClearLogs`).
#[tauri::command]
pub fn clear_logs(app: App<'_>) {
    app.clear_logs();
}

/// Writes the event log as CSV (Go `ExportLogs`).
#[tauri::command]
pub async fn export_logs(app: App<'_>) -> Result<String> {
    app.export_logs()
}

// --- Files, dialogs and host ---

/// Picks an SCL file (Go `OpenSCLDialog`).
#[tauri::command]
pub async fn open_scl_dialog(app: App<'_>) -> Result<String> {
    Ok(app.open_scl_dialog())
}

/// Saves text to a chosen file (Go `SaveTextFile`).
#[tauri::command]
pub async fn save_text_file(app: App<'_>, default_name: String, content: String) -> Result<String> {
    app.save_text_file(&default_name, &content)
}

/// Reads a chosen file (Go `OpenTextFile`).
#[tauri::command]
pub async fn open_text_file(app: App<'_>, title: String) -> Result<String> {
    app.open_text_file(&title)
}

/// The host's network interfaces (Go `ListInterfaces`).
#[tauri::command]
pub fn list_interfaces(app: App<'_>) -> Vec<NetInterface> {
    app.list_interfaces()
}

/// The saved connection profiles (Go `LoadProfiles`).
#[tauri::command]
pub fn load_profiles(app: App<'_>) -> Vec<ConnConfig> {
    app.load_profiles()
}

/// Saves the connection profiles (Go `SaveProfiles`).
#[tauri::command]
pub fn save_profiles(app: App<'_>, p: Vec<ConnConfig>) -> Result<()> {
    app.save_profiles(&p)
}

// --- Associations ---

/// Opens an MMS association (Go `Connect`).
#[tauri::command]
pub async fn connect(app: App<'_>, cfg: ConnConfig) -> Result<ConnInfo> {
    app.inner().connect(cfg).await
}

/// Releases an association (Go `Disconnect`).
#[tauri::command]
pub async fn disconnect(app: App<'_>, id: String) -> Result<()> {
    app.disconnect(&id).await
}

/// All open associations (Go `ListConnections`).
#[tauri::command]
pub fn list_connections(app: App<'_>) -> Vec<ConnInfo> {
    app.list_connections()
}

/// Browses a device's model (Go `Discover`).
#[tauri::command]
pub async fn discover(app: App<'_>, id: String) -> Result<ServerModel> {
    app.discover(&id).await
}

/// The member references of a dataset (Go `DataSetDirectory`).
#[tauri::command]
pub async fn data_set_directory(
    app: App<'_>,
    id: String,
    domain: String,
    item: String,
) -> Result<Vec<String>> {
    app.data_set_directory(&id, &domain, &item).await
}

// --- Read and write ---

/// Reads one variable (Go `Read`).
#[tauri::command]
pub async fn read(app: App<'_>, id: String, domain: String, item: String) -> Result<ReadResult> {
    app.read(&id, &domain, &item).await
}

/// Reads several variables in one request (Go `ReadMany`).
#[tauri::command]
pub async fn read_many(
    app: App<'_>,
    id: String,
    refs: Vec<ItemRef>,
    log_it: bool,
) -> Result<Vec<ReadResult>> {
    app.read_many(&id, refs, log_it).await
}

/// Reads a variable with its type description (Go `ReadDetail`).
#[tauri::command]
pub async fn read_detail(
    app: App<'_>,
    id: String,
    domain: String,
    item: String,
) -> Result<DetailResult> {
    app.read_detail(&id, &domain, &item).await
}

/// Writes a value (Go `Write`).
#[tauri::command]
pub async fn write(
    app: App<'_>,
    id: String,
    domain: String,
    item: String,
    kind: String,
    value: String,
) -> Result<()> {
    app.write(&id, &domain, &item, &kind, &value).await
}

// --- Reporting ---

/// Reads every attribute of a report control block (Go `ReadRCB`).
#[tauri::command]
pub async fn read_rcb(
    app: App<'_>,
    id: String,
    domain: String,
    rcb: String,
) -> Result<HashMap<String, JValue>> {
    app.read_rcb(&id, &domain, &rcb).await
}

/// Enables or disables a report control block (Go `SetReport`).
#[tauri::command]
pub async fn set_report(
    app: App<'_>,
    id: String,
    domain: String,
    rcb: String,
    enable: bool,
) -> Result<()> {
    app.set_report(&id, &domain, &rcb, enable).await
}

/// Triggers a general interrogation (Go `GeneralInterrogation`).
#[tauri::command]
pub async fn general_interrogation(
    app: App<'_>,
    id: String,
    domain: String,
    rcb: String,
) -> Result<()> {
    app.general_interrogation(&id, &domain, &rcb).await
}

/// Writes a report control block attribute (Go `WriteRCB`).
#[tauri::command]
pub async fn write_rcb(
    app: App<'_>,
    id: String,
    domain: String,
    rcb: String,
    attr: String,
    kind: String,
    value: String,
) -> Result<()> {
    app.write_rcb(&id, &domain, &rcb, &attr, &kind, &value)
        .await
}

// --- Control ---

/// Runs a control service sequence (Go `Control`).
#[tauri::command]
pub async fn control(app: App<'_>, req: ControlReq) -> Result<ControlResult> {
    app.control(req).await
}

// --- Simulators ---

/// Summarises an SCL file (Go `InspectSCL`).
#[tauri::command]
pub fn inspect_scl(app: App<'_>, path: String) -> Result<SclInfo> {
    app.inspect_scl(&path)
}

/// Starts a simulated IED (Go `StartSimulator`).
#[tauri::command]
pub async fn start_simulator(app: App<'_>, cfg: SimConfig) -> Result<SimInfo> {
    app.inner().start_simulator(cfg).await
}

/// Stops a simulator (Go `StopSimulator`).
#[tauri::command]
pub async fn stop_simulator(app: App<'_>, id: String) -> Result<()> {
    app.stop_simulator(&id).await
}

/// The running simulators (Go `ListSimulators`).
#[tauri::command]
pub fn list_simulators(app: App<'_>) -> Vec<SimInfo> {
    app.list_simulators()
}

/// Toggles control blocking and analog drift (Go `SimSetOptions`).
#[tauri::command]
pub fn sim_set_options(app: App<'_>, id: String, block_controls: bool, drift: bool) -> Result<()> {
    app.sim_set_options(&id, block_controls, drift)
}

/// The simulated data model (Go `SimModel`).
#[tauri::command]
pub fn sim_model(app: App<'_>, id: String) -> Result<Vec<SimNode>> {
    app.sim_model(&id)
}

/// Every leaf's current value (Go `SimValues`).
#[tauri::command]
pub fn sim_values(app: App<'_>, id: String) -> Result<HashMap<String, JValue>> {
    app.sim_values(&id)
}

/// Sets a value in the simulated model (Go `SimSetValue`).
#[tauri::command]
pub fn sim_set_value(app: App<'_>, id: String, reference: String, value: String) -> Result<()> {
    app.sim_set_value(&id, &reference, &value)
}

// --- GOOSE ---

/// Starts capturing GOOSE (Go `StartGooseMonitor`).
#[tauri::command]
pub async fn start_goose_monitor(
    app: App<'_>,
    mode: String,
    iface: String,
    group: String,
) -> Result<()> {
    app.inner().start_goose_monitor(&mode, &iface, &group).await
}

/// Stops capturing (Go `StopGooseMonitor`).
#[tauri::command]
pub fn stop_goose_monitor(app: App<'_>) {
    app.stop_goose_monitor();
}

/// Resets the capture statistics (Go `ClearGooseStreams`).
#[tauri::command]
pub fn clear_goose_streams(app: App<'_>) {
    app.clear_goose_streams();
}

/// The captured streams (Go `GooseStreams`).
#[tauri::command]
pub fn goose_streams(app: App<'_>) -> Vec<GooseStream> {
    app.goose_streams()
}

/// Starts publishing GOOSE (Go `StartGoosePublisher`).
#[tauri::command]
pub async fn start_goose_publisher(app: App<'_>, cfg: GoosePubConfig) -> Result<()> {
    app.inner().start_goose_publisher(cfg).await
}

/// Changes the published values and triggers a state change
/// (Go `UpdateGoosePublisher`).
#[tauri::command]
pub fn update_goose_publisher(app: App<'_>, entries: Vec<GooseEntry>) -> Result<()> {
    app.update_goose_publisher(entries)
}

/// The publisher's state and sequence numbers
/// (Go `GoosePublisherState`).
#[tauri::command]
pub fn goose_publisher_state(app: App<'_>) -> Vec<i64> {
    app.goose_publisher_state()
}

/// Stops publishing (Go `StopGoosePublisher`).
#[tauri::command]
pub fn stop_goose_publisher(app: App<'_>) {
    app.stop_goose_publisher();
}

// --- Single-line diagram ---

/// Builds a diagram from an SCL file (Go `SLDFromSCL`).
#[tauri::command]
pub fn sld_from_scl(app: App<'_>, path: String) -> Result<SldDiagram> {
    app.sld_from_scl(&path)
}

/// Builds a diagram from a connected device (Go `SLDAuto`).
#[tauri::command]
pub async fn sld_auto(app: App<'_>, id: String) -> Result<SldDiagram> {
    app.sld_auto(&id).await
}

/// Reads the live state of a diagram's probes (Go `SLDRead`).
#[tauri::command]
pub async fn sld_read(app: App<'_>, id: String, probes: Vec<SldProbe>) -> Result<Vec<SldState>> {
    app.sld_read(&id, probes).await
}

// --- Test plans ---

/// Runs a test plan (Go `RunTest`).
#[tauri::command]
pub async fn run_test(app: App<'_>, id: String, plan: TestPlan) -> Result<TestReport> {
    app.inner().run_test(&id, plan).await
}

/// Aborts the running test plan (Go `StopTest`).
#[tauri::command]
pub fn stop_test(app: App<'_>) {
    app.stop_test();
}

/// Writes a test report as HTML or JSON (Go `ExportTestReport`).
#[tauri::command]
pub async fn export_test_report(app: App<'_>, rep: TestReport, format: String) -> Result<String> {
    app.export_test_report(&rep, &format)
}
