//! A SCADA master / station HMI simulator.
//!
//! Ported from `pkg/sim/master.go`.

use std::collections::BTreeMap;
use std::sync::Arc;

use iec61850_mms::report::reason;
use iec61850_mms::{Client, ClientConfig, Report};
use iec61850_model::{AddCause, BitString, ControlCommand, Value};
use tokio::sync::RwLock;

use crate::ied::breaker_name;
use crate::{Logger, SimError};

/// The report control block the master enables on each IED
/// (Go `DefaultRCB`).
pub const DEFAULT_RCB: &str = "LLN0$BR$brcb01";

/// Receives reports the master gets from IEDs.
pub type ReportSink = Arc<dyn Fn(&str, Report) + Send + Sync>;

/// One IED's key values, for a dashboard row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// The breaker position, as read.
    pub breaker: Option<Value>,
    /// Frequency.
    pub hz: Option<Value>,
    /// Current.
    pub amps: Option<Value>,
    /// The interlock indication.
    pub interlock: Option<Value>,
}

impl Snapshot {
    /// The breaker position as text.
    pub fn breaker_text(&self) -> String {
        self.breaker
            .as_ref()
            .map(pos_name)
            .unwrap_or_else(|| "unknown".into())
    }
}

struct MasterConn {
    addr: String,
    client: Arc<Client>,
}

/// A SCADA master connecting to several IEDs over MMS.
pub struct Master {
    conns: RwLock<BTreeMap<String, Arc<MasterConn>>>,
    sink: Option<ReportSink>,
    log: Option<Logger>,
}

impl std::fmt::Debug for Master {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Master").finish()
    }
}

impl Master {
    /// Creates a master (Go `NewMaster`).
    pub fn new(log: Option<Logger>, sink: Option<ReportSink>) -> Arc<Self> {
        Arc::new(Self {
            conns: RwLock::new(BTreeMap::new()),
            sink,
            log,
        })
    }

    fn log(&self, line: &str) {
        if let Some(log) = &self.log {
            log(line);
        }
    }

    /// Dials an IED's MMS server and registers a report handler
    /// (Go `Connect`).
    pub async fn connect(&self, name: &str, addr: &str) -> Result<(), SimError> {
        let client = Client::dial(addr, ClientConfig::default()).await?;
        if let Some(sink) = &self.sink {
            let sink = Arc::clone(sink);
            let name = name.to_string();
            client.on_report(move |r| sink(&name, r));
        }
        self.conns.write().await.insert(
            name.to_string(),
            Arc::new(MasterConn {
                addr: addr.to_string(),
                client,
            }),
        );
        Ok(())
    }

    /// The connected IED names, sorted (Go `Names`).
    pub async fn names(&self) -> Vec<String> {
        self.conns.read().await.keys().cloned().collect()
    }

    /// The address an IED was connected at.
    pub async fn address_of(&self, name: &str) -> Option<String> {
        self.conns.read().await.get(name).map(|c| c.addr.clone())
    }

    async fn conn(&self, name: &str) -> Option<Arc<MasterConn>> {
        self.conns.read().await.get(name).cloned()
    }

    /// Enables the default RCB on every connected IED
    /// (Go `EnableReports`).
    pub async fn enable_reports(&self) {
        for name in self.names().await {
            let Some(c) = self.conn(&name).await else {
                continue;
            };
            match c.client.enable_report(&name, DEFAULT_RCB).await {
                Ok(()) => self.log(&format!("[SCADA] report enabled on {name}")),
                Err(e) => self.log(&format!("[SCADA] enable report on {name}: {e}")),
            }
        }
    }

    /// Requests a full report from one IED (Go `GeneralInterrogation`).
    pub async fn general_interrogation(&self, name: &str) -> Result<(), SimError> {
        let Some(c) = self.conn(name).await else {
            return Err(SimError::UnknownIed(name.to_string()));
        };
        c.client.general_interrogation(name, DEFAULT_RCB).await?;
        Ok(())
    }

