//! Connects to the `mms_server` example, browses the object model, reads a few
//! values and writes the breaker position.
//!
//! ```text
//! cargo run -p iec61850-examples --bin mms_client
//! ```

use clap::Parser;
use iec61850_mms::{Client, ClientConfig};
use iec61850_model::Value;

#[derive(Parser)]
#[command(about = "Browses, reads and writes against an MMS server")]
struct Args {
    /// MMS server address.
    #[arg(long, default_value = "127.0.0.1:10102")]
    addr: String,
    /// Logical device (MMS domain) to browse.
    #[arg(long, default_value = "SENSORS")]
    domain: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = Args::parse();

    let c = Client::dial(&args.addr, ClientConfig::default()).await?;

    let names = c.get_name_list(&args.domain).await?;
    tracing::info!("{} contains {} objects:", args.domain, names.len());
    for n in &names {
        tracing::info!("  {n}");
    }

    for item in [
        "MMXU1$MX$Hz$mag$f",
        "MMXU1$MX$PhV$mag$f",
        "XCBR1$ST$Pos$stVal",
    ] {
        match c.read_value(&args.domain, item).await {
            Ok(v) => tracing::info!("read {item:<24} = {v}"),
            Err(e) => tracing::warn!("read {item}: {e}"),
        }
    }

    tracing::info!("writing XCBR1 Pos.stVal = 1 (open)");
    c.write_value(&args.domain, "XCBR1$ST$Pos$stVal", Value::Int(1))
        .await?;
    let v = c.read_value(&args.domain, "XCBR1$ST$Pos$stVal").await?;
    tracing::info!("read back XCBR1 Pos.stVal = {v}");

    c.close().await?;
    Ok(())
}
