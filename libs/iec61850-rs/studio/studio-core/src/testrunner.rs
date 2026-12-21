//! Automated test plans run against a device: read with comparisons, write,
//! control sequences, reporting, and waiting for a matching report.
//!
//! Ported from `studio/testrunner.go`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::TryRecvError;
use tokio_util::sync::CancellationToken;

use crate::client::{Conn, ControlReq, ItemRef, ReportEvent};
use crate::state::Studio;
use crate::values::{last_name, JValue};
use crate::StudioError;

/// One step of a test scenario (Go `TestStep`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TestStep {
    /// `read`, `write`, `control`, `wait`, `enable-report`, `disable-report`,
    /// `gi`, `expect-report` or `discover`.
    pub r#type: String,
    /// The logical device.
    pub domain: String,
    /// The item or control object.
    pub item: String,
    /// How to parse `value`.
    #[serde(rename = "valueKind")]
    pub value_kind: String,
    /// The value to write or control with.
    pub value: String,
    /// For `read`: `==`, `!=`, `>`, `<`, `>=`, `<=`, `contains`, `exists`,
    /// `absent` or `range`.
    pub op: String,
    /// What the read should match.
    pub expect: String,
    /// A numeric tolerance, or the upper bound of a range.
    pub tol: String,
    /// The control mode.
    pub mode: String,
    /// Originator category.
    #[serde(rename = "orCat")]
    pub or_cat: i32,
    /// Originator identity.
    #[serde(rename = "orIdent")]
    pub or_ident: String,
    /// Control sequence number.
    #[serde(rename = "ctlNum")]
    pub ctl_num: u8,
    /// Whether the command is a test.
    pub test: bool,
    /// Request the interlock check.
    pub interlock: bool,
    /// Request the synchro check.
    pub synchro: bool,
    /// `success` (the default), a cause name, or `fail`.
    #[serde(rename = "expectCause")]
    pub expect_cause: String,
    /// How long to wait, for `wait`.
    pub ms: u64,
    /// How long to wait for a report, in milliseconds.
    #[serde(rename = "timeoutMs")]
    pub timeout_ms: u64,
    /// A member reference or value the report must carry.
    pub contains: String,
    /// A note shown before the step's description.
    pub note: String,
}

/// A named sequence of steps (Go `TestPlan`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TestPlan {
    /// Its name.
    pub name: String,
    /// Which device it targets, for the report.
    pub device: String,
    /// Stop at the first failure.
    pub stop_on_fail: bool,
    /// How many times to run the whole plan.
    pub repeat: u32,
    /// Its steps.
    pub steps: Vec<TestStep>,
}

/// The outcome of one executed step (Go `StepResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StepResult {
    /// Which run it belongs to.
    pub run: u32,
    /// Its position in the plan, from 1.
    pub index: usize,
    /// The step's type.
    pub r#type: String,
    /// What the step did, for display.
    pub desc: String,
    /// `pass`, `fail`, `error`, `skip` or `info`.
    pub status: String,
    /// What happened.
    pub detail: String,
    /// How long it took, in milliseconds.
    pub ms: u64,
}

/// The outcome of a whole plan (Go `TestReport`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TestReport {
    /// The plan's name.
    pub plan: String,
    /// The device it ran against.
    pub device: String,
    /// Which association was used.
    pub conn_id: String,
    /// The address it ran against.
    pub addr: String,
    /// When it started.
    pub started: String,
    /// How long it took, in milliseconds.
    #[serde(rename = "durationMs")]
    pub duration: u64,
    /// How many steps passed.
    pub passed: u32,
    /// How many steps failed.
    pub failed: u32,
    /// How many steps errored.
    pub errors: u32,
    /// Every step's outcome.
    pub results: Vec<StepResult>,
    /// Whether the run was cut short.
    pub aborted: bool,
}

/// How long a step waits for a report when the plan does not say.
const DEFAULT_REPORT_TIMEOUT: Duration = Duration::from_secs(5);

impl Studio {
    /// Aborts the running test plan (Go `StopTest`).
    pub fn stop_test(&self) {
        if let Some(c) = self.test_cancel.lock().expect("test lock poisoned").take() {
            c.cancel();
        }
    }

