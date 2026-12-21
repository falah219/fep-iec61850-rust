//! The GOOSE monitor, which captures and supervises publications, and the
//! GOOSE publisher, which drives subscribing IEDs under test.
//!
//! Ported from `studio/goose.go`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iec61850_goose::{Frame, Pdu, Publisher, PublisherConfig, DEFAULT_DST_MAC, ETHER_TYPE};
use iec61850_l2::{RawTransport, SharedTransport, Transport, UdpTransport};
use iec61850_model::{BitString, Quality, Timestamp, Validity, Value};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::state::Studio;
use crate::values::{parse_value, plain_to_jvalue, JValue};
use crate::StudioError;

/// The monitor's view of one GOOSE publication (Go `GooseStream`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GooseStream {
    /// Identifies the stream: APPID, control block and source MAC.
    pub key: String,
    /// The control block reference.
    #[serde(rename = "goCbRef")]
    pub gocb_ref: String,
    /// The application identifier.
    #[serde(rename = "goId")]
    pub go_id: String,
    /// The dataset reference.
    pub data_set: String,
    /// The APPID, as hex.
    pub app_id: String,
    /// The source MAC.
    pub src: String,
    /// The destination MAC.
    pub dst: String,
    /// The VLAN identifier and priority, or `-`.
    pub vlan: String,
    /// The state number.
    pub st_num: u32,
    /// The sequence number.
    pub sq_num: u32,
    /// `timeAllowedToLive`, in milliseconds.
    pub tal: u32,
    /// The configuration revision.
    pub conf_rev: u32,
    /// Whether the publication is a test.
    pub test: bool,
    /// Whether the publisher needs commissioning.
    pub nds_com: bool,
    /// How many dataset members it carries.
    pub entries: u32,
    /// The published values.
    pub values: Vec<JValue>,
    /// The publication's own timestamp.
    pub t: String,
    /// When the last frame arrived, as local time.
    pub last_seen: String,
    /// How many frames arrived.
    pub frames: u64,
    /// How many state changes were seen.
    pub st_changes: u64,
    /// How many sequence gaps were seen.
    pub sq_gaps: u64,
    /// Whether the publisher is currently silent.
    pub expired: bool,
    /// How many times it went silent.
    pub expiries: u64,
    /// When the last frame arrived, for the supervision timer.
    #[serde(skip)]
    last_seen_at: Option<Instant>,
}

/// Renders a MAC address the way the UI shows it (Go `macStr`).
pub fn mac_str(m: &[u8; 6]) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        m[0], m[1], m[2], m[3], m[4], m[5]
    )
}

/// How often the monitor checks `timeAllowedToLive` and pushes a snapshot.
const PUBLISH_INTERVAL: Duration = Duration::from_millis(250);

/// A running GOOSE capture (Go `gooseMonitor`).
pub struct GooseMonitor {
    transport: SharedTransport,
    cancel: CancellationToken,
    /// Which transport mode is in use.
    pub mode: String,
    streams: Mutex<BTreeMap<String, GooseStream>>,
    dirty: AtomicBool,
}

impl std::fmt::Debug for GooseMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GooseMonitor")
            .field("mode", &self.mode)
            .field("streams", &self.snapshot().len())
            .finish()
    }
}

impl GooseMonitor {
    /// The streams seen so far, sorted by key (Go `snapshot`).
    pub fn snapshot(&self) -> Vec<GooseStream> {
        self.streams
            .lock()
            .expect("streams lock poisoned")
            .values()
            .cloned()
            .collect()
    }

    /// Resets the statistics (Go `ClearGooseStreams`).
    pub fn clear(&self) {
        self.streams.lock().expect("streams lock poisoned").clear();
        self.dirty.store(true, Ordering::Release);
    }