    /// Issues a select-before-operate to open or close an IED's breaker
    /// (Go `Operate`).
    pub async fn operate(&self, name: &str, close_breaker: bool) -> Result<AddCause, SimError> {
        let Some(c) = self.conn(name).await else {
            return Err(SimError::UnknownIed(name.to_string()));
        };
        let cmd = ControlCommand::new(close_breaker)
            .with_or_cat(2)
            .with_ctl_num(1);
        Ok(c.client
            .select_before_operate(name, "XCBR1$CO$Pos", &cmd)
            .await?)
    }

    /// Reads an MMS item from an IED (Go `Read`).
    pub async fn read(&self, name: &str, item: &str) -> Result<Value, SimError> {
        let Some(c) = self.conn(name).await else {
            return Err(SimError::UnknownIed(name.to_string()));
        };
        Ok(c.client.read_value(name, item).await?)
    }

    /// Reads key values from an IED for a dashboard row (Go `Snapshot`).
    pub async fn snapshot(&self, name: &str) -> Option<Snapshot> {
        let c = self.conn(name).await?;
        let read = |item: &'static str| {
            let client = Arc::clone(&c.client);
            let name = name.to_string();
            async move { client.read_value(&name, item).await.ok() }
        };
        Some(Snapshot {
            breaker: read("XCBR1$ST$Pos$stVal").await,
            hz: read("MMXU1$MX$Hz$mag$f").await,
            amps: read("MMXU1$MX$A$mag$f").await,
            interlock: read("GGIO1$ST$IntLo$stVal").await,
        })
    }

    /// Renders a dashboard of all IEDs (Go `DashboardString`).
    pub async fn dashboard_string(&self) -> String {
        let mut out = String::from("===== SCADA DASHBOARD =====\n");
        for name in self.names().await {
            let s = self.snapshot(&name).await.unwrap_or_default();
            out.push_str(&format!(
                "  {:<6} breaker={:<12} Hz={:<7} A={:<7} interlock={}\n",
                name,
                s.breaker_text(),
                round2(s.hz.as_ref()),
                round2(s.amps.as_ref()),
                s.interlock
                    .as_ref()
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "none".into())
            ));
        }
        out.push_str("===========================");
        out
    }

    /// Closes all client associations (Go `Close`).
    pub async fn close(&self) {
        let conns: Vec<Arc<MasterConn>> = self.conns.read().await.values().cloned().collect();
        for c in conns {
            let _ = c.client.close().await;
        }
        self.conns.write().await.clear();
    }
}

/// Renders a breaker `stVal` as text (Go `PosName`).
///
/// A Dbpos arrives as a 2-bit bit string, so the raw content octets are
/// decoded back to the coded-enum state.
pub fn pos_name(v: &Value) -> String {
    match v {
        Value::Int(n) => breaker_name(*n).to_string(),
        Value::Uint(n) => breaker_name(*n as i64).to_string(),
        Value::BitString(bs) => breaker_name(bs.to_coded_enum() as i64).to_string(),
        Value::RawBitString(b) | Value::OctetString(b) => {
            breaker_name(BitString::from_content_octets(b).to_coded_enum() as i64).to_string()
        }
        _ => "unknown".to_string(),
    }
}

/// Renders a report reason code (Go `ReasonName`).
pub fn reason_name(code: u8) -> &'static str {
    match code {
        reason::DATA_CHANGE => "data-change",
        reason::INTEGRITY => "integrity",
        reason::GI => "general-interrogation",
        reason::QUALITY_CHANGE => "quality-change",
        _ => "update",
    }
}