    /// Runs a test plan against an association, emitting a `test-step` event
    /// as each step finishes (Go `RunTest`).
    pub async fn run_test(
        self: &Arc<Self>,
        conn_id: &str,
        plan: TestPlan,
    ) -> Result<TestReport, StudioError> {
        let conn = self.conn(conn_id)?;
        let cancel = {
            let mut slot = self.test_cancel.lock().expect("test lock poisoned");
            if slot.is_some() {
                return Err(StudioError::Message("sebuah test sedang berjalan".into()));
            }
            let c = CancellationToken::new();
            *slot = Some(c.clone());
            c
        };
        // Whatever happens, the next plan must be able to start.
        let _guard = TestGuard {
            app: Arc::clone(self),
        };

        let mut report = TestReport {
            plan: plan.name.clone(),
            device: plan.device.clone(),
            conn_id: conn_id.to_string(),
            addr: conn.addr().to_string(),
            started: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            ..Default::default()
        };
        let start = Instant::now();
        let runs = plan.repeat.max(1);
        self.log(
            "info",
            "test",
            format!(
                "Mulai test \"{}\" ({} langkah × {runs}) terhadap {}",
                plan.name,
                plan.steps.len(),
                conn.addr()
            ),
        );

        // One report listener serves every expect-report step of the run.
        let mut reports = conn.subscribe();

        'outer: for run in 1..=runs {
            for (i, step) in plan.steps.iter().enumerate() {
                if cancel.is_cancelled() {
                    report.aborted = true;
                    break 'outer;
                }
                // A step that triggers reports drains the stale ones first, so
                // a later expect-report waits for its own.
                if step.r#type == "enable-report" || step.r#type == "gi" {
                    drain(&mut reports);
                }
                let mut r = self.run_step(&conn, step, &mut reports, &cancel).await;
                r.run = run;
                r.index = i + 1;
                r.r#type = step.r#type.clone();
                match r.status.as_str() {
                    "pass" => report.passed += 1,
                    "fail" => report.failed += 1,
                    "error" => report.errors += 1,
                    _ => {}
                }
                self.emit("test-step", serde_json::to_value(&r).unwrap_or_default());
                let level = match r.status.as_str() {
                    "pass" => "ok",
                    "fail" | "error" => "error",
                    _ => "info",
                };
                self.log(
                    level,
                    "test",
                    format!(
                        "[{run}.{}] {} — {} {}",
                        i + 1,
                        r.desc,
                        r.status.to_uppercase(),
                        r.detail
                    ),
                );
                let fatal = r.status == "fail" || r.status == "error";
                report.results.push(r);
                if plan.stop_on_fail && fatal {
                    report.aborted = true;
                    break 'outer;
                }
            }
        }
        report.duration = start.elapsed().as_millis() as u64;
        self.log(
            if report.failed + report.errors == 0 {
                "ok"
            } else {
                "warn"
            },
            "test",
            format!(
                "Test \"{}\" selesai: {} lulus, {} gagal, {} error ({} ms)",
                plan.name, report.passed, report.failed, report.errors, report.duration
            ),
        );
        Ok(report)
    }

    /// Runs one step (Go `runStep`).
    async fn run_step(
        &self,
        conn: &Arc<Conn>,
        step: &TestStep,
        reports: &mut tokio::sync::broadcast::Receiver<ReportEvent>,
        cancel: &CancellationToken,
    ) -> StepResult {
        let t0 = Instant::now();
        let mut r = StepResult::default();
        let reference = format!("{}/{}", step.domain, step.item);

        match step.r#type.as_str() {
            "wait" => {
                r.desc = format!("Tunggu {} ms", step.ms);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(step.ms)) => {}
                    _ = cancel.cancelled() => {}
                }
                r.status = "info".into();
            }
            "discover" => {
                r.desc = "Discovery model (GetNameList)".into();
                match self.discover(conn.id()).await {
                    Err(e) => {
                        r.status = "error".into();
                        r.detail = e.to_string();
                    }
                    Ok(m) => {
                        r.status = "pass".into();
                        r.detail = format!("{} LD, {} variabel", m.domains.len(), m.total);
                        if !step.expect.is_empty()
                            && !m.domains.iter().any(|d| d.name == step.expect)
                        {
                            r.status = "fail".into();
                            r.detail += &format!("; LD {} tidak ditemukan", step.expect);
                        }
                    }
                }
            }
            "read" => {
                let op = if step.op.is_empty() {
                    "exists"
                } else {
                    &step.op
                };
                r.desc = format!("Read {reference} {op} {}", step.expect);
                let refs = vec![ItemRef {
                    domain: step.domain.clone(),
                    item: step.item.clone(),
                }];
                match self.read_many(conn.id(), refs, false).await {
                    Err(e) => {
                        r.status = "error".into();
                        r.detail = e.to_string();
                    }
                    Ok(res) => {
                        let got = &res[0];
                        if !got.ok {
                            if op == "absent" {
                                r.status = "pass".into();
                                r.detail = format!("tidak ada: {}", got.error);
                            } else {
                                r.status = "fail".into();
                                r.detail = format!("read ditolak: {}", got.error);
                            }
                        } else {
                            let (ok, why) = compare(&got.value, op, &step.expect, &step.tol);
                            r.detail = format!("nilai = {}{why}", got.value.display());
                            r.status = if ok { "pass" } else { "fail" }.into();
                        }
                    }
                }
            }
            "write" => {
                r.desc = format!("Write {reference} = {} ({})", step.value, step.value_kind);
                let result = self
                    .write(
                        conn.id(),
                        &step.domain,
                        &step.item,
                        &step.value_kind,
                        &step.value,
                    )
                    .await;
                let expect_fail = step.expect_cause == "fail";
                match (result, expect_fail) {
                    (Err(e), true) => {
                        r.status = "pass".into();
                        r.detail = format!("ditolak sesuai harapan: {e}");
                    }
                    (Err(e), false) => {
                        r.status = "fail".into();
                        r.detail = e.to_string();
                    }
                    (Ok(()), true) => {
                        r.status = "fail".into();
                        r.detail = "write diterima padahal diharapkan ditolak".into();
                    }
                    (Ok(()), false) => {
                        r.status = "pass".into();
                        r.detail = "OK".into();
                    }
                }
            }
            "control" => {
                let mode = if step.mode.is_empty() {
                    "direct"
                } else {
                    &step.mode
                };
                r.desc = format!("Control {mode} {reference} ctlVal={}", step.value);
                let res = self
                    .run_control(
                        conn,
                        ControlReq {
                            conn_id: conn.id().to_string(),
                            domain: step.domain.clone(),
                            item: step.item.clone(),
                            mode: mode.to_string(),
                            value_kind: if step.value_kind.is_empty() {
                                "boolean".into()
                            } else {
                                step.value_kind.clone()
                            },
                            value: step.value.clone(),
                            or_cat: step.or_cat,
                            or_ident: step.or_ident.clone(),
                            ctl_num: step.ctl_num,
                            test: step.test,
                            interlock_check: step.interlock,
                            synchro_check: step.synchro,
                        },
                    )
                    .await;
                let want = if step.expect_cause.trim().is_empty() {
                    "success"
                } else {
                    step.expect_cause.trim()
                };
                r.detail = if res.steps.is_empty() && !res.error.is_empty() {
                    res.error.clone()
                } else {
                    res.steps.join("; ")
                };
                r.status = match want {
                    "success" => if res.ok { "pass" } else { "fail" }.into(),
                    "fail" => if res.ok { "fail" } else { "pass" }.into(),
                    cause => {
                        let matched =
                            !res.ok && (res.cause_text == cause || res.cause.to_string() == cause);
                        r.detail += &format!(" (diharapkan {cause})");
                        if matched { "pass" } else { "fail" }.into()
                    }
                };
            }
            "enable-report" | "disable-report" => {
                let enable = step.r#type == "enable-report";
                r.desc = format!(
                    "{} report {reference}",
                    if enable { "Enable" } else { "Disable" }
                );
                match self
                    .set_report(conn.id(), &step.domain, &step.item, enable)
                    .await
                {
                    Err(e) => {
                        r.status = "fail".into();
                        r.detail = e.to_string();
                    }
                    Ok(()) => {
                        r.status = "pass".into();
                        r.detail = "OK".into();
                    }
                }
            }
            "gi" => {
                r.desc = format!("General Interrogation {reference}");
                match self
                    .general_interrogation(conn.id(), &step.domain, &step.item)
                    .await
                {
                    Err(e) => {
                        r.status = "fail".into();
                        r.detail = e.to_string();
                    }
                    Ok(()) => {
                        r.status = "pass".into();
                        r.detail = "dikirim".into();
                    }
                }
            }
            "expect-report" => {
                let timeout = if step.timeout_ms == 0 {
                    DEFAULT_REPORT_TIMEOUT
                } else {
                    Duration::from_millis(step.timeout_ms)
                };
                r.desc = format!(
                    "Tunggu report {} ≤ {} ms",
                    if step.item.is_empty() {
                        "(apa saja)"
                    } else {
                        &step.item
                    },
                    timeout.as_millis()
                );
                if !step.contains.is_empty() {
                    r.desc += &format!(" berisi \"{}\"", step.contains);
                }
                let deadline = tokio::time::Instant::now() + timeout;
                loop {
                    let received = tokio::select! {
                        _ = cancel.cancelled() => {
                            r.status = "skip".into();
                            r.detail = "dibatalkan".into();
                            break;
                        }
                        _ = tokio::time::sleep_until(deadline) => {
                            r.status = "fail".into();
                            r.detail = "timeout — tidak ada report yang cocok".into();
                            break;
                        }
                        ev = reports.recv() => ev,
                    };
                    let Ok(ev) = received else {
                        // The association closed, or the listener fell behind.
                        continue;
                    };
                    if !step.item.is_empty()
                        && !ev.rpt_id.contains(last_name(&step.item))
                        && !ev.rpt_id.contains(&step.item)
                    {
                        continue;
                    }
                    if !step.contains.is_empty() && !report_contains(&ev, &step.contains) {
                        continue;
                    }
                    r.status = "pass".into();
                    r.detail = format!(
                        "seq={} {}, {} entri, {} ms",
                        ev.seq_num,
                        ev.reasons,
                        ev.entries.len(),
                        t0.elapsed().as_millis()
                    );
                    break;
                }
            }
            other => {
                r.status = "error".into();
                r.detail = format!("tipe langkah tidak dikenal: {other}");
            }
        }

        if !step.note.is_empty() {
            r.desc = format!("{} · {}", step.note, r.desc);
        }
        r.ms = t0.elapsed().as_millis() as u64;
        r
    }

    /// Writes a test report as HTML or JSON (Go `ExportTestReport`).
    pub fn export_test_report(
        &self,
        report: &TestReport,
        format: &str,
    ) -> Result<String, StudioError> {
        let name = format!("test-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
        if format == "json" {
            let json = serde_json::to_string_pretty(report)
                .map_err(|e| StudioError::Message(e.to_string()))?;
            return self.save_text_file(&format!("{name}.json"), &json);
        }
        self.save_text_file(&format!("{name}.html"), &report_html(report))
    }
}

