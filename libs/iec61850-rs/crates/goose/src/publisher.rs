//! The GOOSE publisher.
//!
//! Ported from `pkg/goose/publisher.go`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use iec61850_l2::Transport;
use iec61850_model::{DataSet, Timestamp, Value};
use iec61850_security::Authenticator;
use tokio_util::sync::CancellationToken;

use crate::auth::append_signature;
use crate::frame::{Frame, DEFAULT_DST_MAC};
use crate::pdu::Pdu;
use crate::Result;

/// Default fastest retransmission interval, used right after a state change.
pub const DEFAULT_MIN_TIME: Duration = Duration::from_millis(4);
/// Default steady-state keep-alive interval.
pub const DEFAULT_MAX_TIME: Duration = Duration::from_secs(1);
/// Default APPID when none is configured.
pub const DEFAULT_APP_ID: u16 = 0x0001;

/// Produces the current dataset member values each time a frame is built.
pub type ValueSource = Arc<dyn Fn() -> Vec<Value> + Send + Sync>;

/// Adapts a [`DataSet`] to a publisher value source (Go `DataSetSource`).
pub fn data_set_source(ds: Arc<DataSet>) -> ValueSource {
    Arc::new(move || ds.values())
}

/// Configures a GOOSE publisher — the equivalent of a GoCB (GOOSE Control
/// Block) in the SCL.
#[derive(Clone)]
pub struct PublisherConfig {
    /// Control block reference, e.g. `IED1LD0/LLN0$GO$gcb01`.
    pub gocb_ref: String,
    /// Application identifier.
    pub go_id: String,
    /// Dataset reference, e.g. `IED1LD0/LLN0$DataSet1`.
    pub data_set: String,
    /// Configuration revision.
    pub conf_rev: u32,
    /// GOOSE APPID.
    pub app_id: u16,
    /// Multicast destination MAC.
    pub dst_mac: [u8; 6],
    /// Publisher NIC MAC.
    pub src_mac: [u8; 6],
    /// VLAN identifier; 0 means untagged.
    pub vlan_id: u16,
    /// 802.1p priority (typically 4 for GOOSE).
    pub vlan_prio: u8,
    /// Sets the test flag on published frames.
    pub test: bool,
    /// Fastest retransmission interval, used immediately after a state change.
    pub min_time: Duration,
    /// Steady-state keep-alive interval.
    pub max_time: Duration,
    /// When set, appends an IEC 62351-6 authentication value to every frame.
    pub auth: Option<Arc<dyn Authenticator>>,
}

impl std::fmt::Debug for PublisherConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublisherConfig")
            .field("gocb_ref", &self.gocb_ref)
            .field("go_id", &self.go_id)
            .field("data_set", &self.data_set)
            .field("conf_rev", &self.conf_rev)
            .field("app_id", &self.app_id)
            .field("vlan_id", &self.vlan_id)
            .field("test", &self.test)
            .field("min_time", &self.min_time)
            .field("max_time", &self.max_time)
            .field("authenticated", &self.auth.is_some())
            .finish()
    }
}

impl Default for PublisherConfig {
    /// The defaults the Go `withDefaults` applied.
    fn default() -> Self {
        Self {
            gocb_ref: String::new(),
            go_id: String::new(),
            data_set: String::new(),
            conf_rev: 0,
            app_id: DEFAULT_APP_ID,
            dst_mac: DEFAULT_DST_MAC,
            src_mac: [0; 6],
            vlan_id: 0,
            vlan_prio: 0,
            test: false,
            min_time: DEFAULT_MIN_TIME,
            max_time: DEFAULT_MAX_TIME,
            auth: None,
        }
    }
}

impl PublisherConfig {
    /// Builds a configuration for the given control block reference.
    pub fn new(gocb_ref: impl Into<String>) -> Self {
        Self {
            gocb_ref: gocb_ref.into(),
            ..Default::default()
        }
    }

    /// Replaces zero values with the documented defaults
    /// (Go `withDefaults`).
    fn apply_defaults(&mut self) {
        if self.min_time.is_zero() {
            self.min_time = DEFAULT_MIN_TIME;
        }
        if self.max_time.is_zero() {
            self.max_time = DEFAULT_MAX_TIME;
        }
        if self.dst_mac == [0u8; 6] {
            self.dst_mac = DEFAULT_DST_MAC;
        }
        if self.app_id == 0 {
            self.app_id = DEFAULT_APP_ID;
        }
    }
}

#[derive(Debug)]
struct State {
    st_num: u32,
    sq_num: u32,
    changed: bool,
}

/// Transmits GOOSE frames with the `stNum`/`sqNum` bookkeeping and
/// retransmission behaviour of IEC 61850-8-1 §18.
pub struct Publisher {
    cfg: PublisherConfig,
    transport: Arc<dyn Transport>,
    source: ValueSource,
    state: Mutex<State>,
}

