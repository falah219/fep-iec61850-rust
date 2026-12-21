//! A hand-built IED simulator: it serves MMS, publishes its breaker and
//! interlock status as GOOSE, subscribes to peer IEDs' GOOSE to enforce a
//! cross-IED interlock, and runs a small process model.
//!
//! Ported from `pkg/sim/ied.go`.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use iec61850_goose::{Publisher as GoosePublisher, PublisherConfig, Subscriber, SubscriberConfig};
use iec61850_l2::{SharedTransport, Transport, UdpTransport};
use iec61850_mms::{ReportControl, Server as MmsServer, ServerConfig};
use iec61850_model::{
    cdc, ApplyError, ControlModel, ControlObject, DataObject, DataSet, LogicalDevice, LogicalNode,
    Quality, Server as ModelServer, Value,
};
use iec61850_security::{AuditEvent, AuditLogger, Permission};
use tokio_util::sync::CancellationToken;

use crate::coerce::touch;
use crate::{Logger, SimError};

/// Breaker position states, as a DPC `stVal`.
pub const POS_OPEN: i64 = 1;
/// Breaker closed.
pub const POS_CLOSED: i64 = 2;

/// Renders a breaker `stVal` as text (Go `breakerName`).
pub fn breaker_name(state: i64) -> &'static str {
    match state {
        POS_CLOSED => "CLOSED",
        POS_OPEN => "OPEN",
        _ => "INTERMEDIATE",
    }
}

/// Configures an IED simulator.
#[derive(Clone)]
pub struct IedConfig {
    /// IED name, also the MMS logical-device domain.
    pub name: String,
    /// MMS listen address, e.g. `127.0.0.1:10201`.
    pub mms_addr: String,
    /// UDP multicast group for GOOSE, e.g. `239.192.0.1:8102`.
    pub goose_group: String,
    /// This IED's GOOSE APPID; it must be unique per IED.
    pub app_id: u16,
    /// Initial breaker state.
    pub initial_closed: bool,
    /// Overrides the GOOSE transport, so in-process demos and tests can share
    /// a loopback bus. When `None`, a UDP multicast transport is created from
    /// `goose_group`.
    pub transport: Option<SharedTransport>,
    /// Receives human-readable simulator log lines.
    pub log: Option<Logger>,
}

impl std::fmt::Debug for IedConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IedConfig")
            .field("name", &self.name)
            .field("mms_addr", &self.mms_addr)
            .field("goose_group", &self.goose_group)
            .field("app_id", &format_args!("0x{:04X}", self.app_id))
            .field("initial_closed", &self.initial_closed)
            .finish()
    }
}

impl Default for IedConfig {
    fn default() -> Self {
        Self {
            name: "IED1".into(),
            mms_addr: "127.0.0.1:10201".into(),
            goose_group: "239.192.0.1:8102".into(),
            app_id: 0x1000,
            initial_closed: false,
            transport: None,
            log: None,
        }
    }
}

impl IedConfig {
    /// Builds a configuration for an IED.
    pub fn new(name: impl Into<String>, mms_addr: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            mms_addr: mms_addr.into(),
            ..Default::default()
        }
    }

    /// Shares an existing transport instead of opening a UDP socket.
    pub fn with_transport(mut self, t: SharedTransport) -> Self {
        self.transport = Some(t);
        self
    }

    /// Sets the GOOSE APPID.
    pub fn with_app_id(mut self, app_id: u16) -> Self {
        self.app_id = app_id;
        self
    }

    /// Starts with the breaker closed.
    pub fn with_initial_closed(mut self, closed: bool) -> Self {
        self.initial_closed = closed;
        self
    }

    /// Sets the log sink.
    pub fn with_log(mut self, log: Logger) -> Self {
        self.log = Some(log);
        self
    }
}

/// Logs audit events, skipping allowed reads (Go `auditLogger`).
struct IedAudit {
    name: String,
    log: Option<Logger>,
}

