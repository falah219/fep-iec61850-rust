//! The Sampled Values subscriber, with sample-count gap detection.
//!
//! Ported from `pkg/sv/subscriber.go`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use iec61850_l2::{L2Error, Transport};
use iec61850_security::Authenticator;
use tokio_util::sync::CancellationToken;

use crate::auth::split_signature;
use crate::frame::Frame;
use crate::pdu::{Asdu, Pdu};
use crate::Result;

/// Delivered for each accepted SV ASDU.
#[derive(Debug, Clone)]
pub struct Event {
    /// The Ethernet frame it arrived in.
    pub frame: Frame,
    /// The decoded ASDU.
    pub asdu: Asdu,
    /// True when the sample count did not advance by exactly one relative to
    /// the previous frame of this stream, indicating lost or duplicated frames.
    pub gap: bool,
}

/// Called when a frame fails authentication.
pub type OnAuthFail = Arc<dyn Fn(&Frame) + Send + Sync>;

/// Filters incoming SV streams.
#[derive(Clone, Default)]
pub struct SubscriberConfig {
    /// When set, accepts only this stream.
    pub sv_id: Option<String>,
    /// When set, accepts only this APPID.
    pub app_id: Option<u16>,
    /// When set, rejects a mismatched configuration revision.
    pub expected_conf_rev: Option<u32>,
    /// When set, verifies the IEC 62351-6 authentication value on each frame.
    pub auth: Option<Arc<dyn Authenticator>>,
    /// Drops unsigned frames when `auth` is set.
    pub require_auth: bool,
    /// Called when a frame fails authentication.
    pub on_auth_fail: Option<OnAuthFail>,
}

impl std::fmt::Debug for SubscriberConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubscriberConfig")
            .field("sv_id", &self.sv_id)
            .field("app_id", &self.app_id)
            .field("expected_conf_rev", &self.expected_conf_rev)
            .field("authenticated", &self.auth.is_some())
            .field("require_auth", &self.require_auth)
            .finish()
    }
}

impl SubscriberConfig {
    /// Accepts only the given stream.
    pub fn for_stream(sv_id: impl Into<String>) -> Self {
        Self {
            sv_id: Some(sv_id.into()),
            ..Default::default()
        }
    }

    /// Requires the given configuration revision.
    pub fn with_conf_rev(mut self, conf_rev: u32) -> Self {
        self.expected_conf_rev = Some(conf_rev);
        self
    }

    /// Requires an authenticated frame.
    pub fn with_auth(mut self, auth: Arc<dyn Authenticator>, require: bool) -> Self {
        self.auth = Some(auth);
        self.require_auth = require;
        self
    }
}

/// Receives SV frames, validates them, and dispatches each ASDU.
pub struct Subscriber {
    cfg: SubscriberConfig,
    transport: Option<Arc<dyn Transport>>,
    handler: Arc<dyn Fn(Event) + Send + Sync>,
    /// Last sample count seen per stream. The Go code kept a parallel `seen`
    /// map to distinguish "no sample yet" from count 0; `Option` in the map
    /// value makes that one lookup.
    last_cnt: Mutex<HashMap<String, u16>>,
}

impl std::fmt::Debug for Subscriber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscriber")
            .field("cfg", &self.cfg)
            .field("has_transport", &self.transport.is_some())
            .finish()
    }
}

impl Subscriber {
    /// Builds an SV subscriber (Go `NewSubscriber`).
    pub fn new<F>(cfg: SubscriberConfig, transport: Arc<dyn Transport>, handler: F) -> Arc<Self>
    where
        F: Fn(Event) + Send + Sync + 'static,
    {
        Arc::new(Self {
            cfg,
            transport: Some(transport),
            handler: Arc::new(handler),
            last_cnt: Mutex::new(HashMap::new()),
        })
    }

    /// Builds a subscriber with no transport, for feeding frames directly
    /// through [`Subscriber::handle`].
    pub fn detached<F>(cfg: SubscriberConfig, handler: F) -> Arc<Self>
    where
        F: Fn(Event) + Send + Sync + 'static,
    {
        Arc::new(Self {
            cfg,
            transport: None,
            handler: Arc::new(handler),
            last_cnt: Mutex::new(HashMap::new()),
        })
    }

    /// Decides whether an ASDU passes the configured filters (Go `accept`).
    pub fn accept(&self, frame: &Frame, asdu: &Asdu) -> bool {
        if let Some(want) = &self.cfg.sv_id {
            if &asdu.sv_id != want {
                return false;
            }
        }
        if let Some(want) = self.cfg.app_id {
            if want != 0 && frame.app_id != want {
                return false;
            }
        }
        if let Some(want) = self.cfg.expected_conf_rev {
            if want != 0 && asdu.conf_rev != want {
                return false;
            }
        }
        true
    }

