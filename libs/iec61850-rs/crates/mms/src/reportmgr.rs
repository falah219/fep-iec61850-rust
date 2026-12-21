//! The server-side report manager: it scans registered report control blocks
//! and pushes information reports to enabled associations.
//!
//! Ported from `pkg/mms/reportmgr.go`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iec61850_model::{DataSet, Timestamp, Value};
use tokio_util::sync::CancellationToken;

use crate::assoc::ServerAssociation;
use crate::report::{build_information_report, opt, reason, Report};

/// Default scan/buffer interval used to coalesce changes.
pub const DEFAULT_BUF_TIME: Duration = Duration::from_millis(20);
/// How often the manager scans for changes.
pub const SCAN_INTERVAL: Duration = Duration::from_millis(10);

/// Configures a Report Control Block (RCB), buffered (BRCB) or unbuffered
/// (URCB), per IEC 61850-7-2 §17. It streams dataset changes to clients that
/// have enabled it.
#[derive(Clone)]
pub struct ReportControl {
    /// The logical device hosting the RCB, e.g. `SENSORS`.
    pub domain: String,
    /// The RCB item base within LLN0, e.g. `LLN0$BR$brcb01` (buffered) or
    /// `LLN0$RP$urcb01` (unbuffered).
    pub name: String,
    /// Identifies the report stream; defaults to `domain/name`.
    pub rpt_id: String,
    /// The monitored dataset.
    pub data_set: Option<Arc<DataSet>>,
    /// Configuration revision.
    pub conf_rev: u32,
    /// Trigger conditions, a bitwise OR of the [`reason`] constants.
    /// Defaults to data-change plus general interrogation.
    pub trg_ops: u8,
    /// When non-zero, sends a full integrity report on that interval
    /// regardless of change.
    pub integrity_period: Duration,
    /// The scan/buffer interval used to coalesce changes.
    pub buf_time: Duration,
    /// Optional fields advertised in reports. Sequence number, timestamp,
    /// dataset name, configuration revision and reason-for-inclusion are
    /// always set by the manager.
    pub opt_flds: u16,
}

impl std::fmt::Debug for ReportControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReportControl")
            .field("domain", &self.domain)
            .field("name", &self.name)
            .field("rpt_id", &self.rpt_id)
            .field("data_set", &self.data_set.as_ref().map(|d| d.name.clone()))
            .field("conf_rev", &self.conf_rev)
            .field("trg_ops", &self.trg_ops)
            .field("integrity_period", &self.integrity_period)
            .finish()
    }
}

impl Default for ReportControl {
    fn default() -> Self {
        Self {
            domain: String::new(),
            name: String::new(),
            rpt_id: String::new(),
            data_set: None,
            conf_rev: 0,
            trg_ops: reason::DATA_CHANGE | reason::GI,
            integrity_period: Duration::ZERO,
            buf_time: DEFAULT_BUF_TIME,
            opt_flds: 0,
        }
    }
}

impl ReportControl {
    /// Builds a control block over a dataset.
    pub fn new(domain: impl Into<String>, name: impl Into<String>, data_set: Arc<DataSet>) -> Self {
        Self {
            domain: domain.into(),
            name: name.into(),
            data_set: Some(data_set),
            ..Default::default()
        }
    }

    /// Sets the integrity period.
    pub fn with_integrity_period(mut self, period: Duration) -> Self {
        self.integrity_period = period;
        self
    }

    /// Sets the buffer time: how long changes are gathered into one report.
    pub fn with_buf_time(mut self, buf_time: Duration) -> Self {
        self.buf_time = buf_time;
        self
    }

    /// Sets the trigger options.
    pub fn with_trg_ops(mut self, trg_ops: u8) -> Self {
        self.trg_ops = trg_ops;
        self
    }

    /// Sets the configuration revision.
    pub fn with_conf_rev(mut self, conf_rev: u32) -> Self {
        self.conf_rev = conf_rev;
        self
    }

    /// Sets the advertised optional fields.
    pub fn with_opt_flds(mut self, opt_flds: u16) -> Self {
        self.opt_flds = opt_flds;
        self
    }

    /// Applies the documented defaults (Go `reportManager.add`).
    fn apply_defaults(&mut self) {
        if self.buf_time.is_zero() {
            self.buf_time = DEFAULT_BUF_TIME;
        }
        if self.trg_ops == 0 {
            self.trg_ops = reason::DATA_CHANGE | reason::GI;
        }
        if self.rpt_id.is_empty() {
            self.rpt_id = format!("{}/{}", self.domain, self.name);
        }
    }