    /// Folds one captured frame into the stream statistics
    /// (Go `ingest`).
    pub fn ingest(&self, app: &Studio, frame: &Frame, pdu: &Pdu) {
        let key = format!(
            "{:04X}|{}|{}",
            frame.app_id,
            pdu.gocb_ref,
            mac_str(&frame.src_mac)
        );
        let mut streams = self.streams.lock().expect("streams lock poisoned");
        let known = streams.contains_key(&key);
        let s = streams.entry(key.clone()).or_insert_with(|| GooseStream {
            key: key.clone(),
            ..Default::default()
        });

        if !known {
            app.log(
                "rx",
                "goose",
                format!(
                    "Stream baru: {} (APPID 0x{:04X}, src {})",
                    pdu.gocb_ref,
                    frame.app_id,
                    mac_str(&frame.src_mac)
                ),
            );
        } else if pdu.st_num != s.st_num {
            s.st_changes += 1;
            let vals: Vec<String> = pdu.values.iter().map(|v| plain_to_jvalue(v).text).collect();
            app.log(
                "rx",
                "goose",
                format!(
                    "{} stNum {}→{}: {}",
                    pdu.gocb_ref,
                    s.st_num,
                    pdu.st_num,
                    vals.join(" | ")
                ),
            );
        } else if pdu.sq_num != s.sq_num + 1 && !(pdu.sq_num == 0 && s.sq_num == 0) {
            s.sq_gaps += 1;
        }
        if s.expired {
            app.log("ok", "goose", format!("{} kembali diterima", pdu.gocb_ref));
        }

        s.gocb_ref = pdu.gocb_ref.clone();
        s.go_id = pdu.go_id.clone();
        s.data_set = pdu.data_set.clone();
        s.app_id = format!("0x{:04X}", frame.app_id);
        s.src = mac_str(&frame.src_mac);
        s.dst = mac_str(&frame.dst_mac);
        s.vlan = if frame.vlan_id != 0 || frame.vlan_priority != 0 {
            format!("{} / prio {}", frame.vlan_id, frame.vlan_priority)
        } else {
            "-".into()
        };
        s.st_num = pdu.st_num;
        s.sq_num = pdu.sq_num;
        s.tal = pdu.time_allowed_to_live;
        s.conf_rev = pdu.conf_rev;
        s.test = pdu.test;
        s.nds_com = pdu.nds_com;
        s.entries = pdu.num_dat_set_entries;
        s.values = pdu.values.iter().map(plain_to_jvalue).collect();
        if pdu.t.time.timestamp() != 0 {
            s.t = pdu
                .t
                .time
                .with_timezone(&chrono::Local)
                .format("%H:%M:%S%.3f")
                .to_string();
        }
        let now = Instant::now();
        s.last_seen_at = Some(now);
        s.last_seen = chrono::Local::now().format("%H:%M:%S%.3f").to_string();
        s.frames += 1;
        s.expired = false;
        drop(streams);
        self.dirty.store(true, Ordering::Release);
    }

    /// Marks streams whose `timeAllowedToLive` has passed, returning what
    /// went silent (Go's half of `publish`).
    fn check_expiry(&self) -> Vec<(String, u32)> {
        let now = Instant::now();
        let mut expired = Vec::new();
        let mut streams = self.streams.lock().expect("streams lock poisoned");
        for s in streams.values_mut() {
            let Some(last) = s.last_seen_at else { continue };
            if !s.expired
                && s.tal > 0
                && now.duration_since(last) > Duration::from_millis(s.tal as u64)
            {
                s.expired = true;
                s.expiries += 1;
                expired.push((s.gocb_ref.clone(), s.tal));
            }
        }
        if !expired.is_empty() {
            self.dirty.store(true, Ordering::Release);
        }
        expired
    }
}

/// Opens the transport a GOOSE mode needs (Go `openTransport`).
///
/// `raw` captures on an Ethernet interface, which needs privileges; `udp`
/// joins the multicast group the simulators use.
pub async fn open_transport(
    mode: &str,
    iface: &str,
    group: &str,
    ethertypes: &[u16],
) -> Result<SharedTransport, StudioError> {
    match mode {
        "raw" => {
            if iface.is_empty() {
                return Err(StudioError::Message(
                    "pilih network interface untuk mode raw".into(),
                ));
            }
            let types = if ethertypes.is_empty() {
                vec![ETHER_TYPE]
            } else {
                ethertypes.to_vec()
            };
            Ok(Arc::new(RawTransport::open(iface, &types)?) as SharedTransport)
        }
        "udp" | "" => {
            let group = if group.is_empty() {
                "239.192.0.1:8102"
            } else {
                group
            };
            // A named interface is preferred, but the system default still
            // works, so a wrong name does not stop the monitor. The transport
            // selects the interface by address, so the name is resolved first.
            if let Some(ip) = crate::host::ipv4_of(iface) {
                if let Ok(t) = UdpTransport::join(group, Some(ip)).await {
                    return Ok(Arc::new(t) as SharedTransport);
                }
            }
            Ok(Arc::new(UdpTransport::join(group, None).await?) as SharedTransport)
        }
        other => Err(StudioError::Message(format!(
            "mode transport tidak dikenal: {other}"
        ))),
    }
}