    /// Decodes one raw Ethernet frame and dispatches each accepted ASDU
    /// (Go `handle`).
    pub fn handle(&self, raw: &[u8]) {
        let Ok(frame) = Frame::unmarshal(raw) else {
            return;
        };
        let (apdu, sig) = split_signature(&frame.apdu);
        if let Some(auth) = &self.cfg.auth {
            match sig {
                None => {
                    if self.cfg.require_auth {
                        self.report_auth_fail(&frame);
                        return;
                    }
                }
                Some(sig) => {
                    if !auth.verify(apdu, sig) {
                        self.report_auth_fail(&frame);
                        return;
                    }
                }
            }
        }
        let Ok(pdu) = Pdu::decode_apdu(apdu) else {
            return;
        };
        for asdu in pdu.asdus {
            if !self.accept(&frame, &asdu) {
                continue;
            }
            let gap = {
                let mut last = self.last_cnt.lock().expect("subscriber lock poisoned");
                let gap = match last.get(&asdu.sv_id) {
                    None => false, // the first sample of a stream is not a gap
                    Some(prev) => asdu.smp_cnt != prev.wrapping_add(1),
                };
                last.insert(asdu.sv_id.clone(), asdu.smp_cnt);
                gap
            };
            (self.handler)(Event {
                frame: frame.clone(),
                asdu,
                gap,
            });
        }
    }

    fn report_auth_fail(&self, frame: &Frame) {
        if let Some(cb) = &self.cfg.on_auth_fail {
            cb(frame);
        }
    }

