//! Application state shared by every command: open associations, running
//! simulators, the event log, and the GOOSE monitor and publisher.
//!
//! Ported from `studio/app.go`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::client::Conn;
use crate::goose_mon::{GooseMonitor, GoosePublisher};
use crate::simulator::Sim;

/// Receives events for the frontend.
///
/// Go called `runtime.EventsEmit(ctx, name, data)` directly, which tied the
/// whole backend to Wails. The shell implements this trait instead, so the
/// logic here runs headless in tests.
pub trait EventSink: Send + Sync {
    /// Emits an event with a JSON payload.
    fn emit(&self, name: &str, payload: serde_json::Value);
}

/// An event sink that discards everything, for tests and headless use.
pub struct NullSink;

impl EventSink for NullSink {
    fn emit(&self, _name: &str, _payload: serde_json::Value) {}
}

/// An event sink that records what was emitted, for tests.
#[derive(Default)]
pub struct RecordingSink {
    events: Mutex<Vec<(String, serde_json::Value)>>,
}

impl RecordingSink {
    /// The events emitted so far.
    pub fn events(&self) -> Vec<(String, serde_json::Value)> {
        self.events.lock().expect("sink lock poisoned").clone()
    }

    /// The names of the events emitted so far.
    pub fn names(&self) -> Vec<String> {
        self.events().into_iter().map(|(n, _)| n).collect()
    }
}

impl EventSink for RecordingSink {
    fn emit(&self, name: &str, payload: serde_json::Value) {
        self.events
            .lock()
            .expect("sink lock poisoned")
            .push((name.to_string(), payload));
    }
}

/// Opens and saves files through the host's native dialogs.
///
/// The Go version needed a hand-written Objective-C open panel on macOS plus a
/// Wails path for every other platform; Tauri's dialog plugin covers both, so
/// the shell implements this in a few lines.
pub trait FileDialogs: Send + Sync {
    /// Asks for a file to open, returning its path, or `None` if cancelled.
    /// `extensions` are without the leading dot.
    fn open_file(&self, title: &str, extensions: &[&str]) -> Option<String>;
    /// Asks where to save a file, returning its path, or `None` if cancelled.
    fn save_file(&self, title: &str, default_name: &str) -> Option<String>;
}

/// Dialogs that always cancel, for tests and headless use.
pub struct NoDialogs;

impl FileDialogs for NoDialogs {
    fn open_file(&self, _title: &str, _extensions: &[&str]) -> Option<String> {
        None
    }
    fn save_file(&self, _title: &str, _default_name: &str) -> Option<String> {
        None
    }
}

/// One line of the application event log (Go `LogEntry`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// When it happened, in local time.
    pub time: String,
    /// `info`, `ok`, `warn`, `error`, `tx` or `rx`.
    pub level: String,
    /// `app`, a connection id, a simulator id, `goose` or `test`.
    pub source: String,
    /// The message.
    pub msg: String,
}

/// How many log lines are kept (Go `maxLog`).
pub const MAX_LOG: usize = 5000;

/// The whole backend state (Go `App`).
pub struct Studio {
    /// Receives events for the frontend.
    pub events: Arc<dyn EventSink>,
    /// Opens and saves files.
    pub dialogs: Arc<dyn FileDialogs>,
    conns: Mutex<BTreeMap<String, Arc<Conn>>>,
    sims: Mutex<BTreeMap<String, Arc<Sim>>>,
    seq: AtomicU64,
    logs: Mutex<Vec<LogEntry>>,
    pub(crate) gmon: Mutex<Option<Arc<GooseMonitor>>>,
    pub(crate) gpub: Mutex<Option<Arc<GoosePublisher>>>,
    pub(crate) test_cancel: Mutex<Option<tokio_util::sync::CancellationToken>>,
}

impl std::fmt::Debug for Studio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Studio")
            .field("connections", &self.conn_ids().len())
            .field("simulators", &self.sim_ids().len())
            .finish()
    }
}