/// Frees the running-test slot when a plan finishes, fails or panics.
///
/// Only one plan runs at a time, which `run_test` enforces by refusing to
/// start while the slot is taken, so clearing it here cannot disturb another
/// run. `stop_test` empties the slot itself, and clearing an empty slot does
/// nothing.
struct TestGuard {
    app: Arc<Studio>,
}

impl Drop for TestGuard {
    fn drop(&mut self) {
        *self.app.test_cancel.lock().expect("test lock poisoned") = None;
    }
}

/// Drops the reports queued so far (Go `drain`).
fn drain(reports: &mut tokio::sync::broadcast::Receiver<ReportEvent>) {
    loop {
        match reports.try_recv() {
            Ok(_) | Err(TryRecvError::Lagged(_)) => continue,
            Err(_) => return,
        }
    }
}

/// Reports whether a report carries the given text in a member reference,
/// value or hint (Go `reportContains`).
fn report_contains(ev: &ReportEvent, needle: &str) -> bool {
    ev.entries.iter().any(|e| {
        e.r#ref.contains(needle) || e.value.text.contains(needle) || e.value.hint.contains(needle)
    })
}

/// Evaluates `got <op> expect`, returning the outcome and a note
/// (Go `compare`).
pub fn compare(got: &JValue, op: &str, expect: &str, tol: &str) -> (bool, String) {
    let expect = expect.trim();
    match op {
        "exists" => return (true, String::new()),
        "contains" => {
            let haystack = format!("{} {}", got.text, got.hint).to_lowercase();
            return (haystack.contains(&expect.to_lowercase()), String::new());
        }
        _ => {}
    }
    let gf = got.as_number();
    let ef: Option<f64> = expect.parse().ok();
    let numeric = gf.is_some() && ef.is_some();
    let t: f64 = tol.trim().parse().unwrap_or(0.0);

    match op {
        "==" | "=" => {
            if numeric {
                return ((gf.unwrap() - ef.unwrap()).abs() <= t, String::new());
            }
            (
                got.text.eq_ignore_ascii_case(expect) || got.hint.eq_ignore_ascii_case(expect),
                String::new(),
            )
        }
        "!=" => {
            if numeric {
                return ((gf.unwrap() - ef.unwrap()).abs() > t, String::new());
            }
            (
                !got.text.eq_ignore_ascii_case(expect) && !got.hint.eq_ignore_ascii_case(expect),
                String::new(),
            )
        }
        ">" | "<" | ">=" | "<=" => {
            if !numeric {
                return (false, " (bukan numerik)".into());
            }
            let (g, e) = (gf.unwrap(), ef.unwrap());
            let ok = match op {
                ">" => g > e,
                "<" => g < e,
                ">=" => g >= e,
                _ => g <= e,
            };
            (ok, String::new())
        }
        // The lower bound is `expect`, the upper bound `tol`.
        "range" => {
            let hi: Option<f64> = tol.trim().parse().ok();
            match (gf, ef, hi) {
                (Some(g), Some(lo), Some(hi)) => {
                    (g >= lo && g <= hi, format!(" (rentang {lo}..{hi})"))
                }
                _ => (false, " (range butuh angka min & max)".into()),
            }
        }
        _ => (false, " (operator tidak dikenal)".into()),
    }
}

