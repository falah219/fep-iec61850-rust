//! The Sampled Values publisher.
//!
//! Ported from `pkg/sv/publisher.go`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use iec61850_l2::Transport;
use iec61850_model::Timestamp;
use iec61850_security::Authenticator;
use tokio_util::sync::CancellationToken;

use crate::auth::append_signature;
use crate::frame::{Frame, DEFAULT_DST_MAC};
use crate::pdu::{Asdu, Channel, Pdu};
use crate::Result;

/// Default APPID when none is configured.
pub const DEFAULT_APP_ID: u16 = 0x4000;
/// Default sample rate in samples per second (9-2LE protection profile).
pub const DEFAULT_SAMPLE_RATE: u32 = 4000;
/// Default nominal system frequency in Hz.
pub const DEFAULT_NOMINAL_FREQ: u32 = 50;

/// Produces the current sample set (one entry per analogue channel) each time a
/// frame is built.
pub type ChannelSource = Arc<dyn Fn() -> Vec<Channel> + Send + Sync>;

/// Configures a Sampled Values publisher (an SvCB / MSVCB).
#[derive(Clone)]
pub struct PublisherConfig {
    /// Stream identifier.
    pub sv_id: String,
    /// Optional dataset reference.
    pub data_set: String,
    /// Configuration revision.
    pub conf_rev: u32,
    /// SV APPID.
    pub app_id: u16,
    /// Multicast destination MAC.
    pub dst_mac: [u8; 6],
    /// Publisher NIC MAC.
    pub src_mac: [u8; 6],
    /// VLAN identifier; 0 means untagged.
    pub vlan_id: u16,
    /// 802.1p priority.
    pub vlan_prio: u8,
    /// Synchronisation source: 0 = none, 1 = local, 2 = global (PTP).
    pub smp_synch: u8,
    /// Samples per second the merging unit produces.
    ///
    /// 9-2LE commonly uses 4000 (protection) or 12800 (metering) at 50 Hz.
    pub sample_rate: u32,
    /// Samples-per-nominal-period advertised in the ASDU (e.g. 80 for 4000 Hz
    /// at 50 Hz). 0 omits the field.
    pub smp_rate: u16,
    /// Nominal frequency, used to compute `smpCnt` wraparound.
    pub nominal_freq: u32,
    /// When set, appends an IEC 62351-6 authentication value to every frame.
    pub auth: Option<Arc<dyn Authenticator>>,
}

impl std::fmt::Debug for PublisherConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublisherConfig")
            .field("sv_id", &self.sv_id)
            .field("conf_rev", &self.conf_rev)
            .field("app_id", &self.app_id)
            .field("sample_rate", &self.sample_rate)
            .field("smp_rate", &self.smp_rate)
            .field("nominal_freq", &self.nominal_freq)
            .field("authenticated", &self.auth.is_some())
            .finish()
    }
}

impl Default for PublisherConfig {
    /// The defaults the Go `withDefaults` applied.
    fn default() -> Self {
        Self {
            sv_id: String::new(),
            data_set: String::new(),
            conf_rev: 0,
            app_id: DEFAULT_APP_ID,
            dst_mac: DEFAULT_DST_MAC,
            src_mac: [0; 6],
            vlan_id: 0,
            vlan_prio: 0,
            smp_synch: 0,
            sample_rate: DEFAULT_SAMPLE_RATE,
            smp_rate: 0,
            nominal_freq: DEFAULT_NOMINAL_FREQ,
            auth: None,
        }
    }
}

impl PublisherConfig {
    /// Builds a configuration for the given stream identifier.
    pub fn new(sv_id: impl Into<String>) -> Self {
        Self {
            sv_id: sv_id.into(),
            ..Default::default()
        }
    }

    fn apply_defaults(&mut self) {
        if self.dst_mac == [0u8; 6] {
            self.dst_mac = DEFAULT_DST_MAC;
        }
        if self.app_id == 0 {
            self.app_id = DEFAULT_APP_ID;
        }
        if self.sample_rate == 0 {
            self.sample_rate = DEFAULT_SAMPLE_RATE;
        }
        if self.nominal_freq == 0 {
            self.nominal_freq = DEFAULT_NOMINAL_FREQ;
        }
    }

    /// Samples per nominal period, at least 1.
    fn samples_per_cycle(&self) -> u16 {
        let per = self.sample_rate / self.nominal_freq.max(1);
        (per as u16).max(1)
    }

    /// The interval between samples.
    pub fn sample_interval(&self) -> Duration {
        if self.sample_rate == 0 {
            return Duration::from_millis(1);
        }
        let nanos = 1_000_000_000u64 / self.sample_rate as u64;
        if nanos == 0 {
            Duration::from_nanos(1)
        } else {
            Duration::from_nanos(nanos)
        }
    }
}

/// Streams sampled values.
///
/// Each publish advances the sample count, wrapping each nominal period, and
/// stamps the refresh time.
pub struct Publisher {
    cfg: PublisherConfig,
    transport: Arc<dyn Transport>,
    source: ChannelSource,
    smp_cnt: Mutex<u16>,
}

impl std::fmt::Debug for Publisher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Publisher")
            .field("cfg", &self.cfg)
            .field("smp_cnt", &self.sample_count())
            .finish()
    }
}

impl Publisher {
    /// Builds an SV publisher (Go `NewPublisher`).
    pub fn new(
        mut cfg: PublisherConfig,
        transport: Arc<dyn Transport>,
        source: ChannelSource,
    ) -> Arc<Self> {
        cfg.apply_defaults();
        Arc::new(Self {
            cfg,
            transport,
            source,
            smp_cnt: Mutex::new(0),
        })
    }