impl Studio {
    /// Creates the backend (Go `NewApp`).
    pub fn new(events: Arc<dyn EventSink>, dialogs: Arc<dyn FileDialogs>) -> Arc<Self> {
        let app = Arc::new(Self {
            events,
            dialogs,
            conns: Mutex::new(BTreeMap::new()),
            sims: Mutex::new(BTreeMap::new()),
            seq: AtomicU64::new(0),
            logs: Mutex::new(Vec::new()),
            gmon: Mutex::new(None),
            gpub: Mutex::new(None),
            test_cancel: Mutex::new(None),
        });
        app.log("info", "app", "IEC 61850 Studio siap");
        app
    }

    /// Creates a headless backend, for tests.
    pub fn headless() -> Arc<Self> {
        Self::new(Arc::new(NullSink), Arc::new(NoDialogs))
    }

    /// Releases every association, simulator and GOOSE task
    /// (Go `shutdown`).
    pub async fn shutdown(&self) {
        let conns: Vec<Arc<Conn>> = self
            .conns
            .lock()
            .expect("conns lock poisoned")
            .values()
            .cloned()
            .collect();
        let sims: Vec<Arc<Sim>> = self
            .sims
            .lock()
            .expect("sims lock poisoned")
            .values()
            .cloned()
            .collect();
        for c in conns {
            c.close().await;
        }
        for s in sims {
            s.stop().await;
        }
        self.stop_goose_monitor();
        self.stop_goose_publisher();
    }