fn round2(v: Option<&Value>) -> String {
    match v {
        None => "none".into(),
        Some(Value::Float32(f)) => format!("{:.2}", f),
        Some(Value::Float64(f)) => format!("{:.2}", f),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ied::{Ied, IedConfig, POS_CLOSED};
    use iec61850_l2::LoopbackBus;
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    /// Starts an IED on an ephemeral port and returns it with its address.
    async fn start_ied(
        name: &str,
        bus: &Arc<LoopbackBus>,
        cancel: &CancellationToken,
    ) -> (Arc<Ied>, String) {
        let listener = iec61850_mms::Server::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        drop(listener); // free the port, then let the IED take it
        let ied = Ied::new(
            IedConfig::new(name, &addr)
                .with_app_id(0x2000)
                .with_transport(bus.port()),
        )
        .unwrap();
        let s = Arc::clone(&ied);
        let c = cancel.clone();
        tokio::spawn(async move {
            let _ = s.run(c).await;
        });
        // Give the listener a moment to bind.
        tokio::time::sleep(Duration::from_millis(80)).await;
        (ied, addr)
    }

    #[test]
    fn pos_names_cover_every_wire_form() {
        assert_eq!(pos_name(&Value::Int(POS_CLOSED)), "CLOSED");
        assert_eq!(pos_name(&Value::Int(1)), "OPEN");
        assert_eq!(pos_name(&Value::Uint(0)), "INTERMEDIATE");
        assert_eq!(
            pos_name(&Value::BitString(BitString::from_coded_enum(2))),
            "CLOSED"
        );
        // {6 unused, 0x80} is "10" = 2 = closed.
        assert_eq!(pos_name(&Value::RawBitString(vec![6, 0x80])), "CLOSED");
        assert_eq!(pos_name(&Value::RawBitString(vec![6, 0x40])), "OPEN");
        assert_eq!(pos_name(&Value::VisibleString("x".into())), "unknown");
    }

    #[test]
    fn reason_names() {
        assert_eq!(reason_name(reason::DATA_CHANGE), "data-change");
        assert_eq!(reason_name(reason::INTEGRITY), "integrity");
        assert_eq!(reason_name(reason::GI), "general-interrogation");
        assert_eq!(reason_name(reason::QUALITY_CHANGE), "quality-change");
        assert_eq!(reason_name(0xFF), "update");
    }

    #[tokio::test]
    async fn unknown_ied_is_reported() {
        let m = Master::new(None, None);
        assert!(m.names().await.is_empty());
        assert!(matches!(
            m.read("NOPE", "x").await,
            Err(SimError::UnknownIed(_))
        ));
        assert!(matches!(
            m.operate("NOPE", true).await,
            Err(SimError::UnknownIed(_))
        ));
        assert!(m.snapshot("NOPE").await.is_none());
    }

    #[tokio::test]
    async fn master_reads_controls_and_receives_reports() {
        let cancel = CancellationToken::new();
        let bus = LoopbackBus::new();
        let (ied, addr) = start_ied("IED1", &bus, &cancel).await;

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sink: ReportSink = Arc::new(move |name: &str, r: Report| {
            let _ = tx.send((name.to_string(), r));
        });
        let m = Master::new(None, Some(sink));
        m.connect("IED1", &addr).await.expect("connect");
        assert_eq!(m.names().await, vec!["IED1".to_string()]);
        assert_eq!(m.address_of("IED1").await.as_deref(), Some(addr.as_str()));

        // Read a measurement.
        let hz = m.read("IED1", "MMXU1$MX$Hz$mag$f").await.expect("read Hz");
        assert!(hz.as_f64().unwrap() > 49.0);

        // Enable reports and request a general interrogation.
        m.enable_reports().await;
        m.general_interrogation("IED1").await.expect("GI");
        let (name, rep) = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("a report should arrive")
            .unwrap();
        assert_eq!(name, "IED1");
        assert_eq!(rep.values.len(), 5, "the StatusDS has five members");

        // Close the breaker through select-before-operate.
        let cause = m.operate("IED1", true).await.expect("operate");
        assert_eq!(cause, AddCause::Success);
        assert!(ied.breaker_closed());

        let snap = m.snapshot("IED1").await.expect("snapshot");
        assert_eq!(snap.breaker_text(), "CLOSED");
        assert!(snap.hz.is_some());
        assert!(snap.amps.is_some());

        let dash = m.dashboard_string().await;
        assert!(dash.contains("IED1"));
        assert!(dash.contains("CLOSED"));

        m.close().await;
        assert!(m.names().await.is_empty());
        cancel.cancel();
    }
}
