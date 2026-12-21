//! The GOOSE subscriber, including `timeAllowedToLive` supervision.
//!
//! Ported from `pkg/goose/subscriber.go`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iec61850_l2::{L2Error, Transport};
use iec61850_security::Authenticator;
use tokio_util::sync::CancellationToken;

use crate::auth::split_signature;
use crate::frame::Frame;
use crate::pdu::Pdu;
use crate::Result;

/// How often the supervision timer is evaluated.
const SUPERVISION_TICK: Duration = Duration::from_millis(50);

/// Delivered to a subscriber callback for each accepted GOOSE frame, or when a
/// publisher falls silent.
///
/// The Go `Event` was one struct with a `TimedOut` flag and nil `Frame`/`PDU`
/// on a timeout, and it did not say *which* control block had been lost. An
/// enum makes the two cases distinct and carries the reference.
#[derive(Debug, Clone)]
pub enum Event {
    /// A frame passed the filters and any authentication check.
    Data {
        /// The Ethernet frame it arrived in.
        frame: Frame,
        /// The decoded `goosePdu`.
        pdu: Pdu,
        /// True when `stNum` differs from the previous frame of this control
        /// block, i.e. the dataset changed rather than a keep-alive arriving.
        state_change: bool,
    },
    /// No keep-alive arrived within `timeAllowedToLive` since the last frame
    /// (link or publisher loss).
    TimedOut {
        /// The control block reference that went silent.
        gocb_ref: String,
    },
}

impl Event {
    /// Returns the decoded PDU of a data event.
    pub fn pdu(&self) -> Option<&Pdu> {
        match self {
            Event::Data { pdu, .. } => Some(pdu),
            Event::TimedOut { .. } => None,
        }
    }

    /// Reports whether this is a supervision timeout.
    pub fn is_timeout(&self) -> bool {
        matches!(self, Event::TimedOut { .. })
    }

    /// Reports whether this event carries a dataset change.
    pub fn is_state_change(&self) -> bool {
        matches!(
            self,
            Event::Data {
                state_change: true,
                ..
            }
        )
    }
}

/// Why a frame was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// The control block reference did not match the filter.
    GocbRefMismatch,
    /// The APPID did not match the filter.
    AppIdMismatch,
    /// The configuration revision did not match the expectation.
    ConfRevMismatch,
}

impl Reject {
    /// Returns the reason text the Go implementation used.
    pub fn as_str(self) -> &'static str {
        match self {
            Reject::GocbRefMismatch => "gocbRef mismatch",
            Reject::AppIdMismatch => "appID mismatch",
            Reject::ConfRevMismatch => "confRev mismatch",
        }
    }
}

impl std::fmt::Display for Reject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Called when a frame fails authentication.
pub type OnAuthFail = Arc<dyn Fn(&Frame) + Send + Sync>;

/// Filters which publishers a subscriber accepts.
#[derive(Clone, Default)]
pub struct SubscriberConfig {
    /// When set, accepts only frames from this control block reference.
    pub gocb_ref: Option<String>,
    /// When set, accepts only frames with this APPID.
    pub app_id: Option<u16>,
    /// When set, rejects frames with a different `confRev` and reports them as
    /// configuration mismatches (an IEC 62443 integrity check).
    pub expected_conf_rev: Option<u32>,
    /// When set, verifies the IEC 62351-6 authentication value on every frame;
    /// frames failing verification are dropped.
    pub auth: Option<Arc<dyn Authenticator>>,
    /// With `auth` set, drops frames that carry no signature.
    pub require_auth: bool,
    /// Called when a frame fails authentication.
    pub on_auth_fail: Option<OnAuthFail>,
}

impl std::fmt::Debug for SubscriberConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubscriberConfig")
            .field("gocb_ref", &self.gocb_ref)
            .field("app_id", &self.app_id)
            .field("expected_conf_rev", &self.expected_conf_rev)
            .field("authenticated", &self.auth.is_some())
            .field("require_auth", &self.require_auth)
            .finish()
    }
}

