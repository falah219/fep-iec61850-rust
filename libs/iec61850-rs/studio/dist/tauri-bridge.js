'use strict';
/* Bridges the Wails-style backend calls the UI makes onto Tauri's IPC.
 *
 * app.js and hmi.js call `window.go.main.App.Method(a, b, ...)` and subscribe
 * with `window.runtime.EventsOn(name, fn)`. Tauri instead has one `invoke`
 * that takes a command name and an object of named arguments, and a `listen`
 * that delivers an event object. This file provides the two globals the UI
 * expects, so the 2000 lines of working UI stay untouched: it maps each method
 * to its Rust command and names the positional arguments.
 *
 * The names below are the argument names of the commands in
 * `src-tauri/src/commands.rs`, in order. Tauri converts these camelCase keys
 * to the snake_case parameters on the Rust side.
 */

(() => {
  /** Method name → Rust command, and the names of its positional arguments. */
  const METHODS = {
    // Log
    GetLogs: ['get_logs'],
    ClearLogs: ['clear_logs'],
    ExportLogs: ['export_logs'],
    // Files, dialogs and host
    OpenSCLDialog: ['open_scl_dialog'],
    SaveTextFile: ['save_text_file', 'defaultName', 'content'],
    OpenTextFile: ['open_text_file', 'title'],
    ListInterfaces: ['list_interfaces'],
    LoadProfiles: ['load_profiles'],
    SaveProfiles: ['save_profiles', 'p'],
    // Associations
    Connect: ['connect', 'cfg'],
    Disconnect: ['disconnect', 'id'],
    ListConnections: ['list_connections'],
    Discover: ['discover', 'id'],
    DataSetDirectory: ['data_set_directory', 'id', 'domain', 'item'],
    // Read and write
    Read: ['read', 'id', 'domain', 'item'],
    ReadMany: ['read_many', 'id', 'refs', 'logIt'],
    ReadDetail: ['read_detail', 'id', 'domain', 'item'],
    Write: ['write', 'id', 'domain', 'item', 'kind', 'value'],
    // Reporting
    ReadRCB: ['read_rcb', 'id', 'domain', 'rcb'],
    SetReport: ['set_report', 'id', 'domain', 'rcb', 'enable'],
    GeneralInterrogation: ['general_interrogation', 'id', 'domain', 'rcb'],
    WriteRCB: ['write_rcb', 'id', 'domain', 'rcb', 'attr', 'kind', 'value'],
    // Control
    Control: ['control', 'req'],
    // Simulators
    InspectSCL: ['inspect_scl', 'path'],
    StartSimulator: ['start_simulator', 'cfg'],
    StopSimulator: ['stop_simulator', 'id'],
    ListSimulators: ['list_simulators'],
    SimSetOptions: ['sim_set_options', 'id', 'blockControls', 'drift'],
    SimModel: ['sim_model', 'id'],
    SimValues: ['sim_values', 'id'],
    SimSetValue: ['sim_set_value', 'id', 'reference', 'value'],
    // GOOSE
    StartGooseMonitor: ['start_goose_monitor', 'mode', 'iface', 'group'],
    StopGooseMonitor: ['stop_goose_monitor'],
    ClearGooseStreams: ['clear_goose_streams'],
    GooseStreams: ['goose_streams'],
    StartGoosePublisher: ['start_goose_publisher', 'cfg'],
    UpdateGoosePublisher: ['update_goose_publisher', 'entries'],
    GoosePublisherState: ['goose_publisher_state'],
    StopGoosePublisher: ['stop_goose_publisher'],
    // Single-line diagram
    SLDFromSCL: ['sld_from_scl', 'path'],
    SLDAuto: ['sld_auto', 'id'],
    SLDRead: ['sld_read', 'id', 'probes'],
    // Test plans
    RunTest: ['run_test', 'id', 'plan'],
    StopTest: ['stop_test'],
    ExportTestReport: ['export_test_report', 'rep', 'format'],
  };

  /** Builds the argument object for one call. */
  function args(names, values) {
    const out = {};
    names.forEach((name, i) => {
      // An argument the UI left out is sent as null, which deserialises to a
      // default on the Rust side for every optional field.
      out[name] = values[i] === undefined ? null : values[i];
    });
    return out;
  }

  /** The error the UI shows is the message the backend produced. */
  function toError(e) {
    if (e instanceof Error) return e;
    return new Error(typeof e === 'string' ? e : JSON.stringify(e));
  }

  function build(invoke) {
    const App = {};
    for (const [method, spec] of Object.entries(METHODS)) {
      const [command, ...names] = spec;
      App[method] = async (...values) => {
        try {
          return await invoke(command, args(names, values));
        } catch (e) {
          throw toError(e);
        }
      };
    }
    return App;
  }

  function install() {
    const tauri = window.__TAURI__;
    if (!tauri) {
      document.body.innerHTML =
        '<p style="font:14px system-ui;padding:32px;color:#b42318">' +
        'Tauri IPC tidak tersedia. Jalankan aplikasi lewat <code>cargo tauri dev</code> ' +
        'atau buka bundel IEC 61850 Studio, bukan file HTML langsung.</p>';
      return;
    }
    const invoke = tauri.core.invoke;
    window.go = { main: { App: build(invoke) } };
    window.runtime = {
      // The UI ignores the unlisten handle, and the listeners live as long as
      // the window does.
      EventsOn: (name, fn) => {
        tauri.event.listen(name, (event) => fn(event.payload));
      },
      EventsOff: (name) => {
        // Tauri unsubscribes through the handle returned by listen, which the
        // UI never keeps; nothing to do.
        void name;
      },
    };
  }

  install();
})();
