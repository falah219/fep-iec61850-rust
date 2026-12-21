//! Publishes a GOOSE stream. By default it uses an in-process loopback bus and
//! also runs a subscriber, so frames are visible without root or hardware.
//! Pass `--iface eth0` (Linux, as root) to publish on a real NIC instead.
//!
//! ```text
//! cargo run -p iec61850-examples --bin goose_publisher
//! sudo cargo run -p iec61850-examples --bin goose_publisher -- --iface eth0
//! ```

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use iec61850_goose::{Event, Publisher, PublisherConfig, Subscriber, SubscriberConfig};
use iec61850_l2::{RawTransport, SharedTransport, Transport};
use iec61850_model::{Quality, Value};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(about = "Publishes GOOSE, on a loopback bus or a real NIC")]
struct Args {
    /// Network interface for real GOOSE (Linux, root); empty runs the loopback demo.
    #[arg(long, default_value = "")]
    iface: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = Args::parse();

    let cfg = PublisherConfig {
        gocb_ref: "IED1SENSORS/LLN0$GO$gcb01".into(),
        go_id: "gcb01".into(),
        data_set: "IED1SENSORS/LLN0$AnalogValues".into(),
        conf_rev: 1,
        app_id: 0x0001,
        src_mac: [0x00, 0x11, 0x22, 0x33, 0x44, 0x55],
        vlan_id: 1,
        vlan_prio: 4,
        min_time: Duration::from_millis(10),
        max_time: Duration::from_secs(1),
        ..Default::default()
    };

    // The published dataset: breaker position (bool) plus a measurement.
    let trip = Arc::new(AtomicBool::new(false));
    let current = Arc::new(AtomicU32::new(12.5f32.to_bits()));
    let source = {
        let (trip, current) = (Arc::clone(&trip), Arc::clone(&current));
        Arc::new(move || {
            vec![
                Value::Bool(trip.load(Ordering::Relaxed)),
                Value::Float32(f32::from_bits(current.load(Ordering::Relaxed))),
                Value::Quality(Quality::good()),
            ]
        })
    };

    let cancel = CancellationToken::new();
    let transport: SharedTransport = if !args.iface.is_empty() {
        let rt = RawTransport::open(&args.iface, &[iec61850_goose::ETHER_TYPE])?;
        tracing::info!("publishing real GOOSE on {}", args.iface);
        Arc::new(rt)
    } else {
        let bus = iec61850_l2::LoopbackBus::new();
        // Run a demo subscriber on the same bus.
        let sub = Subscriber::new(
            SubscriberConfig {
                expected_conf_rev: Some(1),
                ..Default::default()
            },
            bus.port(),
            |e| match e {
                Event::TimedOut { gocb_ref } => {
                    tracing::warn!("subscriber: publisher TIMEOUT on {gocb_ref}")
                }
                Event::Data {
                    pdu, state_change, ..
                } => {
                    let values: Vec<String> = pdu.values.iter().map(|v| v.to_string()).collect();
                    tracing::info!(
                        "subscriber: stNum={} sqNum={} change={state_change} values=[{}]",
                        pdu.st_num,
                        pdu.sq_num,
                        values.join(", ")
                    );
                }
            },
        );
        let c = cancel.clone();
        tokio::spawn(async move { sub.run(c).await });
        tracing::info!("loopback GOOSE demo (no hardware needed)");
        bus.port()
    };

    let publisher = Publisher::new(cfg, Arc::clone(&transport), source);
    {
        let p = Arc::clone(&publisher);
        let c = cancel.clone();
        tokio::spawn(async move { p.run(c).await });
    }

    // After 2s, simulate a protection trip, which triggers a state change.
    tokio::time::sleep(Duration::from_secs(2)).await;
    trip.store(true, Ordering::Relaxed);
    current.store(480.0f32.to_bits(), Ordering::Relaxed);
    publisher.trigger();
    tracing::info!(">>> protection TRIP: state change published");

    tokio::time::sleep(Duration::from_secs(2)).await;
    cancel.cancel();
    transport.close().await?;
    Ok(())
}