impl AuditLogger for IedAudit {
    fn log(&self, event: &AuditEvent<'_>) {
        if event.permission == Permission::Read && event.allowed {
            return;
        }
        if let Some(log) = &self.log {
            log(&format!(
                "[{}] AUDIT {:<7} {:<26} allowed={} {}",
                self.name, event.permission, event.object_ref, event.allowed, event.detail
            ));
        }
    }
}

/// A running IED simulator.
pub struct Ied {
    cfg: IedConfig,
    model: Arc<ModelServer>,
    server: Arc<MmsServer>,
    pos: Arc<DataObject>,
    intlk: Arc<DataObject>,
    hz: Arc<DataObject>,
    phv: Arc<DataObject>,
    amp: Arc<DataObject>,
    report_ds: Arc<DataSet>,
    peer_closed: AtomicBool,
    step: AtomicI64,
    publisher: std::sync::Mutex<Option<Arc<GoosePublisher>>>,
    interlock_tripped: AtomicBool,
}

impl std::fmt::Debug for Ied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ied")
            .field("cfg", &self.cfg)
            .field("breaker", &breaker_name(self.breaker_state()))
            .field("peer_closed", &self.peer_closed.load(Ordering::Relaxed))
            .finish()
    }
}

impl Ied {
    /// Builds an IED simulator and its MMS server, not yet listening
    /// (Go `NewIED`).
    pub fn new(mut cfg: IedConfig) -> Result<Arc<Self>, SimError> {
        if cfg.app_id == 0 {
            cfg.app_id = 0x1000;
        }
        let ld = cfg.name.clone();

        let model = ModelServer::new(&cfg.name);
        let pos_obj = cdc::dpc(
            "Pos",
            if cfg.initial_closed {
                POS_CLOSED
            } else {
                POS_OPEN
            },
        );
        let intlk_obj = cdc::sps("IntLo", false);
        let hz_obj = cdc::mv("Hz", 50.0);
        let phv_obj = cdc::mv("PhV", 230.0);
        let amp_obj = cdc::mv("A", 5.0);

        let mut xcbr = LogicalNode::new("XCBR1", "XCBR");
        let pos = xcbr.push_do(pos_obj);
        let mut ggio = LogicalNode::new("GGIO1", "GGIO");
        let intlk = ggio.push_do(intlk_obj);
        let mut mmxu = LogicalNode::new("MMXU1", "MMXU");
        let hz = mmxu.push_do(hz_obj);
        let phv = mmxu.push_do(phv_obj);
        let amp = mmxu.push_do(amp_obj);

        let dev = LogicalDevice::new(&ld)
            .with_ln(xcbr)
            .with_ln(ggio)
            .with_ln(mmxu);
        model.add_logical_device(dev);

        let report_ds = DataSet::from_refs(
            "StatusDS",
            &model,
            &[
                &format!("{ld}/XCBR1.Pos.stVal"),
                &format!("{ld}/GGIO1.IntLo.stVal"),
                &format!("{ld}/MMXU1.Hz.mag.f"),
                &format!("{ld}/MMXU1.PhV.mag.f"),
                &format!("{ld}/MMXU1.A.mag.f"),
            ],
        );

        let audit: Arc<dyn AuditLogger> = Arc::new(IedAudit {
            name: cfg.name.clone(),
            log: cfg.log.clone(),
        });
        let server = MmsServer::new(ServerConfig::new(Arc::clone(&model)).with_audit(audit));
        let mut rc = ReportControl::new(&ld, "LLN0$BR$brcb01", Arc::clone(&report_ds));
        rc.conf_rev = 1;
        rc.integrity_period = Duration::from_secs(2);
        rc.buf_time = Duration::from_millis(50);
        server.add_report_control(rc);

        let ied = Arc::new(Self {
            cfg,
            model: Arc::clone(&model),
            server,
            pos,
            intlk,
            hz,
            phv,
            amp,
            report_ds,
            peer_closed: AtomicBool::new(false),
            step: AtomicI64::new(0),
            publisher: std::sync::Mutex::new(None),
            interlock_tripped: AtomicBool::new(false),
        });

        // The breaker is controllable with enhanced-security SBO.
        let weak = Arc::downgrade(&ied);
        model.add_control(
            ControlObject::new(format!("{ld}/XCBR1.Pos"), ControlModel::SboEnhanced).with_apply(
                move |cmd| match weak.upgrade() {
                    None => Err(ApplyError("simulator stopped".into())),
                    Some(ied) => ied.apply_breaker(cmd),
                },
            ),
        );
        Ok(ied)
    }