/// One dataset member of a published GOOSE (Go `GooseEntry`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GooseEntry {
    /// `boolean`, `integer`, `unsigned`, `float`, `dbpos`, `quality`,
    /// `bit-string`, `visible-string` or `utc-time`.
    pub kind: String,
    /// The value, as typed in the UI.
    pub value: String,
}

/// Configures the GOOSE publisher (Go `GoosePubConfig`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoosePubConfig {
    /// `udp` or `raw`.
    pub mode: String,
    /// Which interface to publish on.
    pub iface: String,
    /// The multicast group, for UDP.
    pub group: String,
    /// The control block reference.
    #[serde(rename = "goCbRef")]
    pub gocb_ref: String,
    /// The application identifier.
    #[serde(rename = "goId")]
    pub go_id: String,
    /// The dataset reference.
    pub data_set: String,
    /// The APPID, in hex (`0x3000`) or decimal.
    pub app_id: String,
    /// The destination MAC; empty uses the IEC 61850 default.
    pub dst_mac: String,
    /// The VLAN identifier.
    pub vlan_id: u16,
    /// The 802.1p priority.
    pub vlan_prio: u8,
    /// The configuration revision.
    pub conf_rev: u32,
    /// Whether to mark the publication as a test.
    pub test: bool,
    /// The fastest retransmission, in milliseconds; 0 means 4.
    pub min_time_ms: u64,
    /// The keep-alive interval, in milliseconds; 0 means 1000.
    pub max_time_ms: u64,
    /// The published dataset.
    pub entries: Vec<GooseEntry>,
}

/// A running GOOSE publisher (Go `goosePublisher`).
pub struct GoosePublisher {
    publisher: Arc<Publisher>,
    transport: SharedTransport,
    cancel: CancellationToken,
    values: Arc<Mutex<Vec<Value>>>,
}

impl std::fmt::Debug for GoosePublisher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (st, sq) = self.publisher.state_numbers();
        f.debug_struct("GoosePublisher")
            .field("st_num", &st)
            .field("sq_num", &sq)
            .finish()
    }
}

/// Converts a published dataset entry to a model value (Go `gooseValue`).
pub fn goose_value(e: &GooseEntry) -> Result<Value, StudioError> {
    match e.kind.as_str() {
        // A Dbpos is a two-bit bit string: intermediate 00, off 01, on 10.
        "dbpos" => Ok(Value::BitString(BitString::from_coded_enum(
            match e.value.trim().to_ascii_lowercase().as_str() {
                "off" | "1" | "open" => 1,
                "on" | "2" | "close" | "closed" => 2,
                "bad" | "3" => 3,
                _ => 0,
            },
        ))),
        "quality" => {
            let mut q = Quality::good();
            match e.value.trim().to_ascii_lowercase().as_str() {
                "invalid" => q.validity = Validity::Invalid,
                "questionable" => q.validity = Validity::Questionable,
                "test" => q.test = true,
                _ => {}
            }
            Ok(Value::Quality(q))
        }
        "utc-time" => Ok(Value::Timestamp(Timestamp::now())),
        kind => Ok(parse_value(kind, &e.value)?),
    }
}

/// Parses a MAC address as the UI accepts it (Go `parseMAC`).
pub fn parse_mac(s: &str) -> Result<[u8; 6], StudioError> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(DEFAULT_DST_MAC);
    }
    let parts: Vec<&str> = s.split(['-', ':']).collect();
    if parts.len() != 6 {
        return Err(StudioError::Message(format!("MAC tidak valid: {s}")));
    }
    let mut mac = [0u8; 6];
    for (slot, p) in mac.iter_mut().zip(parts) {
        *slot = u8::from_str_radix(p, 16)
            .map_err(|_| StudioError::Message(format!("MAC tidak valid: {s}")))?;
    }
    Ok(mac)
}

/// Parses an APPID in hex (`0x3000`) or decimal (Go `parseHex16`).
pub fn parse_hex16(s: &str) -> u16 {
    let s = s.trim().to_ascii_lowercase();
    match s.strip_prefix("0x") {
        Some(hex) => u16::from_str_radix(hex, 16).unwrap_or(0),
        None => s.parse().unwrap_or(0),
    }
}