    /// Renders the MMS reference of the monitored dataset,
    /// `<LD>/LLN0$<name>`; a name that already carries an LN prefix is kept
    /// (Go `dataSetRef`).
    pub fn data_set_ref(&self) -> String {
        let Some(ds) = &self.data_set else {
            return String::new();
        };
        if ds.name.contains('$') {
            format!("{}/{}", self.domain, ds.name)
        } else {
            format!("{}/LLN0${}", self.domain, ds.name)
        }
    }

    /// Reports whether this RCB is buffered (`$BR$`) rather than unbuffered
    /// (`$RP$`) (Go `buffered`).
    pub fn buffered(&self) -> bool {
        self.name.contains("$BR$")
    }

    /// The RCB's full reference, `domain/name`.
    pub fn reference(&self) -> String {
        format!("{}/{}", self.domain, self.name)
    }
}

/// Attributes of a buffered report control block.
pub const BRCB_ATTRS: [&str; 14] = [
    "RptID",
    "RptEna",
    "DatSet",
    "ConfRev",
    "OptFlds",
    "BufTm",
    "SqNum",
    "TrgOps",
    "IntgPd",
    "GI",
    "PurgeBuf",
    "EntryID",
    "TimeOfEntry",
    "ResvTms",
];

/// Attributes of an unbuffered report control block.
pub const URCB_ATTRS: [&str; 11] = [
    "RptID", "RptEna", "Resv", "DatSet", "ConfRev", "OptFlds", "BufTm", "SqNum", "TrgOps",
    "IntgPd", "GI",
];

#[derive(Debug)]
struct Runtime {
    enabled: HashMap<String, Arc<ServerAssociation>>,
    seq_num: u32,
    last_snap: Vec<Value>,
    last_intg: Instant,
}

/// The manager's per-RCB runtime state.
pub struct RcbState {
    cfg: Mutex<ReportControl>,
    rt: Mutex<Runtime>,
}

impl std::fmt::Debug for RcbState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RcbState")
            .field("cfg", &*self.cfg.lock().expect("rcb lock poisoned"))
            .field(
                "enabled",
                &self.rt.lock().expect("rcb lock poisoned").enabled.len(),
            )
            .finish()
    }
}

impl RcbState {
    fn new(cfg: ReportControl) -> Self {
        Self {
            cfg: Mutex::new(cfg),
            rt: Mutex::new(Runtime {
                enabled: HashMap::new(),
                seq_num: 0,
                last_snap: Vec::new(),
                last_intg: Instant::now(),
            }),
        }
    }

    /// A copy of the configuration.
    pub fn config(&self) -> ReportControl {
        self.cfg.lock().expect("rcb lock poisoned").clone()
    }

    /// Mutates the configuration under its lock.
    pub fn update_config(&self, f: impl FnOnce(&mut ReportControl)) {
        f(&mut self.cfg.lock().expect("rcb lock poisoned"));
    }

    /// The current sequence number.
    pub fn seq_num(&self) -> u32 {
        self.rt.lock().expect("rcb lock poisoned").seq_num
    }

    /// Adds an association and primes the change baseline (Go `enable`).
    pub fn enable(&self, assoc: &Arc<ServerAssociation>) {
        let snap = self.snapshot();
        let mut rt = self.rt.lock().expect("rcb lock poisoned");
        rt.enabled.insert(assoc.identity(), Arc::clone(assoc));
        rt.last_snap = snap;
        rt.last_intg = Instant::now();
    }

    /// Removes an association (Go `disable`).
    pub fn disable(&self, assoc: &ServerAssociation) {
        self.rt
            .lock()
            .expect("rcb lock poisoned")
            .enabled
            .remove(&assoc.identity());
    }

    /// Reports whether the association has the RCB enabled (Go `enabledFor`).
    pub fn enabled_for(&self, assoc: &ServerAssociation) -> bool {
        self.rt
            .lock()
            .expect("rcb lock poisoned")
            .enabled
            .contains_key(&assoc.identity())
    }

    fn snapshot(&self) -> Vec<Value> {
        self.cfg
            .lock()
            .expect("rcb lock poisoned")
            .data_set
            .as_ref()
            .map(|ds| ds.values())
            .unwrap_or_default()
    }