    /// The IED's data model (Go `Model`).
    pub fn model(&self) -> &Arc<ModelServer> {
        &self.model
    }

    /// The underlying MMS server (Go `MMSServer`).
    pub fn mms_server(&self) -> &Arc<MmsServer> {
        &self.server
    }

    /// The dataset reported over MMS and GOOSE.
    pub fn report_data_set(&self) -> &Arc<DataSet> {
        &self.report_ds
    }

    /// The configuration in effect.
    pub fn config(&self) -> &IedConfig {
        &self.cfg
    }

    fn log(&self, line: &str) {
        if let Some(log) = &self.cfg.log {
            log(line);
        }
    }

    /// Starts the MMS server, the GOOSE publisher and subscriber and the
    /// process loop, running until `cancel` is triggered (Go `Run`).
    pub async fn run(self: &Arc<Self>, cancel: CancellationToken) -> Result<(), SimError> {
        let transport: SharedTransport = match &self.cfg.transport {
            Some(t) => Arc::clone(t),
            None => Arc::new(UdpTransport::join(&self.cfg.goose_group, None).await?),
        };

        let ld = self.cfg.name.clone();
        let source = {
            let ied = Arc::clone(self);
            Arc::new(move || ied.goose_values())
        };
        let publisher = GoosePublisher::new(
            PublisherConfig {
                gocb_ref: format!("{ld}/LLN0$GO$gcb01"),
                go_id: format!("{}_status", self.cfg.name),
                data_set: format!("{ld}/LLN0$StatusDS"),
                conf_rev: 1,
                app_id: self.cfg.app_id,
                min_time: Duration::from_millis(10),
                max_time: Duration::from_secs(1),
                ..Default::default()
            },
            Arc::clone(&transport),
            source,
        );
        *self.publisher.lock().expect("publisher lock poisoned") = Some(Arc::clone(&publisher));

        let subscriber = {
            let ied = Arc::clone(self);
            let own_app_id = self.cfg.app_id;
            let own_go_id = format!("{}_status", self.cfg.name);
            Subscriber::new(
                SubscriberConfig::default(),
                Arc::clone(&transport),
                move |event| {
                    if let iec61850_goose::Event::Data { frame, pdu, .. } = event {
                        if frame.app_id == own_app_id || pdu.go_id == own_go_id {
                            return; // our own publication
                        }
                        ied.on_peer_goose(&pdu);
                    }
                },
            )
        };

        let listener = MmsServer::bind(&self.cfg.mms_addr).await?;
        let bound = listener
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| self.cfg.mms_addr.clone());

        let server_task = {
            let s = Arc::clone(&self.server);
            tokio::spawn(async move { s.serve(listener).await })
        };
        let pub_task = {
            let p = Arc::clone(&publisher);
            let c = cancel.clone();
            tokio::spawn(async move { p.run(c).await })
        };
        let sub_task = {
            let s = Arc::clone(&subscriber);
            let c = cancel.clone();
            tokio::spawn(async move { s.run(c).await })
        };
        let process_task = {
            let ied = Arc::clone(self);
            let c = cancel.clone();
            tokio::spawn(async move { ied.run_process(c).await })
        };