impl std::fmt::Debug for Publisher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (st, sq) = self.state_numbers();
        f.debug_struct("Publisher")
            .field("cfg", &self.cfg)
            .field("st_num", &st)
            .field("sq_num", &sq)
            .finish()
    }
}

impl Publisher {
    /// Builds a publisher (Go `NewPublisher`).
    ///
    /// `source` returns the current dataset member values each time a frame is
    /// built; [`data_set_source`] derives it from a [`DataSet`].
    pub fn new(
        mut cfg: PublisherConfig,
        transport: Arc<dyn Transport>,
        source: ValueSource,
    ) -> Arc<Self> {
        cfg.apply_defaults();
        Arc::new(Self {
            cfg,
            transport,
            source,
            state: Mutex::new(State {
                st_num: 1,
                sq_num: 0,
                changed: false,
            }),
        })
    }

    /// The configuration in effect, after defaults were applied.
    pub fn config(&self) -> &PublisherConfig {
        &self.cfg
    }

    /// Signals that the dataset changed (Go `Trigger`).
    ///
    /// The next publish increments `stNum` and restarts the fast
    /// retransmission burst, as a real IED does on an event.
    pub fn trigger(&self) {
        self.state.lock().expect("publisher lock poisoned").changed = true;
    }

    /// Returns the current state and sequence numbers (Go `State`).
    pub fn state_numbers(&self) -> (u32, u32) {
        let st = self.state.lock().expect("publisher lock poisoned");
        (st.st_num, st.sq_num)
    }

    /// Constructs the next frame, advancing the state counters
    /// (Go `buildFrame`).
    pub fn build_frame(&self) -> Vec<u8> {
        let (st_num, sq_num) = {
            let mut st = self.state.lock().expect("publisher lock poisoned");
            if st.changed {
                st.st_num = st.st_num.wrapping_add(1);
                st.sq_num = 0;
                st.changed = false;
            } else {
                st.sq_num = st.sq_num.wrapping_add(1);
            }
            (st.st_num, st.sq_num)
        };

        let values = (self.source)();
        let pdu = Pdu {
            gocb_ref: self.cfg.gocb_ref.clone(),
            time_allowed_to_live: (2 * self.cfg.max_time.as_millis()).min(u32::MAX as u128) as u32,
            data_set: self.cfg.data_set.clone(),
            go_id: self.cfg.go_id.clone(),
            t: Timestamp::now(),
            st_num,
            sq_num,
            test: self.cfg.test,
            conf_rev: self.cfg.conf_rev,
            nds_com: false,
            num_dat_set_entries: values.len() as u32,
            values,
        };
        let apdu = append_signature(&pdu.encode_apdu(), self.cfg.auth.as_deref());
        Frame {
            dst_mac: self.cfg.dst_mac,
            src_mac: self.cfg.src_mac,
            vlan_id: self.cfg.vlan_id,
            vlan_priority: self.cfg.vlan_prio,
            app_id: self.cfg.app_id,
            apdu,
        }
        .marshal()
    }

    /// Builds and sends a single frame (Go `PublishOnce`).
    pub async fn publish_once(&self) -> Result<()> {
        let frame = self.build_frame();
        self.transport.send(&frame).await?;
        Ok(())
    }