    /// Reads and dispatches SV frames until `cancel` is triggered or the
    /// transport closes (Go `Run`).
    pub async fn run(&self, cancel: CancellationToken) -> Result<()> {
        let transport = match &self.transport {
            Some(t) => t,
            None => return Ok(()),
        };
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                received = transport.receive() => match received {
                    Ok(raw) => self.handle(&raw),
                    Err(L2Error::Closed) => return Ok(()),
                    Err(e) => return Err(e.into()),
                },
            }
        }
    }

    /// Returns the last sample count seen for a stream.
    pub fn last_sample_count(&self, sv_id: &str) -> Option<u16> {
        self.last_cnt
            .lock()
            .expect("subscriber lock poisoned")
            .get(sv_id)
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdu::Channel;
    use crate::publisher::{Publisher, PublisherConfig};
    use iec61850_l2::LoopbackBus;
    use iec61850_security::HmacAuthenticator;
    use std::time::Duration;
    use tokio::sync::mpsc;

    fn raw_asdu(sv_id: &str, conf_rev: u32, smp_cnt: u16, app_id: u16) -> Vec<u8> {
        let pdu = Pdu::single(Asdu {
            sv_id: sv_id.into(),
            conf_rev,
            smp_cnt,
            channels: vec![Channel::new(1)],
            ..Default::default()
        });
        Frame {
            app_id,
            apdu: pdu.encode_apdu(),
            ..Default::default()
        }
        .marshal()
    }

    /// Port of `TestSVPubSub`.
    #[tokio::test]
    async fn pub_sub_sample_counts_increase() {
        let bus = LoopbackBus::new();
        let publisher = Publisher::new(
            PublisherConfig {
                sv_id: "IED1_SV".into(),
                conf_rev: 1,
                app_id: 0x4000,
                sample_rate: 4000,
                smp_rate: 80,
                ..Default::default()
            },
            bus.port(),
            Arc::new(|| vec![Channel::new(1000), Channel::new(2000)]),
        );

        let (tx, mut events) = mpsc::unbounded_channel();
        let subscriber = Subscriber::new(
            SubscriberConfig::for_stream("IED1_SV").with_conf_rev(1),
            bus.port(),
            move |e| {
                let _ = tx.send(e);
            },
        );

        let cancel = CancellationToken::new();
        let task = {
            let s = Arc::clone(&subscriber);
            let c = cancel.clone();
            tokio::spawn(async move { s.run(c).await })
        };

        for _ in 0..5 {
            publisher.publish_once().await.expect("publish");
        }

        let mut counts = Vec::new();
        while counts.len() < 5 {
            let e = tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap_or_else(|_| panic!("only received {}/5 samples", counts.len()))
                .expect("channel open");
            assert_eq!(e.asdu.sv_id, "IED1_SV");
            assert_eq!(e.asdu.channels.len(), 2);
            assert_eq!(e.asdu.channels[0].value, 1000);
            counts.push(e.asdu.smp_cnt);
        }
        // Sample counts are strictly increasing 0..4.
        assert_eq!(counts, vec![0, 1, 2, 3, 4]);
        cancel.cancel();
        let _ = task.await;
    }

    #[test]
    fn gap_detection() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let sub = Subscriber::detached(SubscriberConfig::default(), move |e| {
            let _ = tx.send(e);
        });

        sub.handle(&raw_asdu("s", 0, 0, 1));
        assert!(!rx.try_recv().unwrap().gap, "first sample is never a gap");
        sub.handle(&raw_asdu("s", 0, 1, 1));
        assert!(!rx.try_recv().unwrap().gap, "consecutive count");
        sub.handle(&raw_asdu("s", 0, 5, 1));
        assert!(rx.try_recv().unwrap().gap, "skipped counts are a gap");
        sub.handle(&raw_asdu("s", 0, 6, 1));
        assert!(!rx.try_recv().unwrap().gap);
        // A repeated count is a gap too.
        sub.handle(&raw_asdu("s", 0, 6, 1));
        assert!(rx.try_recv().unwrap().gap);
        assert_eq!(sub.last_sample_count("s"), Some(6));
    }

    #[test]
    fn gap_detection_handles_counter_wrap() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let sub = Subscriber::detached(SubscriberConfig::default(), move |e| {
            let _ = tx.send(e);
        });
        sub.handle(&raw_asdu("s", 0, u16::MAX, 1));
        let _ = rx.try_recv();
        sub.handle(&raw_asdu("s", 0, 0, 1));
        assert!(!rx.try_recv().unwrap().gap, "0 follows 65535 without a gap");
    }

    #[test]
    fn streams_are_tracked_independently() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let sub = Subscriber::detached(SubscriberConfig::default(), move |e| {
            let _ = tx.send(e);
        });
        sub.handle(&raw_asdu("a", 0, 0, 1));
        sub.handle(&raw_asdu("b", 0, 99, 1));
        sub.handle(&raw_asdu("a", 0, 1, 1));
        let events: Vec<Event> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(events.len(), 3);
        assert!(!events[2].gap, "stream a advanced by one");
        assert_eq!(sub.last_sample_count("b"), Some(99));
    }

    #[test]
    fn filters_reject_mismatches() {
        let sub = Subscriber::detached(
            SubscriberConfig {
                sv_id: Some("want".into()),
                app_id: Some(7),
                expected_conf_rev: Some(1),
                ..Default::default()
            },
            |_| panic!("must not accept"),
        );
        sub.handle(&raw_asdu("other", 1, 0, 7));
        sub.handle(&raw_asdu("want", 1, 0, 9));
        sub.handle(&raw_asdu("want", 2, 0, 7));
    }

    #[test]
    fn multi_asdu_frame_dispatches_each() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let sub = Subscriber::detached(SubscriberConfig::default(), move |e| {
            let _ = tx.send(e);
        });
        let pdu = Pdu {
            asdus: (0..3)
                .map(|i| Asdu {
                    sv_id: format!("s{i}"),
                    smp_cnt: i,
                    ..Default::default()
                })
                .collect(),
        };
        let raw = Frame {
            app_id: 1,
            apdu: pdu.encode_apdu(),
            ..Default::default()
        }
        .marshal();
        sub.handle(&raw);
        let events: Vec<Event> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(events.len(), 3);
        assert_eq!(events[1].asdu.sv_id, "s1");
    }

    #[test]
    fn unsigned_frame_rejected_when_auth_required() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let fails = Arc::new(AtomicUsize::new(0));
        let f = Arc::clone(&fails);
        let auth: Arc<dyn Authenticator> = Arc::new(HmacAuthenticator::new(b"k".to_vec(), 16));
        let sub = Subscriber::detached(
            SubscriberConfig {
                auth: Some(auth),
                require_auth: true,
                on_auth_fail: Some(Arc::new(move |_| {
                    f.fetch_add(1, Ordering::SeqCst);
                })),
                ..Default::default()
            },
            |_| panic!("must not accept an unsigned frame"),
        );
        sub.handle(&raw_asdu("s", 0, 0, 1));
        assert_eq!(fails.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn authenticated_stream_is_accepted() {
        let auth: Arc<dyn Authenticator> =
            Arc::new(HmacAuthenticator::new(b"sv-group-key".to_vec(), 16));
        let bus = LoopbackBus::new();
        let publisher = Publisher::new(
            PublisherConfig {
                sv_id: "s".into(),
                auth: Some(Arc::clone(&auth)),
                ..Default::default()
            },
            bus.port(),
            Arc::new(|| vec![Channel::new(7)]),
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        let sub = Subscriber::new(
            SubscriberConfig::for_stream("s").with_auth(Arc::clone(&auth), true),
            bus.port(),
            move |e| {
                let _ = tx.send(e);
            },
        );
        let cancel = CancellationToken::new();
        let task = {
            let s = Arc::clone(&sub);
            let c = cancel.clone();
            tokio::spawn(async move { s.run(c).await })
        };
        publisher.publish_once().await.unwrap();
        let e = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("an authenticated frame should arrive")
            .unwrap();
        assert_eq!(e.asdu.channels[0].value, 7);
        cancel.cancel();
        let _ = task.await;
    }

    #[test]
    fn malformed_frames_are_dropped() {
        let sub =
            Subscriber::detached(SubscriberConfig::default(), |_| panic!("must not dispatch"));
        sub.handle(&[]);
        sub.handle(&[0u8; 20]);
    }
}
