//! Listens for GOOSE frames on a real interface (Linux, root) and prints each
//! accepted event, including publisher-loss (timeout) supervision.
//!
//! ```text
//! sudo cargo run -p iec61850-examples --bin goose_subscriber -- --iface eth0
//! ```

use std::sync::Arc;

use clap::Parser;
use iec61850_goose::{Event, Subscriber, SubscriberConfig, ETHER_TYPE};
use iec61850_l2::{RawTransport, Transport};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(about = "Captures GOOSE frames from a network interface")]
struct Args {
    /// Network interface to listen on (Linux, root).
    #[arg(long, default_value = "eth0")]
    iface: String,
    /// Accept only this gocbRef; empty accepts all.
    #[arg(long, default_value = "")]
    gocb: String,
    /// Expected confRev; 0 skips the check.
    #[arg(long, default_value_t = 0)]
    confrev: u32,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = Args::parse();

    let transport =
        Arc::new(RawTransport::open(&args.iface, &[ETHER_TYPE]).map_err(|e| {
            format!("raw transport: {e} (GOOSE capture needs Linux + CAP_NET_RAW)")
        })?);

    let sub = Subscriber::new(
        SubscriberConfig {
            gocb_ref: (!args.gocb.is_empty()).then(|| args.gocb.clone()),
            expected_conf_rev: (args.confrev != 0).then_some(args.confrev),
            ..Default::default()
        },
        Arc::clone(&transport) as Arc<dyn Transport>,
        |e| match e {
            Event::TimedOut { gocb_ref } => {
                tracing::warn!("!! publisher timeout on {gocb_ref} (timeAllowedToLive exceeded)")
            }
            Event::Data {
                pdu, state_change, ..
            } => {
                let values: Vec<String> = pdu.values.iter().map(|v| v.to_string()).collect();
                tracing::info!(
                    "GOOSE {} stNum={} sqNum={} change={state_change} test={} values=[{}]",
                    pdu.gocb_ref,
                    pdu.st_num,
                    pdu.sq_num,
                    pdu.test,
                    values.join(", ")
                );
            }
        },
    );

    let cancel = CancellationToken::new();
    {
        let c = cancel.clone();
        tokio::spawn(async move { sub.run(c).await });
    }
    tracing::info!("listening for GOOSE on {}", args.iface);

    tokio::signal::ctrl_c().await?;
    cancel.cancel();
    transport.close().await?;
    Ok(())
}