impl Studio {
    /// Starts capturing GOOSE (Go `StartGooseMonitor`).
    pub async fn start_goose_monitor(
        self: &Arc<Self>,
        mode: &str,
        iface: &str,
        group: &str,
    ) -> Result<(), StudioError> {
        self.stop_goose_monitor();
        let transport = match open_transport(mode, iface, group, &[ETHER_TYPE]).await {
            Ok(t) => t,
            Err(e) => {
                self.log("error", "goose", format!("Monitor GOOSE gagal: {e}"));
                return Err(e);
            }
        };
        let monitor = Arc::new(GooseMonitor {
            transport: Arc::clone(&transport),
            cancel: CancellationToken::new(),
            mode: mode.to_string(),
            streams: Mutex::new(BTreeMap::new()),
            dirty: AtomicBool::new(false),
        });
        *self.gmon.lock().expect("monitor lock poisoned") = Some(Arc::clone(&monitor));

        // Capture: decode every frame and fold it into the statistics.
        {
            let (app, mon) = (Arc::clone(self), Arc::clone(&monitor));
            let cancel = monitor.cancel.clone();
            tokio::spawn(async move {
                loop {
                    let raw = tokio::select! {
                        _ = cancel.cancelled() => return,
                        r = mon.transport.receive() => match r {
                            Ok(raw) => raw,
                            Err(e) => {
                                if !cancel.is_cancelled() {
                                    app.log("error", "goose", format!("Capture berhenti: {e}"));
                                }
                                return;
                            }
                        },
                    };
                    let Ok(frame) = Frame::unmarshal(&raw) else {
                        continue;
                    };
                    let Ok(pdu) = Pdu::decode_apdu(&frame.apdu) else {
                        continue;
                    };
                    mon.ingest(&app, &frame, &pdu);
                }
            });
        }
        // Supervision: check timeAllowedToLive and push snapshots.
        {
            let (app, mon) = (Arc::clone(self), Arc::clone(&monitor));
            let cancel = monitor.cancel.clone();
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(PUBLISH_INTERVAL);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = ticker.tick() => {}
                    }
                    for (gocb_ref, tal) in mon.check_expiry() {
                        app.log(
                            "error",
                            "goose",
                            format!("{gocb_ref} TIMEOUT: tidak ada frame dalam TAL {tal} ms"),
                        );
                    }
                    if mon.dirty.swap(false, Ordering::AcqRel) {
                        app.emit(
                            "goose-streams",
                            serde_json::to_value(mon.snapshot()).unwrap_or_default(),
                        );
                    }
                }
            });
        }

        let where_ = if mode == "raw" { iface } else { group };
        self.log(
            "ok",
            "goose",
            format!("Monitor GOOSE aktif ({mode}: {where_})"),
        );
        Ok(())
    }

    /// Stops capturing (Go `StopGooseMonitor`).
    pub fn stop_goose_monitor(&self) {
        let monitor = self.gmon.lock().expect("monitor lock poisoned").take();
        if let Some(m) = monitor {
            m.cancel.cancel();
            let t = Arc::clone(&m.transport);
            tokio::spawn(async move {
                let _ = t.close().await;
            });
            self.log("info", "goose", "Monitor GOOSE dihentikan");
        }
    }

    /// Resets the monitor statistics (Go `ClearGooseStreams`).
    pub fn clear_goose_streams(&self) {
        if let Some(m) = self.gmon.lock().expect("monitor lock poisoned").as_ref() {
            m.clear();
        }
    }

    /// The captured streams (Go `GooseStreams`).
    pub fn goose_streams(&self) -> Vec<GooseStream> {
        self.gmon
            .lock()
            .expect("monitor lock poisoned")
            .as_ref()
            .map(|m| m.snapshot())
            .unwrap_or_default()
    }

    /// Starts publishing a GOOSE stream (Go `StartGoosePublisher`).
    pub async fn start_goose_publisher(
        self: &Arc<Self>,
        mut cfg: GoosePubConfig,
    ) -> Result<(), StudioError> {
        self.stop_goose_publisher();
        let dst_mac = parse_mac(&cfg.dst_mac)?;
        let mut values = Vec::with_capacity(cfg.entries.len());
        for (i, e) in cfg.entries.iter().enumerate() {
            values.push(
                goose_value(e)
                    .map_err(|err| StudioError::Message(format!("entri {}: {err}", i + 1)))?,
            );
        }
        let transport = open_transport(&cfg.mode, &cfg.iface, &cfg.group, &[ETHER_TYPE]).await?;
        if cfg.min_time_ms == 0 {
            cfg.min_time_ms = 4;
        }
        if cfg.max_time_ms == 0 {
            cfg.max_time_ms = 1000;
        }
        let src_mac = if cfg.mode == "raw" {
            crate::host::mac_of(&cfg.iface).unwrap_or([0; 6])
        } else {
            [0; 6]
        };

        let values = Arc::new(Mutex::new(values));
        let source = {
            let values = Arc::clone(&values);
            Arc::new(move || values.lock().expect("values lock poisoned").clone())
        };
        let publisher = Publisher::new(
            PublisherConfig {
                gocb_ref: cfg.gocb_ref.clone(),
                go_id: cfg.go_id.clone(),
                data_set: cfg.data_set.clone(),
                conf_rev: cfg.conf_rev,
                app_id: parse_hex16(&cfg.app_id),
                dst_mac,
                src_mac,
                vlan_id: cfg.vlan_id,
                vlan_prio: cfg.vlan_prio,
                test: cfg.test,
                min_time: Duration::from_millis(cfg.min_time_ms),
                max_time: Duration::from_millis(cfg.max_time_ms),
                ..Default::default()
            },
            Arc::clone(&transport),
            source,
        );
        let cancel = CancellationToken::new();
        {
            let (p, c) = (Arc::clone(&publisher), cancel.clone());
            tokio::spawn(async move { p.run(c).await });
        }
        let count = values.lock().expect("values lock poisoned").len();
        *self.gpub.lock().expect("publisher lock poisoned") = Some(Arc::new(GoosePublisher {
            publisher,
            transport,
            cancel,
            values,
        }));
        self.log(
            "ok",
            "goose",
            format!(
                "Publisher GOOSE {} aktif (APPID {}, {count} entri)",
                cfg.gocb_ref, cfg.app_id
            ),
        );
        Ok(())
    }

    /// Changes the published values and triggers a new state, so subscribers
    /// see a state change with fast retransmission
    /// (Go `UpdateGoosePublisher`).
    pub fn update_goose_publisher(&self, entries: Vec<GooseEntry>) -> Result<(), StudioError> {
        let gp = self
            .gpub
            .lock()
            .expect("publisher lock poisoned")
            .clone()
            .ok_or_else(|| StudioError::Message("publisher GOOSE belum aktif".into()))?;
        let mut values = Vec::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            values.push(
                goose_value(e)
                    .map_err(|err| StudioError::Message(format!("entri {}: {err}", i + 1)))?,
            );
        }
        *gp.values.lock().expect("values lock poisoned") = values;
        gp.publisher.trigger();
        let (st, _) = gp.publisher.state_numbers();
        self.log(
            "tx",
            "goose",
            format!("Publisher GOOSE trigger → stNum {}", st + 1),
        );
        Ok(())
    }

    /// The publisher's state and sequence numbers, or `-1` when it is not
    /// running (Go `GoosePublisherState`).
    pub fn goose_publisher_state(&self) -> Vec<i64> {
        match self.gpub.lock().expect("publisher lock poisoned").as_ref() {
            None => vec![-1, -1],
            Some(gp) => {
                let (st, sq) = gp.publisher.state_numbers();
                vec![st as i64, sq as i64]
            }
        }
    }

    /// Stops publishing (Go `StopGoosePublisher`).
    pub fn stop_goose_publisher(&self) {
        let gp = self.gpub.lock().expect("publisher lock poisoned").take();
        if let Some(gp) = gp {
            gp.cancel.cancel();
            let t = Arc::clone(&gp.transport);
            tokio::spawn(async move {
                let _ = t.close().await;
            });
            self.log("info", "goose", "Publisher GOOSE dihentikan");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::RecordingSink;

    #[test]
    fn macs_are_parsed_and_rendered() {
        assert_eq!(
            parse_mac("01:0C:CD:01:00:01").unwrap(),
            [0x01, 0x0C, 0xCD, 0x01, 0x00, 0x01]
        );
        assert_eq!(
            parse_mac("01-0c-cd-01-00-02").unwrap(),
            [0x01, 0x0C, 0xCD, 0x01, 0x00, 0x02],
            "dashes and lower case are accepted"
        );
        assert_eq!(
            parse_mac("  ").unwrap(),
            DEFAULT_DST_MAC,
            "empty is default"
        );
        assert!(parse_mac("01:0C:CD:01:00").is_err());
        assert!(parse_mac("zz:0C:CD:01:00:01").is_err());
        assert_eq!(
            mac_str(&[0x01, 0x0C, 0xCD, 0x01, 0x00, 0x01]),
            "01:0C:CD:01:00:01"
        );
    }

    #[test]
    fn appids_are_parsed_in_either_base() {
        assert_eq!(parse_hex16("0x3001"), 0x3001);
        assert_eq!(parse_hex16("0X3001"), 0x3001);
        assert_eq!(parse_hex16("4097"), 4097);
        assert_eq!(parse_hex16("nonsense"), 0);
    }

    #[test]
    fn published_entries_become_model_values() {
        let v = goose_value(&GooseEntry {
            kind: "dbpos".into(),
            value: "on".into(),
        })
        .unwrap();
        assert_eq!(plain_to_jvalue(&v).text, "10", "on is 10");
        let v = goose_value(&GooseEntry {
            kind: "dbpos".into(),
            value: "open".into(),
        })
        .unwrap();
        assert_eq!(plain_to_jvalue(&v).text, "01");

        let v = goose_value(&GooseEntry {
            kind: "quality".into(),
            value: "invalid".into(),
        })
        .unwrap();
        assert_eq!(plain_to_jvalue(&v).text, "invalid");

        assert!(matches!(
            goose_value(&GooseEntry {
                kind: "utc-time".into(),
                value: String::new()
            })
            .unwrap(),
            Value::Timestamp(_)
        ));
        assert_eq!(
            goose_value(&GooseEntry {
                kind: "float".into(),
                value: "12.5".into()
            })
            .unwrap(),
            Value::Float32(12.5)
        );
        assert!(goose_value(&GooseEntry {
            kind: "float".into(),
            value: "x".into()
        })
        .is_err());
    }

    #[tokio::test]
    async fn an_unknown_transport_mode_is_reported() {
        let err = match open_transport("carrier-pigeon", "", "", &[]).await {
            Err(e) => e.to_string(),
            Ok(_) => panic!("an unknown mode must be refused"),
        };
        assert!(err.contains("tidak dikenal"), "{err}");
        let err = match open_transport("raw", "", "", &[]).await {
            Err(e) => e.to_string(),
            Ok(_) => panic!("raw mode needs an interface"),
        };
        assert!(err.contains("interface"), "{err}");
    }

    #[tokio::test]
    async fn the_monitor_counts_frames_state_changes_and_gaps() {
        let sink = Arc::new(RecordingSink::default());
        let app = Studio::new(sink.clone(), Arc::new(crate::state::NoDialogs));
        let monitor = GooseMonitor {
            transport: iec61850_l2::LoopbackBus::new().port(),
            cancel: CancellationToken::new(),
            mode: "udp".into(),
            streams: Mutex::new(BTreeMap::new()),
            dirty: AtomicBool::new(false),
        };

        let frame = Frame {
            app_id: 0x3001,
            src_mac: [0x00, 0x11, 0x22, 0x33, 0x44, 0x55],
            dst_mac: DEFAULT_DST_MAC,
            vlan_id: 1,
            vlan_priority: 4,
            apdu: Vec::new(),
        };
        let pdu = Pdu {
            gocb_ref: "IED1LD0/LLN0$GO$gcb01".into(),
            go_id: "gcb01".into(),
            data_set: "IED1LD0/LLN0$DS".into(),
            st_num: 1,
            sq_num: 1,
            time_allowed_to_live: 2000,
            conf_rev: 1,
            num_dat_set_entries: 2,
            values: vec![Value::Bool(false), Value::Float32(12.5)],
            ..Default::default()
        };
        monitor.ingest(&app, &frame, &pdu);

        let streams = monitor.snapshot();
        assert_eq!(streams.len(), 1);
        let s = &streams[0];
        assert_eq!(s.gocb_ref, "IED1LD0/LLN0$GO$gcb01");
        assert_eq!(s.app_id, "0x3001");
        assert_eq!(s.src, "00:11:22:33:44:55");
        assert_eq!(s.vlan, "1 / prio 4");
        assert_eq!(s.frames, 1);
        assert_eq!(s.values.len(), 2);
        assert_eq!(s.values[1].text, "12.5");
        assert!(!s.expired);

        // The next frame in sequence is neither a change nor a gap.
        let mut next = pdu.clone();
        next.sq_num = 2;
        monitor.ingest(&app, &frame, &next);
        let s = monitor.snapshot().remove(0);
        assert_eq!((s.frames, s.st_changes, s.sq_gaps), (2, 0, 0));

        // A skipped sequence number is a gap.
        next.sq_num = 9;
        monitor.ingest(&app, &frame, &next);
        let s = monitor.snapshot().remove(0);
        assert_eq!(s.sq_gaps, 1);

        // A new state number is a state change, and is logged.
        next.st_num = 2;
        next.sq_num = 0;
        monitor.ingest(&app, &frame, &next);
        let s = monitor.snapshot().remove(0);
        assert_eq!(s.st_changes, 1);
        assert_eq!(s.st_num, 2);
        assert!(
            app.logs().iter().any(|l| l.msg.contains("stNum 1→2")),
            "the state change is logged"
        );

        // A different source MAC is a different stream.
        let mut other = frame.clone();
        other.src_mac = [0x00, 0x11, 0x22, 0x33, 0x44, 0x66];
        monitor.ingest(&app, &other, &pdu);
        assert_eq!(monitor.snapshot().len(), 2);

        monitor.clear();
        assert!(monitor.snapshot().is_empty());
    }

    #[tokio::test]
    async fn supervision_expires_a_silent_publisher() {
        let app = Studio::headless();
        let monitor = GooseMonitor {
            transport: iec61850_l2::LoopbackBus::new().port(),
            cancel: CancellationToken::new(),
            mode: "udp".into(),
            streams: Mutex::new(BTreeMap::new()),
            dirty: AtomicBool::new(false),
        };
        let frame = Frame {
            app_id: 1,
            ..Default::default()
        };
        let pdu = Pdu {
            gocb_ref: "A".into(),
            time_allowed_to_live: 20, // milliseconds
            ..Default::default()
        };
        monitor.ingest(&app, &frame, &pdu);
        assert!(monitor.check_expiry().is_empty(), "not yet silent");

        tokio::time::sleep(Duration::from_millis(40)).await;
        let expired = monitor.check_expiry();
        assert_eq!(expired, vec![("A".to_string(), 20)]);
        assert!(monitor.snapshot()[0].expired);
        assert_eq!(monitor.snapshot()[0].expiries, 1);
        // Once reported, it is not reported again.
        assert!(monitor.check_expiry().is_empty());

        // A frame brings it back.
        monitor.ingest(&app, &frame, &pdu);
        assert!(!monitor.snapshot()[0].expired);
    }

    #[tokio::test]
    async fn publisher_lifecycle_over_a_loopback_group() {
        let app = Studio::headless();
        assert_eq!(app.goose_publisher_state(), vec![-1, -1]);
        assert!(app.update_goose_publisher(Vec::new()).is_err());

        let started = app
            .start_goose_publisher(GoosePubConfig {
                mode: "udp".into(),
                group: "239.192.0.77:18102".into(),
                gocb_ref: "TESTIED1LD0/LLN0$GO$gcbTest".into(),
                go_id: "TEST_GOOSE".into(),
                app_id: "0x3FFF".into(),
                conf_rev: 1,
                entries: vec![
                    GooseEntry {
                        kind: "dbpos".into(),
                        value: "on".into(),
                    },
                    GooseEntry {
                        kind: "float".into(),
                        value: "12.5".into(),
                    },
                ],
                ..Default::default()
            })
            .await;
        // A container without multicast cannot join the group; the rest of the
        // behaviour is covered by the unit tests above.
        if started.is_err() {
            return;
        }
        let state = app.goose_publisher_state();
        assert_eq!(state.len(), 2);
        assert!(state[0] >= 0);

        app.update_goose_publisher(vec![GooseEntry {
            kind: "dbpos".into(),
            value: "off".into(),
        }])
        .expect("update");
        // A bad entry leaves the publisher running.
        let err = app
            .update_goose_publisher(vec![GooseEntry {
                kind: "float".into(),
                value: "x".into(),
            }])
            .unwrap_err()
            .to_string();
        assert!(err.contains("entri 1"), "{err}");

        app.stop_goose_publisher();
        assert_eq!(app.goose_publisher_state(), vec![-1, -1]);
    }
}