    /// The next identifier with the given prefix (Go `nextID`).
    pub fn next_id(&self, prefix: &str) -> String {
        format!("{prefix}{}", self.seq.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// Emits an event for the frontend (Go `emit`).
    pub fn emit(&self, name: &str, payload: serde_json::Value) {
        self.events.emit(name, payload);
    }

    /// Appends a log line and emits it (Go `logf`).
    ///
    /// Go took a format string and arguments; Rust callers format the message
    /// themselves, since a closure cannot be variadic.
    pub fn log(&self, level: &str, source: &str, msg: impl Into<String>) {
        let entry = LogEntry {
            time: chrono::Local::now()
                .format("%Y-%m-%d %H:%M:%S%.3f")
                .to_string(),
            level: level.to_string(),
            source: source.to_string(),
            msg: msg.into(),
        };
        {
            let mut logs = self.logs.lock().expect("log lock poisoned");
            logs.push(entry.clone());
            if logs.len() > MAX_LOG {
                let drop = logs.len() - MAX_LOG;
                logs.drain(..drop);
            }
        }
        self.emit("log", serde_json::to_value(&entry).unwrap_or_default());
    }

    /// The event log (Go `GetLogs`).
    pub fn logs(&self) -> Vec<LogEntry> {
        self.logs.lock().expect("log lock poisoned").clone()
    }

    /// Empties the event log (Go `ClearLogs`).
    pub fn clear_logs(&self) {
        self.logs.lock().expect("log lock poisoned").clear();
    }

    /// The event log as CSV, for export (Go `ExportLogs`).
    pub fn logs_csv(&self) -> String {
        let mut out = String::from("time,level,source,message\n");
        for e in self.logs() {
            out.push_str(&format!(
                "{},{},{},{}\n",
                e.time,
                e.level,
                e.source,
                quote_csv(&e.msg)
            ));
        }
        out
    }

    // --- associations ---

    /// Registers an association.
    pub(crate) fn add_conn(&self, conn: Arc<Conn>) {
        self.conns
            .lock()
            .expect("conns lock poisoned")
            .insert(conn.id().to_string(), conn);
    }

    /// Looks an association up (Go `conn`).
    pub fn conn(&self, id: &str) -> Result<Arc<Conn>, crate::StudioError> {
        self.conns
            .lock()
            .expect("conns lock poisoned")
            .get(id)
            .cloned()
            .ok_or_else(|| crate::StudioError::NoConn(id.to_string()))
    }

    pub(crate) fn remove_conn(&self, id: &str) -> Option<Arc<Conn>> {
        self.conns.lock().expect("conns lock poisoned").remove(id)
    }

    /// The identifiers of the open associations, sorted.
    pub fn conn_ids(&self) -> Vec<String> {
        self.conns
            .lock()
            .expect("conns lock poisoned")
            .keys()
            .cloned()
            .collect()
    }

    pub(crate) fn conns(&self) -> Vec<Arc<Conn>> {
        self.conns
            .lock()
            .expect("conns lock poisoned")
            .values()
            .cloned()
            .collect()
    }

    // --- simulators ---

    pub(crate) fn add_sim(&self, sim: Arc<Sim>) {
        self.sims
            .lock()
            .expect("sims lock poisoned")
            .insert(sim.id.clone(), sim);
    }

    /// Looks a simulator up (Go `sim`).
    pub fn sim(&self, id: &str) -> Result<Arc<Sim>, crate::StudioError> {
        self.sims
            .lock()
            .expect("sims lock poisoned")
            .get(id)
            .cloned()
            .ok_or_else(|| crate::StudioError::NoSim(id.to_string()))
    }

    pub(crate) fn remove_sim(&self, id: &str) -> Option<Arc<Sim>> {
        self.sims.lock().expect("sims lock poisoned").remove(id)
    }

    /// The identifiers of the running simulators, sorted.
    pub fn sim_ids(&self) -> Vec<String> {
        self.sims
            .lock()
            .expect("sims lock poisoned")
            .keys()
            .cloned()
            .collect()
    }

    pub(crate) fn sims(&self) -> Vec<Arc<Sim>> {
        self.sims
            .lock()
            .expect("sims lock poisoned")
            .values()
            .cloned()
            .collect()
    }
}

/// Quotes a CSV field the way Go's `%q` did.
fn quote_csv(s: &str) -> String {
    format!("{:?}", s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_increase_with_their_prefix() {
        let app = Studio::headless();
        assert_eq!(app.next_id("C"), "C1");
        assert_eq!(app.next_id("C"), "C2");
        assert_eq!(app.next_id("S"), "S3", "one counter serves every prefix");
    }

    #[test]
    fn logs_are_kept_capped_and_emitted() {
        let sink = Arc::new(RecordingSink::default());
        let app = Studio::new(sink.clone(), Arc::new(NoDialogs));
        // Creating the backend logs one "ready" line.
        assert_eq!(app.logs().len(), 1);
        assert_eq!(sink.names(), vec!["log"]);

        app.log("warn", "C1", "something happened");
        let logs = app.logs();
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[1].level, "warn");
        assert_eq!(logs[1].source, "C1");
        assert_eq!(logs[1].msg, "something happened");
        assert!(
            logs[1].time.len() >= 19,
            "the timestamp carries milliseconds: {}",
            logs[1].time
        );

        for i in 0..MAX_LOG + 10 {
            app.log("info", "app", format!("line {i}"));
        }
        let logs = app.logs();
        assert_eq!(logs.len(), MAX_LOG, "the log is capped");
        assert_eq!(
            logs.last().unwrap().msg,
            format!("line {}", MAX_LOG + 9),
            "the newest lines are kept"
        );

        app.clear_logs();
        assert!(app.logs().is_empty());
    }

    #[test]
    fn csv_export_quotes_messages() {
        let app = Studio::headless();
        app.clear_logs();
        app.log("info", "app", "pesan, dengan \"kutipan\"");
        let csv = app.logs_csv();
        assert!(csv.starts_with("time,level,source,message\n"));
        assert!(
            csv.contains(r#""pesan, dengan \"kutipan\"""#),
            "the message is quoted and escaped: {csv}"
        );
        assert_eq!(csv.lines().count(), 2);
    }

    #[test]
    fn missing_connections_and_simulators_are_reported() {
        let app = Studio::headless();
        assert!(app.conn_ids().is_empty());
        assert!(app.sim_ids().is_empty());
        let err = app.conn("C9").unwrap_err().to_string();
        assert!(err.contains("C9"), "{err}");
        let err = app.sim("S9").unwrap_err().to_string();
        assert!(err.contains("S9"), "{err}");
    }
}