/// Renders a test report as a standalone HTML page
/// (Go `ExportTestReport`'s HTML branch).
pub fn report_html(rep: &TestReport) -> String {
    let esc = html_escape::encode_safe;
    let mut b = String::new();
    b.push_str(&format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>Laporan Test {}</title>
<style>body{{font:14px system-ui,sans-serif;margin:32px;color:#1d2733}}h1{{font-size:20px;margin:0 0 4px}}
.meta{{color:#5b6b7c;margin-bottom:16px}}table{{border-collapse:collapse;width:100%}}th,td{{border:1px solid #d5dde5;padding:6px 8px;text-align:left;vertical-align:top}}
th{{background:#eef2f6}}.pass{{color:#0a7d3e;font-weight:600}}.fail,.error{{color:#b42318;font-weight:600}}.sum{{display:flex;gap:24px;margin:12px 0 20px}}
.sum div{{padding:8px 14px;border-radius:6px;background:#f3f6f9}}</style></head><body>"#,
        esc(&rep.plan)
    ));
    b.push_str(&format!(
        "<h1>Laporan Test: {}</h1><div class=meta>Perangkat: {} · Alamat: {} · Mulai: {} · Durasi: {} ms{}</div>",
        esc(&rep.plan),
        esc(&rep.device),
        esc(&rep.addr),
        esc(&rep.started),
        rep.duration,
        if rep.aborted {
            " · <b>DIHENTIKAN</b>"
        } else {
            ""
        }
    ));
    b.push_str(&format!(
        "<div class=sum><div>Lulus: <b>{}</b></div><div>Gagal: <b>{}</b></div><div>Error: <b>{}</b></div></div>",
        rep.passed, rep.failed, rep.errors
    ));
    b.push_str(
        "<table><tr><th>#</th><th>Langkah</th><th>Status</th><th>Detail</th><th>ms</th></tr>",
    );
    for r in &rep.results {
        b.push_str(&format!(
            "<tr><td>{}.{}</td><td>{}</td><td class={}>{}</td><td>{}</td><td>{}</td></tr>",
            r.run,
            r.index,
            esc(&r.desc),
            r.status,
            r.status.to_uppercase(),
            esc(&r.detail),
            r.ms
        ));
    }
    b.push_str("</table><p class=meta>Dibuat oleh IEC 61850 Studio</p></body></html>");
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ConnConfig;
    use crate::host::{with_dialogs, FixedDialogs};
    use crate::values::JValue;
    use iec61850_sim::{Ied, IedConfig};

    fn jv(kind: &str, text: &str, raw: Option<serde_json::Value>, hint: &str) -> JValue {
        JValue {
            kind: kind.into(),
            text: text.into(),
            raw,
            hint: hint.into(),
            ..Default::default()
        }
    }

    #[test]
    fn comparisons_cover_every_operator() {
        let fifty = jv("float", "50.02", Some(50.02.into()), "");
        assert!(compare(&fifty, "exists", "", "").0);
        assert!(compare(&fifty, ">", "50", "").0);
        assert!(!compare(&fifty, "<", "50", "").0);
        assert!(compare(&fifty, ">=", "50.02", "").0);
        assert!(compare(&fifty, "<=", "50.02", "").0);
        // Equality uses the tolerance.
        assert!(!compare(&fifty, "==", "50", "").0);
        assert!(compare(&fifty, "==", "50", "0.1").0);
        assert!(compare(&fifty, "!=", "50", "").0);
        assert!(!compare(&fifty, "!=", "50", "0.1").0);
        // A range needs both bounds.
        assert!(compare(&fifty, "range", "49.5", "50.5").0);
        assert!(!compare(&fifty, "range", "51", "52").0);
        let (ok, why) = compare(&fifty, "range", "49.5", "");
        assert!(!ok);
        assert!(why.contains("min & max"), "{why}");

        // Text compares against both the text and the hint.
        let closed = jv("bit-string", "10", None, "on");
        assert!(compare(&closed, "==", "10", "").0);
        assert!(compare(&closed, "==", "ON", "").0, "the hint is matched");
        assert!(compare(&closed, "contains", "o", "").0);
        assert!(!compare(&closed, "==", "01", "").0);

        // A non-numeric value cannot be ordered.
        let text = jv("visible-string", "abc", None, "");
        let (ok, why) = compare(&text, ">", "1", "");
        assert!(!ok);
        assert!(why.contains("bukan numerik"), "{why}");

        let (ok, why) = compare(&fifty, "~~", "50", "");
        assert!(!ok);
        assert!(why.contains("tidak dikenal"), "{why}");

        // A structure holding one number compares by that number.
        let analogue = JValue {
            kind: "structure".into(),
            text: "{50.0}".into(),
            children: vec![jv("float", "50", Some(50.into()), "")],
            ..Default::default()
        };
        assert!(compare(&analogue, "==", "50", "0.001").0);
    }

    #[test]
    fn the_html_report_escapes_and_summarises() {
        let rep = TestReport {
            plan: "Uji <coba>".into(),
            device: "RTU \"A\"".into(),
            addr: "127.0.0.1:102".into(),
            started: "2026-01-02 03:04:05".into(),
            duration: 1234,
            passed: 2,
            failed: 1,
            errors: 0,
            aborted: true,
            results: vec![
                StepResult {
                    run: 1,
                    index: 1,
                    r#type: "read".into(),
                    desc: "Read A/B > 1".into(),
                    status: "pass".into(),
                    detail: "nilai = 2".into(),
                    ms: 5,
                },
                StepResult {
                    run: 1,
                    index: 2,
                    r#type: "write".into(),
                    desc: "Write <x>".into(),
                    status: "fail".into(),
                    detail: "ditolak & gagal".into(),
                    ms: 7,
                },
            ],
            ..Default::default()
        };
        let html = report_html(&rep);
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("Uji &lt;coba&gt;"), "the title is escaped");
        assert!(html.contains("Write &lt;x&gt;"));
        assert!(html.contains("ditolak &amp; gagal"));
        assert!(html.contains("Lulus: <b>2</b>"));
        assert!(html.contains("DIHENTIKAN"));
        assert!(html.contains("<td class=pass>PASS</td>"));
        assert!(html.contains("<td class=fail>FAIL</td>"));
        assert!(html.ends_with("</body></html>"));
    }

    #[test]
    fn a_report_matches_by_member_reference_value_or_hint() {
        let ev = ReportEvent {
            conn_id: "C1".into(),
            received: String::new(),
            rpt_id: "IED1/LLN0$BR$brcb01".into(),
            data_set: String::new(),
            seq_num: 1,
            time: String::new(),
            conf_rev: 1,
            entry_id: String::new(),
            buf_ovfl: false,
            opt_flds: Vec::new(),
            entries: vec![crate::client::ReportEntry {
                index: 0,
                r#ref: "IED1/XCBR1$ST$Pos$stVal".into(),
                value: jv("bit-string", "10", None, "on"),
                reason: "dchg".into(),
            }],
            reasons: "dchg".into(),
            segment: String::new(),
        };
        assert!(report_contains(&ev, "XCBR1"));
        assert!(report_contains(&ev, "10"));
        assert!(report_contains(&ev, "on"));
        assert!(!report_contains(&ev, "MMXU"));
    }

    /// Starts an IED simulator and an association to it.
    async fn connected() -> (Arc<Studio>, Arc<Ied>, String, CancellationToken) {
        let listener = iec61850_mms::Server::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let port: u16 = addr.rsplit(':').next().unwrap().parse().unwrap();
        drop(listener);
        let bus = iec61850_l2::LoopbackBus::new();
        let ied = Ied::new(
            IedConfig::new("IED1", &addr)
                .with_app_id(0x4001)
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

        let dir = std::env::temp_dir().join(format!("studio-test-report-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = with_dialogs(FixedDialogs {
            open: None,
            save: Some(dir.join("report.html").to_string_lossy().into_owned()),
        });
        app.connect(ConnConfig {
            host: "127.0.0.1".into(),
            port,
            timeout_ms: 3000,
            ..Default::default()
        })
        .await
        .expect("connect");
        (app, ied, "C1".to_string(), cancel)
    }

    #[tokio::test]
    async fn a_plan_runs_every_step_type_against_a_device() {
        let (app, ied, conn_id, cancel) = connected().await;
        let plan = TestPlan {
            name: "Uji IED".into(),
            device: "IED1".into(),
            repeat: 1,
            steps: vec![
                TestStep {
                    r#type: "discover".into(),
                    expect: "IED1".into(),
                    ..Default::default()
                },
                TestStep {
                    r#type: "read".into(),
                    domain: "IED1".into(),
                    item: "MMXU1$MX$Hz$mag$f".into(),
                    op: "range".into(),
                    expect: "49".into(),
                    tol: "51".into(),
                    note: "Frekuensi".into(),
                    ..Default::default()
                },
                TestStep {
                    r#type: "read".into(),
                    domain: "IED1".into(),
                    item: "NOPE$ST$x".into(),
                    op: "absent".into(),
                    ..Default::default()
                },
                TestStep {
                    r#type: "write".into(),
                    domain: "IED1".into(),
                    item: "GGIO1$ST$IntLo$stVal".into(),
                    value_kind: "boolean".into(),
                    value: "true".into(),
                    ..Default::default()
                },
                TestStep {
                    r#type: "enable-report".into(),
                    domain: "IED1".into(),
                    item: "LLN0$BR$brcb01".into(),
                    ..Default::default()
                },
                TestStep {
                    r#type: "gi".into(),
                    domain: "IED1".into(),
                    item: "LLN0$BR$brcb01".into(),
                    ..Default::default()
                },
                TestStep {
                    r#type: "expect-report".into(),
                    item: "brcb01".into(),
                    timeout_ms: 3000,
                    ..Default::default()
                },
                TestStep {
                    r#type: "control".into(),
                    domain: "IED1".into(),
                    item: "XCBR1$CO$Pos".into(),
                    mode: "sbow".into(),
                    value_kind: "boolean".into(),
                    value: "true".into(),
                    or_cat: 3,
                    ctl_num: 1,
                    ..Default::default()
                },
                TestStep {
                    r#type: "control".into(),
                    domain: "IED1".into(),
                    item: "XCBR1$CO$Pos".into(),
                    mode: "direct".into(),
                    value: "false".into(),
                    expect_cause: "fail".into(),
                    ..Default::default()
                },
                TestStep {
                    r#type: "wait".into(),
                    ms: 1,
                    ..Default::default()
                },
                TestStep {
                    r#type: "disable-report".into(),
                    domain: "IED1".into(),
                    item: "LLN0$BR$brcb01".into(),
                    ..Default::default()
                },
                TestStep {
                    r#type: "jalan-jalan".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let rep = app.run_test(&conn_id, plan).await.expect("run");
        assert_eq!(rep.plan, "Uji IED");
        assert_eq!(rep.results.len(), 12);
        assert_eq!(rep.errors, 1, "only the unknown step type errors");
        assert_eq!(rep.failed, 0, "every real step passed: {:#?}", rep.results);
        assert_eq!(rep.passed, 10);
        assert!(!rep.aborted);
        assert!(rep.duration > 0);
        assert!(ied.breaker_closed(), "the control step closed the breaker");

        // The note is prefixed to the description.
        let read = &rep.results[1];
        assert!(read.desc.starts_with("Frekuensi · Read"), "{}", read.desc);
        assert!(read.detail.contains("rentang 49..51"), "{}", read.detail);
        assert_eq!(rep.results[2].status, "pass", "absent matched");
        assert_eq!(rep.results[6].status, "pass", "the report arrived");
        assert!(rep.results[6].detail.contains("entri"));
        assert_eq!(rep.results[9].status, "info", "a wait is informational");
        assert!(rep.results[11].detail.contains("tidak dikenal"));

        // Exporting writes both formats to the chosen path.
        let html = app.export_test_report(&rep, "html").expect("html");
        assert!(!html.is_empty());
        assert!(std::fs::read_to_string(&html).unwrap().contains("Uji IED"));
        let json = app.export_test_report(&rep, "json").expect("json");
        let text = std::fs::read_to_string(&json).unwrap();
        let back: TestReport = serde_json::from_str(&text).expect("the JSON parses");
        assert_eq!(back.results.len(), rep.results.len());

        cancel.cancel();
    }

    #[tokio::test]
    async fn stop_on_fail_cuts_the_run_short() {
        let (app, _ied, conn_id, cancel) = connected().await;
        let plan = TestPlan {
            name: "Gagal cepat".into(),
            stop_on_fail: true,
            repeat: 3,
            steps: vec![
                TestStep {
                    r#type: "read".into(),
                    domain: "IED1".into(),
                    item: "MMXU1$MX$Hz$mag$f".into(),
                    op: "<".into(),
                    expect: "10".into(),
                    ..Default::default()
                },
                TestStep {
                    r#type: "wait".into(),
                    ms: 1,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let rep = app.run_test(&conn_id, plan).await.expect("run");
        assert_eq!(rep.results.len(), 1, "it stopped at the first failure");
        assert_eq!(rep.failed, 1);
        assert!(rep.aborted);
        cancel.cancel();
    }

    #[tokio::test]
    async fn a_plan_repeats_and_only_one_runs_at_a_time() {
        let (app, _ied, conn_id, cancel) = connected().await;
        let plan = TestPlan {
            name: "Ulang".into(),
            repeat: 3,
            steps: vec![TestStep {
                r#type: "read".into(),
                domain: "IED1".into(),
                item: "MMXU1$MX$Hz$mag$f".into(),
                op: "exists".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let rep = app.run_test(&conn_id, plan.clone()).await.expect("run");
        assert_eq!(rep.results.len(), 3);
        assert_eq!(rep.passed, 3);
        assert_eq!(rep.results[2].run, 3);

        // The slot is free again, so a second plan can start.
        assert!(app.run_test(&conn_id, plan).await.is_ok());

        // An unknown association is reported.
        assert!(app.run_test("C9", TestPlan::default()).await.is_err());
        cancel.cancel();
    }

    #[tokio::test]
    async fn a_missing_report_times_out_rather_than_hanging() {
        let (app, _ied, conn_id, cancel) = connected().await;
        let plan = TestPlan {
            name: "Tanpa report".into(),
            steps: vec![TestStep {
                r#type: "expect-report".into(),
                item: "tidak-ada".into(),
                timeout_ms: 150,
                ..Default::default()
            }],
            ..Default::default()
        };
        let rep = app.run_test(&conn_id, plan).await.expect("run");
        assert_eq!(rep.failed, 1);
        assert!(rep.results[0].detail.contains("timeout"));
        assert!(
            rep.results[0].ms >= 140,
            "it waited: {} ms",
            rep.results[0].ms
        );
        cancel.cancel();
    }
}