    /// Drives the retransmission state machine until `cancel` is triggered
    /// (Go `Run`).
    ///
    /// After a [`Publisher::trigger`] the interval starts at `min_time` and
    /// doubles up to `max_time`, matching the standard's fast burst on change
    /// decaying to a steady keep-alive.
    pub async fn run(&self, cancel: CancellationToken) -> Result<()> {
        self.publish_once().await?;
        let mut interval = self.cfg.min_time;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = tokio::time::sleep(interval) => {}
            }
            let just_changed = self.state.lock().expect("publisher lock poisoned").changed;
            if just_changed {
                interval = self.cfg.min_time;
            }
            self.publish_once().await?;
            if interval < self.cfg.max_time {
                interval = (interval * 2).min(self.cfg.max_time);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_l2::LoopbackBus;

    fn constant_source(v: i64) -> ValueSource {
        Arc::new(move || vec![Value::Int(v)])
    }

    #[tokio::test]
    async fn sequence_numbers_advance_on_retransmission() {
        let bus = LoopbackBus::new();
        let pub_ = Publisher::new(
            PublisherConfig::new("IED1/LLN0$GO$gcb01"),
            bus.port(),
            constant_source(0),
        );
        assert_eq!(pub_.state_numbers(), (1, 0));
        pub_.publish_once().await.unwrap();
        assert_eq!(pub_.state_numbers(), (1, 1));
        pub_.publish_once().await.unwrap();
        assert_eq!(pub_.state_numbers(), (1, 2));
    }

    #[tokio::test]
    async fn trigger_bumps_st_num_and_resets_sq_num() {
        let bus = LoopbackBus::new();
        let pub_ = Publisher::new(
            PublisherConfig::new("IED1/LLN0$GO$gcb01"),
            bus.port(),
            constant_source(0),
        );
        pub_.publish_once().await.unwrap();
        pub_.publish_once().await.unwrap();
        assert_eq!(pub_.state_numbers(), (1, 2));

        pub_.trigger();
        pub_.publish_once().await.unwrap();
        assert_eq!(pub_.state_numbers(), (2, 0));
        pub_.publish_once().await.unwrap();
        assert_eq!(pub_.state_numbers(), (2, 1));
    }

    #[tokio::test]
    async fn defaults_are_applied() {
        let bus = LoopbackBus::new();
        let pub_ = Publisher::new(
            PublisherConfig {
                gocb_ref: "x".into(),
                app_id: 0,
                min_time: Duration::ZERO,
                max_time: Duration::ZERO,
                dst_mac: [0; 6],
                ..Default::default()
            },
            bus.port(),
            constant_source(0),
        );
        let cfg = pub_.config();
        assert_eq!(cfg.app_id, DEFAULT_APP_ID);
        assert_eq!(cfg.min_time, DEFAULT_MIN_TIME);
        assert_eq!(cfg.max_time, DEFAULT_MAX_TIME);
        assert_eq!(cfg.dst_mac, DEFAULT_DST_MAC);
    }

    #[tokio::test]
    async fn time_allowed_to_live_is_twice_max_time() {
        let bus = LoopbackBus::new();
        let pub_ = Publisher::new(
            PublisherConfig {
                gocb_ref: "x".into(),
                max_time: Duration::from_millis(500),
                ..Default::default()
            },
            bus.port(),
            constant_source(0),
        );
        let raw = pub_.build_frame();
        let frame = Frame::unmarshal(&raw).unwrap();
        let pdu = Pdu::decode_apdu(&frame.apdu).unwrap();
        assert_eq!(pdu.time_allowed_to_live, 1000);
    }

    #[tokio::test]
    async fn run_publishes_and_stops_on_cancel() {
        let bus = LoopbackBus::new();
        let listener = bus.port();
        let pub_ = Publisher::new(
            PublisherConfig {
                gocb_ref: "x".into(),
                min_time: Duration::from_millis(2),
                max_time: Duration::from_millis(10),
                ..Default::default()
            },
            bus.port(),
            constant_source(0),
        );
        let cancel = CancellationToken::new();
        let task = {
            let p = Arc::clone(&pub_);
            let c = cancel.clone();
            tokio::spawn(async move { p.run(c).await })
        };

        // Several frames arrive.
        for _ in 0..3 {
            let raw = tokio::time::timeout(Duration::from_secs(1), listener.receive())
                .await
                .expect("a frame should arrive")
                .unwrap();
            Frame::unmarshal(&raw).unwrap();
        }
        cancel.cancel();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn values_come_from_the_source_each_frame() {
        use std::sync::atomic::{AtomicI64, Ordering};
        let bus = LoopbackBus::new();
        let counter = Arc::new(AtomicI64::new(0));
        let c = Arc::clone(&counter);
        let pub_ = Publisher::new(
            PublisherConfig::new("x"),
            bus.port(),
            Arc::new(move || vec![Value::Int(c.fetch_add(1, Ordering::SeqCst))]),
        );
        for expect in 0..3 {
            let raw = pub_.build_frame();
            let pdu = Pdu::decode_apdu(&Frame::unmarshal(&raw).unwrap().apdu).unwrap();
            assert_eq!(pdu.values, vec![Value::Int(expect)]);
            assert_eq!(pdu.num_dat_set_entries, 1);
        }
    }

    #[tokio::test]
    async fn data_set_source_tracks_the_model() {
        use iec61850_model::{cdc, LogicalDevice, LogicalNode, Server};
        let srv = Server::new("IED1");
        let ln = LogicalNode::new("MMXU1", "MMXU").with_do(cdc::mv("Hz", 50.0));
        srv.add_logical_device(LogicalDevice::new("LD0").with_ln(ln));
        let ds = DataSet::from_refs("DS", &srv, &["LD0/MMXU1.Hz.mag.f"]);

        let bus = LoopbackBus::new();
        let pub_ = Publisher::new(
            PublisherConfig::new("x"),
            bus.port(),
            data_set_source(Arc::clone(&ds)),
        );
        srv.write("LD0/MMXU1.Hz.mag.f", 49.5f32).unwrap();
        let pdu = Pdu::decode_apdu(&Frame::unmarshal(&pub_.build_frame()).unwrap().apdu).unwrap();
        assert_eq!(pdu.values, vec![Value::Float32(49.5)]);
    }
}
