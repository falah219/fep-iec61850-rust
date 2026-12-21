//! Streams IEC 61850-9-2LE Sampled Values. By default it uses an in-process
//! loopback bus with a demo subscriber (no hardware); pass `--iface eth0`
//! (Linux, root) to stream on a real NIC. It synthesises a 50 Hz three-phase
//! current and voltage set at 4000 samples per second.
//!
//! ```text
//! cargo run -p iec61850-examples --bin sv_publisher
//! ```

use std::f64::consts::PI;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use iec61850_l2::{RawTransport, SharedTransport, Transport};
use iec61850_model::Quality;
use iec61850_sv::{Channel, Publisher, PublisherConfig, Subscriber, SubscriberConfig, ETHER_TYPE};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(about = "Streams 9-2LE Sampled Values, on a loopback bus or a real NIC")]
struct Args {
    /// Network interface for real SV (Linux, root); empty runs the loopback demo.
    #[arg(long, default_value = "")]
    iface: String,
}

const SAMPLE_RATE: u32 = 4000;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = Args::parse();

    // Four currents and four voltages, in 9-2LE order: Ia Ib Ic In Va Vb Vc Vn.
    let sample_index = Arc::new(AtomicI64::new(0));
    let source = {
        let sample_index = Arc::clone(&sample_index);
        Arc::new(move || {
            let n = sample_index.fetch_add(1, Ordering::Relaxed);
            let phase = 2.0 * PI * 50.0 * n as f64 / SAMPLE_RATE as f64;
            let q = Quality::good();
            let amp = |peak: f64, shift: f64| Channel {
                value: (peak * (phase + shift).sin()) as i32,
                quality: q,
            };
            vec![
                amp(1000.0, 0.0),
                amp(1000.0, -2.094),
                amp(1000.0, 2.094),
                amp(0.0, 0.0), // currents, in mA
                amp(325_000.0, 0.0),
                amp(325_000.0, -2.094),
                amp(325_000.0, 2.094),
                amp(0.0, 0.0), // voltages, in mV
            ]
        })
    };

    let cfg = PublisherConfig {
        sv_id: "IED1_SV".into(),
        conf_rev: 1,
        app_id: 0x4000,
        src_mac: [0x00, 0x11, 0x22, 0x33, 0x44, 0x66],
        vlan_id: 2,
        vlan_prio: 4,
        smp_synch: 2,
        sample_rate: SAMPLE_RATE,
        smp_rate: 80,
        ..Default::default()
    };

    let cancel = CancellationToken::new();
    let transport: SharedTransport = if !args.iface.is_empty() {
        let rt = RawTransport::open(&args.iface, &[ETHER_TYPE])?;
        tracing::info!("streaming real SV on {} at {SAMPLE_RATE} Sa/s", args.iface);
        Arc::new(rt)
    } else {
        let bus = iec61850_l2::LoopbackBus::new();
        let received = Arc::new(AtomicUsize::new(0));
        let sub = Subscriber::new(
            SubscriberConfig {
                sv_id: Some("IED1_SV".into()),
                expected_conf_rev: Some(1),
                ..Default::default()
            },
            bus.port(),
            move |e| {
                let n = received.fetch_add(1, Ordering::Relaxed) + 1;
                if n % 400 == 0 {
                    // About once every 0.1 s.
                    tracing::info!(
                        "SV smpCnt={} Ia={} Va={} gap={}",
                        e.asdu.smp_cnt,
                        e.asdu.channels.first().map(|c| c.value).unwrap_or(0),
                        e.asdu.channels.get(4).map(|c| c.value).unwrap_or(0),
                        e.gap
                    );
                }
            },
        );
        let c = cancel.clone();
        tokio::spawn(async move { sub.run(c).await });
        tracing::info!("loopback SV demo (no hardware needed) — streaming 1s");
        bus.port()
    };

    let publisher = Publisher::new(cfg, Arc::clone(&transport), source);
    {
        let c = cancel.clone();
        tokio::spawn(async move { publisher.run(c).await });
    }

    tokio::time::sleep(Duration::from_secs(1)).await;
    cancel.cancel();
    transport.close().await?;
    Ok(())
}