impl SubscriberConfig {
    /// Accepts frames from one control block reference.
    pub fn for_gocb(gocb_ref: impl Into<String>) -> Self {
        Self {
            gocb_ref: Some(gocb_ref.into()),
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

/// Per-publisher supervision state.
#[derive(Debug)]
struct Tracked {
    last_st_num: u32,
    last_seen: Instant,
    tal: Duration,
}

/// Receives GOOSE frames from a transport, validates sequencing, and invokes a
/// handler for each accepted event.
///
/// It also enforces the `timeAllowedToLive` supervision timer, reporting loss
/// of a publisher.
pub struct Subscriber {
    cfg: SubscriberConfig,
    transport: Option<Arc<dyn Transport>>,
    handler: Arc<dyn Fn(Event) + Send + Sync>,
    tracked: Mutex<HashMap<String, Tracked>>,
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
    /// Builds a subscriber (Go `NewSubscriber`).
    pub fn new<F>(cfg: SubscriberConfig, transport: Arc<dyn Transport>, handler: F) -> Arc<Self>
    where
        F: Fn(Event) + Send + Sync + 'static,
    {
        Arc::new(Self {
            cfg,
            transport: Some(transport),
            handler: Arc::new(handler),
            tracked: Mutex::new(HashMap::new()),
        })
    }

    /// Builds a subscriber with no transport, for feeding frames directly
    /// through [`Subscriber::handle`].
    ///
    /// The Go code allowed a nil transport for this; making it a separate
    /// constructor keeps [`Subscriber::run`] from being callable on one.
    pub fn detached<F>(cfg: SubscriberConfig, handler: F) -> Arc<Self>
    where
        F: Fn(Event) + Send + Sync + 'static,
    {
        Arc::new(Self {
            cfg,
            transport: None,
            handler: Arc::new(handler),
            tracked: Mutex::new(HashMap::new()),
        })
    }

    /// Decides whether a decoded PDU passes the configured filters
    /// (Go `accept`).
    pub fn accept(&self, frame: &Frame, pdu: &Pdu) -> std::result::Result<(), Reject> {
        if let Some(want) = &self.cfg.gocb_ref {
            if &pdu.gocb_ref != want {
                return Err(Reject::GocbRefMismatch);
            }
        }
        if let Some(want) = self.cfg.app_id {
            if want != 0 && frame.app_id != want {
                return Err(Reject::AppIdMismatch);
            }
        }
        if let Some(want) = self.cfg.expected_conf_rev {
            if want != 0 && pdu.conf_rev != want {
                return Err(Reject::ConfRevMismatch);
            }
        }
        Ok(())
    }

    /// Decodes one raw Ethernet frame and dispatches it if accepted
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
        if self.accept(&frame, &pdu).is_err() {
            return;
        }

        let state_change = {
            let mut tracked = self.tracked.lock().expect("subscriber lock poisoned");
            let key = pdu.gocb_ref.clone();
            let state_change = match tracked.get(&key) {
                None => true, // a new stream is always a state change
                Some(t) => pdu.st_num != t.last_st_num,
            };
            tracked.insert(
                key,
                Tracked {
                    last_st_num: pdu.st_num,
                    last_seen: Instant::now(),
                    tal: Duration::from_millis(pdu.time_allowed_to_live as u64),
                },
            );
            state_change
        };

        (self.handler)(Event::Data {
            frame,
            pdu,
            state_change,
        });
    }

    fn report_auth_fail(&self, frame: &Frame) {
        if let Some(cb) = &self.cfg.on_auth_fail {
            cb(frame);
        }
    }

    /// Fires timeout events for publishers whose keep-alives stopped
    /// (Go `checkTimeouts`).
    pub fn check_timeouts(&self) {
        let now = Instant::now();
        let lost: Vec<String> = {
            let mut tracked = self.tracked.lock().expect("subscriber lock poisoned");
            let lost: Vec<String> = tracked
                .iter()
                .filter(|(_, t)| {
                    !t.tal.is_zero() && now.saturating_duration_since(t.last_seen) > t.tal
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in &lost {
                tracked.remove(key);
            }
            lost
        };
        for gocb_ref in lost {
            (self.handler)(Event::TimedOut { gocb_ref });
        }
    }

    /// Reads and dispatches frames until `cancel` is triggered or the
    /// transport closes (Go `Run`).
    ///
    /// The Go version fed frames through a channel from a reader goroutine so
    /// its select could also service the supervision ticker; `tokio::select!`
    /// awaits the transport and the ticker directly.
    pub async fn run(&self, cancel: CancellationToken) -> Result<()> {
        let transport = match &self.transport {
            Some(t) => t,
            None => return Ok(()), // detached subscriber: nothing to read
        };
        let mut ticker = tokio::time::interval(SUPERVISION_TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = ticker.tick() => self.check_timeouts(),
                received = transport.receive() => match received {
                    Ok(raw) => self.handle(&raw),
                    Err(L2Error::Closed) => return Ok(()),
                    Err(e) => return Err(e.into()),
                },
            }
        }
    }

    /// Returns the control block references currently being supervised.
    pub fn tracked_refs(&self) -> Vec<String> {
        let mut refs: Vec<String> = self
            .tracked
            .lock()
            .expect("subscriber lock poisoned")
            .keys()
            .cloned()
            .collect();
        refs.sort();
        refs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::DEFAULT_DST_MAC;
    use crate::publisher::{Publisher, PublisherConfig};
    use iec61850_l2::LoopbackBus;
    use iec61850_model::{Timestamp, Value};
    use iec61850_security::HmacAuthenticator;
    use tokio::sync::mpsc;

    fn channel_handler() -> (mpsc::UnboundedSender<Event>, mpsc::UnboundedReceiver<Event>) {
        mpsc::unbounded_channel()
    }

    fn raw_frame(gocb_ref: &str, conf_rev: u32, st_num: u32, app_id: u16) -> Vec<u8> {
        let pdu = Pdu {
            gocb_ref: gocb_ref.into(),
            conf_rev,
            st_num,
            t: Timestamp::now(),
            ..Default::default()
        };
        Frame {
            dst_mac: DEFAULT_DST_MAC,
            app_id,
            apdu: pdu.encode_apdu(),
            ..Default::default()
        }
        .marshal()
    }

    /// Port of `TestPubSubStateChange`.
    #[tokio::test]
    async fn pub_sub_state_change() {
        use std::sync::atomic::{AtomicI64, Ordering};
        let bus = LoopbackBus::new();
        let value = Arc::new(AtomicI64::new(0));
        let v = Arc::clone(&value);

        let publisher = Publisher::new(
            PublisherConfig {
                gocb_ref: "IED1/LLN0$GO$gcb01".into(),
                go_id: "gcb01".into(),
                conf_rev: 1,
                app_id: 0x0001,
                min_time: Duration::from_millis(2),
                max_time: Duration::from_millis(20),
                ..Default::default()
            },
            bus.port(),
            Arc::new(move || vec![Value::Int(v.load(Ordering::SeqCst))]),
        );

        let (tx, mut events) = channel_handler();
        let subscriber = Subscriber::new(
            SubscriberConfig::for_gocb("IED1/LLN0$GO$gcb01").with_conf_rev(1),
            bus.port(),
            move |e| {
                let _ = tx.send(e);
            },
        );

        let cancel = CancellationToken::new();
        let sub_task = {
            let s = Arc::clone(&subscriber);
            let c = cancel.clone();
            tokio::spawn(async move { s.run(c).await })
        };
        let pub_task = {
            let p = Arc::clone(&publisher);
            let c = cancel.clone();
            tokio::spawn(async move { p.run(c).await })
        };

        // The first accepted event is a state change: a new stream.
        let first = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("an event should arrive")
            .expect("channel open");
        assert!(
            first.is_state_change(),
            "first event should be a state change"
        );
        assert_eq!(first.pdu().unwrap().conf_rev, 1);

        // Trigger a value change and expect stNum to advance.
        value.store(1, Ordering::SeqCst);
        publisher.trigger();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let e = tokio::time::timeout_at(deadline, events.recv())
                .await
                .expect("did not observe state change after trigger")
                .expect("channel open");
            if let Event::Data {
                pdu,
                state_change: true,
                ..
            } = &e
            {
                if pdu.st_num >= 2 {
                    assert_eq!(pdu.values, vec![Value::Int(1)]);
                    break;
                }
            }
        }
        cancel.cancel();
        let _ = sub_task.await;
        let _ = pub_task.await;
    }

    /// Port of `TestConfRevMismatchRejected`.
    #[test]
    fn conf_rev_mismatch_rejected() {
        let sub = Subscriber::detached(SubscriberConfig::for_gocb("x").with_conf_rev(1), |_| {
            panic!("must not accept")
        });
        let raw = raw_frame("x", 99, 1, 1);
        let frame = Frame::unmarshal(&raw).unwrap();
        let pdu = Pdu::decode_apdu(&frame.apdu).unwrap();
        assert_eq!(sub.accept(&frame, &pdu), Err(Reject::ConfRevMismatch));
        // handle() drops it silently.
        sub.handle(&raw);
    }

    #[test]
    fn gocb_and_app_id_filters() {
        let sub = Subscriber::detached(
            SubscriberConfig {
                gocb_ref: Some("want".into()),
                app_id: Some(7),
                ..Default::default()
            },
            |_| {},
        );
        let raw = raw_frame("other", 0, 1, 7);
        let f = Frame::unmarshal(&raw).unwrap();
        let p = Pdu::decode_apdu(&f.apdu).unwrap();
        assert_eq!(sub.accept(&f, &p), Err(Reject::GocbRefMismatch));

        let raw = raw_frame("want", 0, 1, 9);
        let f = Frame::unmarshal(&raw).unwrap();
        let p = Pdu::decode_apdu(&f.apdu).unwrap();
        assert_eq!(sub.accept(&f, &p), Err(Reject::AppIdMismatch));

        let raw = raw_frame("want", 0, 1, 7);
        let f = Frame::unmarshal(&raw).unwrap();
        let p = Pdu::decode_apdu(&f.apdu).unwrap();
        assert_eq!(sub.accept(&f, &p), Ok(()));
    }

    #[test]
    fn keep_alive_is_not_a_state_change() {
        let (tx, mut rx) = channel_handler();
        let sub = Subscriber::detached(SubscriberConfig::default(), move |e| {
            let _ = tx.send(e);
        });
        sub.handle(&raw_frame("x", 0, 5, 1));
        assert!(rx.try_recv().unwrap().is_state_change(), "new stream");
        sub.handle(&raw_frame("x", 0, 5, 1));
        assert!(!rx.try_recv().unwrap().is_state_change(), "same stNum");
        sub.handle(&raw_frame("x", 0, 6, 1));
        assert!(rx.try_recv().unwrap().is_state_change(), "stNum advanced");
    }

    #[test]
    fn malformed_frames_are_dropped() {
        let sub =
            Subscriber::detached(SubscriberConfig::default(), |_| panic!("must not dispatch"));
        sub.handle(&[]);
        sub.handle(&[0u8; 20]); // wrong Ethertype
        let mut bad_apdu = Frame {
            app_id: 1,
            apdu: vec![0xFF, 0xFF],
            ..Default::default()
        }
        .marshal();
        bad_apdu.truncate(bad_apdu.len() - 1);
        sub.handle(&bad_apdu);
    }

    /// Port of `TestGOOSEAuthentication`.
    #[tokio::test]
    async fn authentication_accepts_right_key_and_rejects_wrong() {
        let good: Arc<dyn Authenticator> = Arc::new(HmacAuthenticator::new(
            b"group-key-0123456789abcdef012345".to_vec(),
            16,
        ));
        let bad: Arc<dyn Authenticator> = Arc::new(HmacAuthenticator::new(
            b"wrong-key-000000000000000000000000".to_vec(),
            16,
        ));

        let bus = LoopbackBus::new();
        let publisher = Publisher::new(
            PublisherConfig {
                gocb_ref: "IED1/LLN0$GO$gcb01".into(),
                conf_rev: 1,
                app_id: 1,
                auth: Some(Arc::clone(&good)),
                min_time: Duration::from_millis(2),
                max_time: Duration::from_millis(20),
                ..Default::default()
            },
            bus.port(),
            Arc::new(|| vec![Value::Bool(true), Value::Int(5)]),
        );

        let (tx, mut accepted) = channel_handler();
        let ok_sub = Subscriber::new(
            SubscriberConfig::for_gocb("IED1/LLN0$GO$gcb01").with_auth(Arc::clone(&good), true),
            bus.port(),
            move |e| {
                let _ = tx.send(e);
            },
        );

        let (fail_tx, mut auth_fails) = mpsc::unbounded_channel::<()>();
        let bad_sub = Subscriber::new(
            SubscriberConfig {
                gocb_ref: Some("IED1/LLN0$GO$gcb01".into()),
                auth: Some(Arc::clone(&bad)),
                require_auth: true,
                on_auth_fail: Some(Arc::new(move |_| {
                    let _ = fail_tx.send(());
                })),
                ..Default::default()
            },
            bus.port(),
            |_| panic!("subscriber with the wrong key must not accept a frame"),
        );

        let cancel = CancellationToken::new();
        for task in [
            {
                let s = Arc::clone(&ok_sub);
                let c = cancel.clone();
                tokio::spawn(async move { s.run(c).await })
            },
            {
                let s = Arc::clone(&bad_sub);
                let c = cancel.clone();
                tokio::spawn(async move { s.run(c).await })
            },
            {
                let p = Arc::clone(&publisher);
                let c = cancel.clone();
                tokio::spawn(async move { p.run(c).await })
            },
        ] {
            drop(task); // detached: cancelled through the token below
        }

        let e = tokio::time::timeout(Duration::from_secs(2), accepted.recv())
            .await
            .expect("authenticated subscriber received no frame")
            .unwrap();
        assert_eq!(e.pdu().unwrap().values[0], Value::Bool(true));

        tokio::time::timeout(Duration::from_secs(2), auth_fails.recv())
            .await
            .expect("wrong-key subscriber should have reported an auth failure");
        cancel.cancel();
    }

    /// Port of `TestGOOSEUnsignedRejectedWhenRequired`.
    #[test]
    fn unsigned_frame_rejected_when_auth_required() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let auth: Arc<dyn Authenticator> = Arc::new(HmacAuthenticator::new(b"k".to_vec(), 16));
        let accepted = Arc::new(AtomicUsize::new(0));
        let fails = Arc::new(AtomicUsize::new(0));

        let a = Arc::clone(&accepted);
        let f = Arc::clone(&fails);
        let sub = Subscriber::detached(
            SubscriberConfig {
                auth: Some(auth),
                require_auth: true,
                on_auth_fail: Some(Arc::new(move |_| {
                    f.fetch_add(1, Ordering::SeqCst);
                })),
                ..Default::default()
            },
            move |_| {
                a.fetch_add(1, Ordering::SeqCst);
            },
        );
        // A publisher without auth.
        sub.handle(&raw_frame("x", 0, 1, 1));
        assert_eq!(accepted.load(Ordering::SeqCst), 0);
        assert_eq!(fails.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn unsigned_frame_accepted_when_auth_optional() {
        let (tx, mut rx) = channel_handler();
        let auth: Arc<dyn Authenticator> = Arc::new(HmacAuthenticator::new(b"k".to_vec(), 16));
        let sub = Subscriber::detached(
            SubscriberConfig {
                auth: Some(auth),
                require_auth: false,
                ..Default::default()
            },
            move |e| {
                let _ = tx.send(e);
            },
        );
        sub.handle(&raw_frame("x", 0, 1, 1));
        assert!(rx.try_recv().is_ok(), "optional auth must let it through");
    }

    #[tokio::test]
    async fn supervision_reports_the_lost_control_block() {
        let (tx, mut rx) = channel_handler();
        let sub = Subscriber::detached(SubscriberConfig::default(), move |e| {
            let _ = tx.send(e);
        });

        // A PDU with a 10 ms timeAllowedToLive.
        let pdu = Pdu {
            gocb_ref: "lost-one".into(),
            time_allowed_to_live: 10,
            st_num: 1,
            t: Timestamp::now(),
            ..Default::default()
        };
        let raw = Frame {
            app_id: 1,
            apdu: pdu.encode_apdu(),
            ..Default::default()
        }
        .marshal();
        sub.handle(&raw);
        let _ = rx.try_recv();
        assert_eq!(sub.tracked_refs(), vec!["lost-one".to_string()]);

        tokio::time::sleep(Duration::from_millis(30)).await;
        sub.check_timeouts();
        match rx.try_recv().expect("a timeout event") {
            Event::TimedOut { gocb_ref } => assert_eq!(gocb_ref, "lost-one"),
            other => panic!("expected a timeout, got {other:?}"),
        }
        assert!(sub.tracked_refs().is_empty(), "the entry is forgotten");
        // A second sweep reports nothing further.
        sub.check_timeouts();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn zero_time_allowed_to_live_never_times_out() {
        let (tx, mut rx) = channel_handler();
        let sub = Subscriber::detached(SubscriberConfig::default(), move |e| {
            let _ = tx.send(e);
        });
        sub.handle(&raw_frame("x", 0, 1, 1)); // no TAL set
        let _ = rx.try_recv();
        sub.check_timeouts();
        assert!(rx.try_recv().is_err(), "TAL 0 disables supervision");
    }
}