        self.log(&format!(
            "[{}] running: MMS {bound}, GOOSE appid 0x{:04X}, breaker {}",
            self.cfg.name,
            self.cfg.app_id,
            breaker_name(self.breaker_state())
        ));

        cancel.cancelled().await;
        self.server.close();
        pub_task.abort();
        sub_task.abort();
        process_task.abort();
        server_task.abort();
        let _ = transport.close().await;
        Ok(())
    }

    /// Applies a breaker control, enforcing the GOOSE interlock
    /// (Go `applyBreaker`).
    fn apply_breaker(&self, cmd: &iec61850_model::ControlCommand) -> Result<(), ApplyError> {
        let want_close = cmd.ctl_val.as_bool().unwrap_or(false);
        if want_close && self.peer_closed.load(Ordering::Acquire) {
            self.interlock_tripped.store(true, Ordering::Release);
            self.log(&format!(
                "[{}] CLOSE BLOCKED by interlock (peer breaker closed)",
                self.cfg.name
            ));
            return Err(ApplyError("interlock active".into()));
        }
        let state = if want_close { POS_CLOSED } else { POS_OPEN };
        if let Some(a) = self.pos.attr("stVal") {
            let _ = a.set(Value::Int(state));
        }
        touch(&self.pos);
        self.log(&format!(
            "[{}] breaker -> {} (originator category {})",
            self.cfg.name,
            breaker_name(state),
            cmd.or_cat
        ));
        self.trigger_goose();
        Ok(())
    }

    /// The values this IED publishes as GOOSE (Go `gooseValues`).
    fn goose_values(&self) -> Vec<Value> {
        let intlk = self
            .intlk
            .attr("stVal")
            .and_then(|a| a.get().as_bool())
            .unwrap_or(false);
        vec![
            Value::Bool(self.breaker_closed()),
            Value::Bool(intlk),
            Value::Quality(Quality::good()),
        ]
    }

    /// Handles a peer's GOOSE publication, updating the interlock
    /// (Go `onPeerGOOSE`).
    fn on_peer_goose(&self, pdu: &iec61850_goose::Pdu) {
        let Some(peer_closed) = pdu.values.first().and_then(|v| v.as_bool()) else {
            return;
        };
        let changed = self.peer_closed.swap(peer_closed, Ordering::AcqRel) != peer_closed;
        if !changed {
            return;
        }
        if let Some(a) = self.intlk.attr("stVal") {
            let _ = a.set(Value::Bool(peer_closed));
        }
        touch(&self.intlk);
        self.log(&format!(
            "[{}] peer {} breaker {} -> interlock={peer_closed}",
            self.cfg.name,
            pdu.go_id,
            if peer_closed { "CLOSED" } else { "OPEN" }
        ));
        self.trigger_goose();
    }

    fn trigger_goose(&self) {
        if let Some(p) = self
            .publisher
            .lock()
            .expect("publisher lock poisoned")
            .as_ref()
        {
            p.trigger();
        }
    }

    /// Drives the simulated process values (Go `runProcess`).
    async fn run_process(self: Arc<Self>, cancel: CancellationToken) {
        let mut ticker = tokio::time::interval(Duration::from_millis(500));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = ticker.tick() => {}
            }
            self.step_process();
        }
    }

    /// One process step, exposed so tests need not wait for the ticker.
    pub fn step_process(&self) {
        let n = self.step.fetch_add(1, Ordering::Relaxed) as f64 + 1.0;
        self.set_mag(&self.hz, 50.0 + 0.05 * (n / 5.0).sin());
        self.set_mag(&self.phv, 230.0 + 2.0 * (n / 7.0).sin());
        let load = if self.breaker_closed() {
            95.0 + 10.0 * (n / 4.0).sin()
        } else {
            5.0
        };
        self.set_mag(&self.amp, load);
    }

    fn set_mag(&self, obj: &Arc<DataObject>, v: f64) {
        if let Some(f) = obj.attr("mag").and_then(|m| m.child("f")) {
            let _ = f.set(Value::Float32(v as f32));
        }
    }

    /// The breaker's `stVal` (Go `breakerState`).
    pub fn breaker_state(&self) -> i64 {
        self.pos
            .attr("stVal")
            .and_then(|a| a.get().as_i64())
            .unwrap_or(0)
    }

    /// Reports whether the breaker is closed (Go `breakerClosed`).
    pub fn breaker_closed(&self) -> bool {
        self.breaker_state() == POS_CLOSED
    }

    /// Reports whether the peer's breaker is closed, as last seen over GOOSE.
    pub fn peer_closed(&self) -> bool {
        self.peer_closed.load(Ordering::Acquire)
    }

    /// Reports whether a close was ever blocked by the interlock.
    ///
    /// The Go simulator only logged this; exposing it lets tests assert the
    /// interlock fired.
    pub fn interlock_tripped(&self) -> bool {
        self.interlock_tripped.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_l2::LoopbackBus;
    use iec61850_model::ControlCommand;

    fn ied(name: &str, bus: &Arc<LoopbackBus>, app_id: u16) -> Arc<Ied> {
        Ied::new(
            IedConfig::new(name, "127.0.0.1:0")
                .with_app_id(app_id)
                .with_transport(bus.port()),
        )
        .expect("build IED")
    }

    #[test]
    fn model_is_built_with_the_expected_objects() {
        let bus = LoopbackBus::new();
        let s = ied("IED1", &bus, 0x1001);
        let m = s.model();
        assert!(m.object_reference("IED1/XCBR1.Pos.stVal").is_some());
        assert!(m.object_reference("IED1/GGIO1.IntLo.stVal").is_some());
        assert!(m.object_reference("IED1/MMXU1.Hz.mag.f").is_some());
        assert!(m.object_reference("IED1/MMXU1.PhV.mag.f").is_some());
        assert!(m.object_reference("IED1/MMXU1.A.mag.f").is_some());
        assert!(m.control("IED1/XCBR1.Pos").is_some());
        assert_eq!(s.report_data_set().len(), 5);
        assert_eq!(s.breaker_state(), POS_OPEN);
        assert!(!s.breaker_closed());
    }

    #[test]
    fn initial_closed_is_honoured() {
        let bus = LoopbackBus::new();
        let s = Ied::new(
            IedConfig::new("IED1", "127.0.0.1:0")
                .with_initial_closed(true)
                .with_transport(bus.port()),
        )
        .unwrap();
        assert!(s.breaker_closed());
    }

    #[test]
    fn control_opens_and_closes_the_breaker() {
        let bus = LoopbackBus::new();
        let s = ied("IED1", &bus, 0x1001);
        let co = s.model().control("IED1/XCBR1.Pos").unwrap();

        let close = ControlCommand::new(true).with_ctl_num(1);
        assert!(co.select("op", &close).is_success());
        assert!(co.operate("op", &close).is_success());
        assert!(s.breaker_closed());

        let open = ControlCommand::new(false).with_ctl_num(2);
        assert!(co.select("op", &open).is_success());
        assert!(co.operate("op", &open).is_success());
        assert_eq!(s.breaker_state(), POS_OPEN);
    }

    #[test]
    fn interlock_blocks_a_close_while_the_peer_is_closed() {
        let bus = LoopbackBus::new();
        let s = ied("IED1", &bus, 0x1001);

        // A peer publication reporting its breaker closed.
        let pdu = iec61850_goose::Pdu {
            go_id: "IED2_status".into(),
            values: vec![Value::Bool(true), Value::Bool(false)],
            ..Default::default()
        };
        s.on_peer_goose(&pdu);
        assert!(s.peer_closed());
        assert_eq!(
            s.model().read("IED1/GGIO1.IntLo.stVal"),
            Some(Value::Bool(true)),
            "the interlock indication follows the peer"
        );

        let co = s.model().control("IED1/XCBR1.Pos").unwrap();
        let close = ControlCommand::new(true).with_ctl_num(1);
        assert!(co.select("op", &close).is_success());
        let cause = co.operate("op", &close);
        assert_eq!(cause, iec61850_model::AddCause::InvalidPosition);
        assert!(!s.breaker_closed(), "the close must be blocked");
        assert!(s.interlock_tripped());

        // Once the peer opens, the close is allowed.
        let pdu = iec61850_goose::Pdu {
            go_id: "IED2_status".into(),
            values: vec![Value::Bool(false)],
            ..Default::default()
        };
        s.on_peer_goose(&pdu);
        assert!(!s.peer_closed());
        assert!(co.select("op", &close).is_success());
        assert!(co.operate("op", &close).is_success());
        assert!(s.breaker_closed());
    }

    #[test]
    fn goose_values_track_the_model() {
        let bus = LoopbackBus::new();
        let s = ied("IED1", &bus, 0x1001);
        let v = s.goose_values();
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], Value::Bool(false));
        assert!(matches!(v[2], Value::Quality(_)));

        s.model().write("IED1/XCBR1.Pos.stVal", POS_CLOSED).unwrap();
        assert_eq!(s.goose_values()[0], Value::Bool(true));
    }

    #[test]
    fn process_step_moves_the_measurements() {
        let bus = LoopbackBus::new();
        let s = ied("IED1", &bus, 0x1001);
        let before = s.model().read("IED1/MMXU1.Hz.mag.f").unwrap();
        s.step_process();
        let after = s.model().read("IED1/MMXU1.Hz.mag.f").unwrap();
        assert_ne!(before, after, "Hz should move");

        // An open breaker carries a small load; a closed one a large load.
        let open_load = s.model().read("IED1/MMXU1.A.mag.f").unwrap();
        assert_eq!(open_load, Value::Float32(5.0));
        s.model().write("IED1/XCBR1.Pos.stVal", POS_CLOSED).unwrap();
        s.step_process();
        let closed_load = s
            .model()
            .read("IED1/MMXU1.A.mag.f")
            .unwrap()
            .as_f64()
            .unwrap();
        assert!(closed_load > 80.0, "closed load was {closed_load}");
    }

    #[test]
    fn breaker_names() {
        assert_eq!(breaker_name(POS_CLOSED), "CLOSED");
        assert_eq!(breaker_name(POS_OPEN), "OPEN");
        assert_eq!(breaker_name(0), "INTERMEDIATE");
        assert_eq!(breaker_name(3), "INTERMEDIATE");
    }

    #[tokio::test]
    async fn two_ieds_interlock_over_goose() {
        let bus = LoopbackBus::new();
        let a = ied("IEDA", &bus, 0x1001);
        let b = ied("IEDB", &bus, 0x1002);

        let cancel = CancellationToken::new();
        for s in [&a, &b] {
            let s = Arc::clone(s);
            let c = cancel.clone();
            tokio::spawn(async move {
                let _ = s.run(c).await;
            });
        }
        // Let both publishers start.
        tokio::time::sleep(Duration::from_millis(100)).await;

        // Close A's breaker; B should see the interlock through GOOSE.
        let co = a.model().control("IEDA/XCBR1.Pos").unwrap();
        let close = ControlCommand::new(true).with_ctl_num(1);
        assert!(co.select("op", &close).is_success());
        assert!(co.operate("op", &close).is_success());

        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while !b.peer_closed() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(b.peer_closed(), "B should have seen A's closed breaker");
        assert_eq!(
            b.model().read("IEDB/GGIO1.IntLo.stVal"),
            Some(Value::Bool(true))
        );
        cancel.cancel();
    }
}