    /// The configuration in effect, after defaults were applied.
    pub fn config(&self) -> &PublisherConfig {
        &self.cfg
    }

    /// Returns the current sample counter (Go `SampleCount`).
    pub fn sample_count(&self) -> u16 {
        *self.smp_cnt.lock().expect("publisher lock poisoned")
    }

    /// Builds the next ASDU, advancing the sample counter (Go `nextASDU`).
    pub fn next_asdu(&self) -> Asdu {
        let cnt = {
            let mut c = self.smp_cnt.lock().expect("publisher lock poisoned");
            let cnt = *c;
            *c = (*c + 1) % self.cfg.samples_per_cycle();
            cnt
        };
        Asdu {
            sv_id: self.cfg.sv_id.clone(),
            data_set: self.cfg.data_set.clone(),
            smp_cnt: cnt,
            conf_rev: self.cfg.conf_rev,
            refr_time: Some(Timestamp::now()),
            smp_synch: self.cfg.smp_synch,
            smp_rate: self.cfg.smp_rate,
            smp_mod: 0,
            channels: (self.source)(),
        }
    }

    /// Builds and sends a single-ASDU SV frame (Go `PublishOnce`).
    pub async fn publish_once(&self) -> Result<()> {
        let apdu = append_signature(
            &Pdu::single(self.next_asdu()).encode_apdu(),
            self.cfg.auth.as_deref(),
        );
        let frame = Frame {
            dst_mac: self.cfg.dst_mac,
            src_mac: self.cfg.src_mac,
            vlan_id: self.cfg.vlan_id,
            vlan_priority: self.cfg.vlan_prio,
            app_id: self.cfg.app_id,
            apdu,
        };
        self.transport.send(&frame.marshal()).await?;
        Ok(())
    }

    /// Streams samples at the configured sample rate until `cancel` is
    /// triggered (Go `Run`).
    pub async fn run(&self, cancel: CancellationToken) -> Result<()> {
        let mut ticker = tokio::time::interval(self.cfg.sample_interval());
        // A merging unit that falls behind should not then burst to catch up.
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = ticker.tick() => self.publish_once().await?,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_l2::LoopbackBus;

    fn two_channels() -> ChannelSource {
        Arc::new(|| vec![Channel::new(1000), Channel::new(2000)])
    }

    #[tokio::test]
    async fn sample_count_wraps_each_cycle() {
        let bus = LoopbackBus::new();
        let publisher = Publisher::new(
            PublisherConfig {
                sv_id: "s".into(),
                sample_rate: 400,
                nominal_freq: 50,
                ..Default::default()
            },
            bus.port(),
            two_channels(),
        );
        // 400 Hz at 50 Hz is 8 samples per cycle.
        assert_eq!(publisher.config().samples_per_cycle(), 8);
        let counts: Vec<u16> = (0..10).map(|_| publisher.next_asdu().smp_cnt).collect();
        assert_eq!(counts, vec![0, 1, 2, 3, 4, 5, 6, 7, 0, 1]);
    }

    #[tokio::test]
    async fn defaults_are_applied() {
        let bus = LoopbackBus::new();
        let publisher = Publisher::new(
            PublisherConfig {
                sv_id: "s".into(),
                app_id: 0,
                sample_rate: 0,
                nominal_freq: 0,
                dst_mac: [0; 6],
                ..Default::default()
            },
            bus.port(),
            two_channels(),
        );
        let cfg = publisher.config();
        assert_eq!(cfg.app_id, DEFAULT_APP_ID);
        assert_eq!(cfg.sample_rate, DEFAULT_SAMPLE_RATE);
        assert_eq!(cfg.nominal_freq, DEFAULT_NOMINAL_FREQ);
        assert_eq!(cfg.dst_mac, DEFAULT_DST_MAC);
        assert_eq!(cfg.sample_interval(), Duration::from_nanos(250_000));
    }

    #[tokio::test]
    async fn published_frame_carries_the_channels() {
        let bus = LoopbackBus::new();
        let listener = bus.port();
        let publisher = Publisher::new(
            PublisherConfig {
                sv_id: "IED1_SV".into(),
                conf_rev: 1,
                smp_rate: 80,
                ..Default::default()
            },
            bus.port(),
            two_channels(),
        );
        publisher.publish_once().await.unwrap();
        let raw = listener.receive().await.unwrap();
        let frame = Frame::unmarshal(&raw).unwrap();
        assert_eq!(frame.app_id, DEFAULT_APP_ID);
        let pdu = Pdu::decode_apdu(&frame.apdu).unwrap();
        let a = &pdu.asdus[0];
        assert_eq!(a.sv_id, "IED1_SV");
        assert_eq!(a.conf_rev, 1);
        assert_eq!(a.smp_rate, 80);
        assert_eq!(a.channels.len(), 2);
        assert_eq!(a.channels[0].value, 1000);
        assert!(a.refr_time.is_some(), "refresh time is stamped");
    }

    #[tokio::test]
    async fn run_streams_until_cancelled() {
        let bus = LoopbackBus::new();
        let listener = bus.port();
        let publisher = Publisher::new(
            PublisherConfig {
                sv_id: "s".into(),
                sample_rate: 500,
                ..Default::default()
            },
            bus.port(),
            two_channels(),
        );
        let cancel = CancellationToken::new();
        let task = {
            let p = Arc::clone(&publisher);
            let c = cancel.clone();
            tokio::spawn(async move { p.run(c).await })
        };
        for _ in 0..3 {
            tokio::time::timeout(Duration::from_secs(1), listener.receive())
                .await
                .expect("a frame should arrive")
                .unwrap();
        }
        cancel.cancel();
        task.await.unwrap().unwrap();
    }
}