    /// Forces an immediate full report to one association
    /// (Go `generalInterrogation`).
    pub fn general_interrogation(&self, assoc: &ServerAssociation) {
        let cfg = self.config();
        let values = cfg
            .data_set
            .as_ref()
            .map(|ds| ds.values())
            .unwrap_or_default();
        let incl = vec![true; values.len()];
        let seq = {
            let mut rt = self.rt.lock().expect("rcb lock poisoned");
            rt.seq_num = rt.seq_num.wrapping_add(1);
            rt.last_snap = values.clone();
            rt.seq_num
        };
        let rep = build_report(&cfg, seq, &incl, reason::GI);
        assoc.push(build_information_report(&rep));
    }
}

/// Scans registered RCBs and pushes information reports to enabled
/// associations.
#[derive(Debug, Default)]
pub struct ReportManager {
    rcbs: Mutex<HashMap<String, Arc<RcbState>>>,
}

impl ReportManager {
    /// Creates an empty manager (Go `newReportManager`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an RCB (Go `add`).
    pub fn add(&self, mut rc: ReportControl) -> Arc<RcbState> {
        rc.apply_defaults();
        let key = rc.reference();
        let state = Arc::new(RcbState::new(rc));
        self.rcbs
            .lock()
            .expect("report manager lock poisoned")
            .insert(key, Arc::clone(&state));
        state
    }

    /// Returns the configurations of the RCBs hosted by a domain
    /// (Go `forDomain`).
    pub fn for_domain(&self, domain: &str) -> Vec<ReportControl> {
        let mut out: Vec<ReportControl> = self
            .rcbs
            .lock()
            .expect("report manager lock poisoned")
            .values()
            .map(|st| st.config())
            .filter(|c| c.domain == domain)
            .collect();
        // The Go map iteration order was random; sorting makes browsing and
        // enumeration deterministic.
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Resolves an RCB by domain and an item that begins with the RCB name,
    /// returning the state and the trailing attribute, e.g. `RptEna` or `GI`
    /// (Go `lookup`).
    pub fn lookup(&self, domain: &str, item: &str) -> Option<(Arc<RcbState>, String)> {
        let rcbs = self.rcbs.lock().expect("report manager lock poisoned");
        for st in rcbs.values() {
            let cfg = st.config();
            if cfg.domain != domain {
                continue;
            }
            if item == cfg.name {
                return Some((Arc::clone(st), String::new()));
            }
            if let Some(rest) = item.strip_prefix(&format!("{}$", cfg.name)) {
                return Some((Arc::clone(st), rest.to_string()));
            }
        }
        None
    }

    /// Drops an association from every RCB, on disconnect
    /// (Go `removeAssoc`).
    pub fn remove_assoc(&self, assoc: &ServerAssociation) {
        for st in self
            .rcbs
            .lock()
            .expect("report manager lock poisoned")
            .values()
        {
            st.disable(assoc);
        }
    }

    /// Returns every registered RCB state.
    fn states(&self) -> Vec<Arc<RcbState>> {
        self.rcbs
            .lock()
            .expect("report manager lock poisoned")
            .values()
            .cloned()
            .collect()
    }

    /// Drives the scan loop until `cancel` is triggered (Go `run`).
    pub async fn run(&self, cancel: CancellationToken) {
        let mut ticker = tokio::time::interval(SCAN_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = ticker.tick() => self.scan(),
            }
        }
    }

    /// One scan pass (Go `scan`).
    pub fn scan(&self) {
        for st in self.states() {
            let cfg = st.config();
            let (pdu, assocs) = {
                let mut rt = st.rt.lock().expect("rcb lock poisoned");
                if rt.enabled.is_empty() {
                    continue;
                }
                let now = Instant::now();
                let cur = cfg
                    .data_set
                    .as_ref()
                    .map(|ds| ds.values())
                    .unwrap_or_default();

                let mut incl = Vec::with_capacity(cur.len());
                let mut changed = false;
                for (i, v) in cur.iter().enumerate() {
                    let c = match rt.last_snap.get(i) {
                        Some(prev) => value_changed(prev, v),
                        None => false, // a member the baseline did not cover
                    };
                    incl.push(c);
                    changed |= c;
                }

                let integrity = !cfg.integrity_period.is_zero()
                    && now.duration_since(rt.last_intg) >= cfg.integrity_period;
                let mut why = reason::DATA_CHANGE;
                if integrity {
                    incl.iter_mut().for_each(|b| *b = true);
                    changed = true;
                    why = reason::INTEGRITY;
                    rt.last_intg = now;
                }
                rt.last_snap = cur;

                if !changed
                    || (why == reason::DATA_CHANGE && cfg.trg_ops & reason::DATA_CHANGE == 0)
                {
                    continue;
                }
                rt.seq_num = rt.seq_num.wrapping_add(1);
                let rep = build_report(&cfg, rt.seq_num, &incl, why);
                let assocs: Vec<Arc<ServerAssociation>> = rt.enabled.values().cloned().collect();
                (build_information_report(&rep), assocs)
            };
            for a in assocs {
                a.push(pdu.clone());
            }
        }
    }
}

