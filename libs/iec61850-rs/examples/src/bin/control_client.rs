//! Demonstrates the IEC 61850 control model: an in-process server hosting an
//! SBO-enhanced controllable breaker, and a client performing a full
//! select-before-operate sequence to close it.
//!
//! ```text
//! cargo run -p iec61850-examples --bin control_client
//! ```

use std::sync::Arc;
use std::time::Duration;

use iec61850_mms::{Client, ClientConfig, Server, ServerConfig};
use iec61850_model::{
    cdc, AddCause, ControlCommand, ControlModel, ControlObject, LogicalDevice, LogicalNode,
    Server as ModelServer, Value,
};
use iec61850_security::{AuditEvent, AuditLogger};

struct StdoutAudit;

impl AuditLogger for StdoutAudit {
    fn log(&self, e: &AuditEvent<'_>) {
        tracing::info!(
            "AUDIT {:<7} {:<28} allowed={} {}",
            e.permission,
            e.object_ref,
            e.allowed,
            e.detail
        );
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();

    // Server model: a breaker with a controllable position, open to start.
    let model = ModelServer::new("IED1");
    let mut xcbr = LogicalNode::new("XCBR1", "XCBR");
    let pos = xcbr.push_do(cdc::dpc("Pos", 1));
    model.add_logical_device(LogicalDevice::new("SENSORS").with_ln(xcbr));

    let moved = Arc::clone(&pos);
    model.add_control(
        ControlObject::new("SENSORS/XCBR1.Pos", ControlModel::SboEnhanced).with_apply(
            move |cmd: &ControlCommand| {
                let state = if cmd.ctl_val.as_bool().unwrap_or(false) {
                    2
                } else {
                    1
                };
                if let Some(a) = moved.attr("stVal") {
                    let _ = a.set(Value::Int(state));
                }
                tracing::info!(
                    "[server] breaker moved to {state} by originator {}",
                    cmd.or_cat
                );
                Ok(())
            },
        ),
    );

    let server = Server::new(ServerConfig::new(model).with_audit(Arc::new(StdoutAudit)));
    let listener = Server::bind("127.0.0.1:10104").await?;
    let addr = listener.local_addr()?.to_string();
    let serving = {
        let s = Arc::clone(&server);
        tokio::spawn(async move { s.serve(listener).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;

    let c = Client::dial(&addr, ClientConfig::default()).await?;
    let cmd = ControlCommand::new(true).with_or_cat(3).with_ctl_num(1);

    tracing::info!("[client] direct operate without select (should fail on an SBO model):");
    let cause = c.operate("SENSORS", "XCBR1$CO$Pos", &cmd).await?;
    if cause != AddCause::Success {
        tracing::info!("  rejected as expected: {cause}");
    }

    tracing::info!("[client] select-before-operate to CLOSE the breaker:");
    let cause = c
        .select_before_operate("SENSORS", "XCBR1$CO$Pos", &cmd)
        .await?;
    tracing::info!("  result: {cause}");

    let v = c.read_value("SENSORS", "XCBR1$ST$Pos$stVal").await?;
    tracing::info!("[client] breaker position now = {v} (Dbpos bits; 10 = closed)");

    c.close().await?;
    server.close();
    serving.abort();
    Ok(())
}
