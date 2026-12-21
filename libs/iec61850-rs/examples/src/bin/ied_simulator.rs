//! Runs a single IEC 61850 IED simulator: an MMS server (read, write, browse,
//! reporting, control) plus GOOSE publish and subscribe enforcing a cross-IED
//! interlock. GOOSE is carried over UDP multicast, so several instances in
//! separate processes or hosts interconnect without root.
//!
//! Run two interlocked IEDs, each subscribing to the other through the shared
//! group:
//!
//! ```text
//! cargo run -p iec61850-examples --bin ied_simulator -- --name IED1 --mms 127.0.0.1:10201 --appid 0x1001
//! cargo run -p iec61850-examples --bin ied_simulator -- --name IED2 --mms 127.0.0.1:10202 --appid 0x1002
//! ```
//!
//! Then drive them with the `scada_simulator` binary.

use clap::Parser;
use iec61850_sim::{stdout_logger, Ied, IedConfig};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(about = "An IEC 61850 IED simulator with MMS, reporting, control and GOOSE")]
struct Args {
    /// IED name, also the MMS logical-device domain.
    #[arg(long, default_value = "IED1")]
    name: String,
    /// MMS server listen address.
    #[arg(long, default_value = "127.0.0.1:10201")]
    mms: String,
    /// GOOSE UDP multicast group.
    #[arg(long = "goose-group", default_value = "239.192.0.1:8102")]
    goose_group: String,
    /// This IED's GOOSE APPID, in hex (0x1001) or decimal.
    #[arg(long, default_value = "0x1001", value_parser = parse_u16)]
    appid: u16,
    /// Start with the breaker closed.
    #[arg(long, default_value_t = false)]
    closed: bool,
}

/// Parses an APPID given in hex (`0x1001`) or decimal, as the Go flag did.
fn parse_u16(s: &str) -> Result<u16, String> {
    let s = s.trim();
    let (digits, radix) = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(rest) => (rest, 16),
        None => (s, 10),
    };
    u16::from_str_radix(digits, radix).map_err(|e| format!("invalid APPID {s:?}: {e}"))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = Args::parse();

    let ied = Ied::new(IedConfig {
        name: args.name.clone(),
        mms_addr: args.mms,
        goose_group: args.goose_group,
        app_id: args.appid,
        initial_closed: args.closed,
        transport: None,
        log: Some(stdout_logger()),
    })?;

    let cancel = CancellationToken::new();
    {
        let c = cancel.clone();
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            c.cancel();
        });
    }

    ied.run(cancel).await?;
    tracing::info!("[{}] stopped", args.name);
    Ok(())
}