/// Reports whether a dataset member's value changed.
///
/// The Go code compared `fmt.Sprintf("%v", v)` of each member, which made two
/// NaNs compare equal. Comparing values directly is cheaper, but IEEE-754 says
/// `NaN != NaN`, which would report a change on every scan for a float that is
/// NaN; NaN is therefore treated as equal to NaN here, as the Go behaviour was.
fn value_changed(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Float32(x), Value::Float32(y)) if x.is_nan() && y.is_nan() => false,
        (Value::Float64(x), Value::Float64(y)) if x.is_nan() && y.is_nan() => false,
        (Value::Structure(x), Value::Structure(y)) | (Value::Array(x), Value::Array(y)) => {
            x.len() != y.len() || x.iter().zip(y).any(|(p, q)| value_changed(p, q))
        }
        _ => a != b,
    }
}

/// Assembles a report from the dataset given an inclusion vector
/// (Go `buildReport`).
pub fn build_report(cfg: &ReportControl, seq: u32, incl: &[bool], why: u8) -> Report {
    let values = cfg
        .data_set
        .as_ref()
        .map(|ds| ds.values())
        .unwrap_or_default();
    let entries = cfg
        .data_set
        .as_ref()
        .map(|ds| ds.entries())
        .unwrap_or_default();

    let mut opt_flds =
        cfg.opt_flds | opt::SEQ_NUM | opt::TIME_STAMP | opt::REASON | opt::DATA_SET | opt::CONF_REV;
    opt_flds &= !opt::SEGMENTATION; // reports are never segmented here

    let mut rep = Report {
        rpt_id: cfg.rpt_id.clone(),
        opt_flds,
        seq_num: seq,
        time_of_entry: Timestamp::now(),
        data_set: cfg.data_set_ref(),
        conf_rev: cfg.conf_rev,
        inclusion: incl.to_vec(),
        ..Default::default()
    };
    if cfg.buffered() {
        rep.opt_flds |= opt::ENTRY_ID;
        rep.entry_id = vec![
            0,
            0,
            0,
            0,
            (seq >> 24) as u8,
            (seq >> 16) as u8,
            (seq >> 8) as u8,
            seq as u8,
        ];
    }
    let want_refs = rep.opt_flds & opt::DATA_REF != 0;
    for (i, included) in incl.iter().enumerate() {
        if !included {
            continue;
        }
        if let Some(v) = values.get(i) {
            rep.values.push(v.clone());
            rep.reasons.push(why);
            if want_refs {
                if let Some(e) = entries.get(i) {
                    rep.data_refs.push(e.reference.clone());
                }
            }
        }
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdu::Envelope;
    use crate::report::parse_report_fields;
    use crate::report::split_information_report;
    use iec61850_model::{cdc, LogicalDevice, LogicalNode, Server};
    use tokio::sync::mpsc;

    fn model() -> Arc<Server> {
        let srv = Server::new("IED1");
        let mmxu = LogicalNode::new("MMXU1", "MMXU").with_do(cdc::mv("Hz", 50.0));
        let xcbr = LogicalNode::new("XCBR1", "XCBR").with_do(cdc::dpc("Pos", 2));
        srv.add_logical_device(LogicalDevice::new("SENSORS").with_ln(mmxu).with_ln(xcbr));
        srv
    }

    fn rcb(srv: &Server, name: &str) -> ReportControl {
        let ds = DataSet::from_refs(
            "AnalogValues",
            srv,
            &["SENSORS/MMXU1.Hz.mag.f", "SENSORS/XCBR1.Pos.stVal"],
        );
        ReportControl::new("SENSORS", name, ds).with_conf_rev(1)
    }

    fn association() -> (Arc<ServerAssociation>, mpsc::UnboundedReceiver<Vec<u8>>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let assoc = Arc::new(ServerAssociation::with_push(
            Arc::new(iec61850_security::Association::new(
                "127.0.0.1:1",
                "client",
                false,
            )),
            tx,
        ));
        (assoc, rx)
    }

    #[test]
    fn defaults_are_applied() {
        let srv = model();
        let mgr = ReportManager::new();
        let st = mgr.add(ReportControl {
            buf_time: Duration::ZERO,
            trg_ops: 0,
            ..rcb(&srv, "LLN0$BR$brcb01")
        });
        let cfg = st.config();
        assert_eq!(cfg.buf_time, DEFAULT_BUF_TIME);
        assert_eq!(cfg.trg_ops, reason::DATA_CHANGE | reason::GI);
        assert_eq!(cfg.rpt_id, "SENSORS/LLN0$BR$brcb01");
        assert!(cfg.buffered());
        assert_eq!(cfg.data_set_ref(), "SENSORS/LLN0$AnalogValues");
    }

    #[test]
    fn unbuffered_rcb_is_not_buffered() {
        let srv = model();
        let cfg = rcb(&srv, "LLN0$RP$urcb01");
        assert!(!cfg.buffered());
    }

    #[test]
    fn lookup_splits_the_attribute() {
        let srv = model();
        let mgr = ReportManager::new();
        mgr.add(rcb(&srv, "LLN0$BR$brcb01"));

        let (_, attr) = mgr.lookup("SENSORS", "LLN0$BR$brcb01").expect("whole RCB");
        assert_eq!(attr, "");
        let (_, attr) = mgr
            .lookup("SENSORS", "LLN0$BR$brcb01$RptEna")
            .expect("attribute");
        assert_eq!(attr, "RptEna");
        assert!(mgr.lookup("OTHER", "LLN0$BR$brcb01").is_none());
        assert!(mgr.lookup("SENSORS", "LLN0$BR$nope").is_none());
    }

    #[test]
    fn scan_reports_only_changed_members() {
        let srv = model();
        let mgr = ReportManager::new();
        let st = mgr.add(rcb(&srv, "LLN0$BR$brcb01"));
        let (assoc, mut rx) = association();

        // Nothing is sent before anyone enables the RCB.
        mgr.scan();
        assert!(rx.try_recv().is_err());

        st.enable(&assoc);
        mgr.scan();
        assert!(rx.try_recv().is_err(), "no change, no report");

        srv.write("SENSORS/MMXU1.Hz.mag.f", 49.5f32).unwrap();
        mgr.scan();
        let pdu = rx.try_recv().expect("a report after a change");
        let env = Envelope::decode(&pdu).unwrap();
        let (names, fields) = split_information_report(&env.raw).unwrap();
        assert_eq!(names, vec!["RPT".to_string()]);
        let rep = parse_report_fields(&fields).unwrap();
        assert_eq!(rep.inclusion, vec![true, false]);
        assert_eq!(rep.values, vec![Value::Float32(49.5)]);
        assert_eq!(rep.reasons, vec![reason::DATA_CHANGE]);
        assert_eq!(rep.seq_num, 1);
        assert_eq!(rep.conf_rev, 1);
        assert!(rep.has(opt::ENTRY_ID), "a BRCB carries an EntryID");

        // A second scan with no further change is silent.
        mgr.scan();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn integrity_period_reports_everything() {
        let srv = model();
        let mgr = ReportManager::new();
        let st =
            mgr.add(rcb(&srv, "LLN0$RP$urcb01").with_integrity_period(Duration::from_nanos(1)));
        let (assoc, mut rx) = association();
        st.enable(&assoc);
        std::thread::sleep(Duration::from_millis(2));
        mgr.scan();
        let pdu = rx.try_recv().expect("an integrity report");
        let env = Envelope::decode(&pdu).unwrap();
        let (_, fields) = split_information_report(&env.raw).unwrap();
        let rep = parse_report_fields(&fields).unwrap();
        assert_eq!(rep.inclusion, vec![true, true]);
        assert_eq!(rep.reasons, vec![reason::INTEGRITY, reason::INTEGRITY]);
        assert_eq!(rep.values.len(), 2);
    }

    #[test]
    fn data_change_trigger_can_be_disabled() {
        let srv = model();
        let mgr = ReportManager::new();
        let st = mgr.add(rcb(&srv, "LLN0$RP$urcb01").with_trg_ops(reason::GI));
        let (assoc, mut rx) = association();
        st.enable(&assoc);
        srv.write("SENSORS/MMXU1.Hz.mag.f", 48.0f32).unwrap();
        mgr.scan();
        assert!(rx.try_recv().is_err(), "dchg is not among TrgOps");
    }

    #[test]
    fn general_interrogation_sends_everything() {
        let srv = model();
        let mgr = ReportManager::new();
        let st = mgr.add(rcb(&srv, "LLN0$BR$brcb01").with_opt_flds(opt::DATA_REF));
        let (assoc, mut rx) = association();
        st.enable(&assoc);
        st.general_interrogation(&assoc);
        let pdu = rx.try_recv().expect("a GI report");
        let env = Envelope::decode(&pdu).unwrap();
        let (_, fields) = split_information_report(&env.raw).unwrap();
        let rep = parse_report_fields(&fields).unwrap();
        assert_eq!(rep.inclusion, vec![true, true]);
        assert_eq!(rep.reasons, vec![reason::GI, reason::GI]);
        assert_eq!(
            rep.data_refs,
            vec![
                "SENSORS/MMXU1.Hz.mag.f".to_string(),
                "SENSORS/XCBR1.Pos.stVal".to_string()
            ]
        );
    }

    #[test]
    fn disable_and_remove_stop_reports() {
        let srv = model();
        let mgr = ReportManager::new();
        let st = mgr.add(rcb(&srv, "LLN0$RP$urcb01"));
        let (assoc, mut rx) = association();

        st.enable(&assoc);
        assert!(st.enabled_for(&assoc));
        st.disable(&assoc);
        assert!(!st.enabled_for(&assoc));
        srv.write("SENSORS/MMXU1.Hz.mag.f", 47.0f32).unwrap();
        mgr.scan();
        assert!(rx.try_recv().is_err());

        st.enable(&assoc);
        mgr.remove_assoc(&assoc);
        srv.write("SENSORS/MMXU1.Hz.mag.f", 46.0f32).unwrap();
        mgr.scan();
        assert!(rx.try_recv().is_err(), "a removed association gets nothing");
    }

    #[test]
    fn nan_is_not_reported_as_a_change() {
        let a = Value::Float32(f32::NAN);
        let b = Value::Float32(f32::NAN);
        assert!(!value_changed(&a, &b));
        assert!(value_changed(&Value::Float32(1.0), &Value::Float32(2.0)));
        assert!(!value_changed(&Value::Int(1), &Value::Int(1)));
        // Nested structures compare member by member.
        assert!(!value_changed(
            &Value::Structure(vec![Value::Float64(f64::NAN)]),
            &Value::Structure(vec![Value::Float64(f64::NAN)])
        ));
        assert!(value_changed(
            &Value::Structure(vec![Value::Int(1)]),
            &Value::Structure(vec![Value::Int(2)])
        ));
    }

    #[tokio::test]
    async fn run_scans_until_cancelled() {
        let srv = model();
        let mgr = Arc::new(ReportManager::new());
        let st = mgr.add(rcb(&srv, "LLN0$RP$urcb01"));
        let (assoc, mut rx) = association();
        st.enable(&assoc);

        let cancel = CancellationToken::new();
        let task = {
            let m = Arc::clone(&mgr);
            let c = cancel.clone();
            tokio::spawn(async move { m.run(c).await })
        };
        srv.write("SENSORS/MMXU1.Hz.mag.f", 45.0f32).unwrap();
        let pdu = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("a report should arrive")
            .unwrap();
        assert!(!pdu.is_empty());
        cancel.cancel();
        task.await.unwrap();
    }

    #[test]
    fn for_domain_is_sorted_and_filtered() {
        let srv = model();
        let mgr = ReportManager::new();
        mgr.add(rcb(&srv, "LLN0$RP$urcb02"));
        mgr.add(rcb(&srv, "LLN0$BR$brcb01"));
        let names: Vec<String> = mgr
            .for_domain("SENSORS")
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(
            names,
            vec!["LLN0$BR$brcb01".to_string(), "LLN0$RP$urcb02".to_string()]
        );
        assert!(mgr.for_domain("OTHER").is_empty());
    }
}
