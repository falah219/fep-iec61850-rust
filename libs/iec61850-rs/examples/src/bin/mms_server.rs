//! Runs a plain (non-TLS) IEC 61850 MMS server exposing a small model with a
//! breaker and measurements. Point `mms_client` at it.
//!
//! ```text
//! cargo run -p iec61850-examples --bin mms_server
//! ```

use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use iec61850_mms::{Server, ServerConfig};
use iec61850_model::{cdc, LogicalDevice, LogicalNode, Server as ModelServer, Value};
use iec61850_security::{AuditEvent, AuditLogger};

#[derive(Parser)]
#[command(about = "A plain MMS server with a breaker and measurements")]
struct Args {
    /// Listen address.
    #[arg(long, default_value = "127.0.0.1:10102")]
    addr: String,
}

/// Prints audit events; a real deployment would use `security::AuditLog`
/// writing to a file or SIEM.
struct StdoutAudit;

impl AuditLogger for StdoutAudit {
    fn log(&self, e: &AuditEvent<'_>) {
        tracing::info!(
            "AUDIT {} {:<7} {:<40} allowed={} {}",
            e.assoc.map(|a| a.remote_addr.as_str()).unwrap_or("-"),
            e.permission,
            e.object_ref,
            e.allowed,
            e.detail
        );
    }
}

fn build_model() -> Arc<ModelServer> {
    let srv = ModelServer::new("IED1");
    let mmxu = LogicalNode::new("MMXU1", "MMXU")
        .with_do(cdc::mv("Hz", 50.0))
        .with_do(cdc::mv("PhV", 230.0))
        .with_do(cdc::mv("A", 12.5));
    let xcbr = LogicalNode::new("XCBR1", "XCBR").with_do(cdc::dpc("Pos", 2));
    srv.add_logical_device(LogicalDevice::new("SENSORS").with_ln(mmxu).with_ln(xcbr));
    srv
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = Args::parse();
    let model = build_model();

    // A slowly changing frequency, so clients see live data.
    if let Some(hz) = model.object_reference("SENSORS/MMXU1.Hz.mag.f") {
        tokio::spawn(async move {
            let mut t = 0i64;
            loop {
                let _ = hz.set(Value::Float32(50.0 + 0.05 * (t % 3 - 1) as f32));
                t += 1;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        });
    }

    let srv = Server::new(
        ServerConfig::new(model)
            .with_read_timeout(Duration::from_secs(30))
            .with_audit(Arc::new(StdoutAudit)),
    );
    let listener = Server::bind(&args.addr).await?;
    tracing::info!(
        "MMS server listening on {} (domain: SENSORS)",
        listener.local_addr()?
    );

    let serving = {
        let srv = Arc::clone(&srv);
        tokio::spawn(async move { srv.serve(listener).await })
    };
    tokio::signal::ctrl_c().await?;
    tracing::info!("shutting down");
    srv.close();
    serving.abort();
    Ok(())
}
