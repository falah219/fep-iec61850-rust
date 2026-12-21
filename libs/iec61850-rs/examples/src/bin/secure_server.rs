//! Runs a hardened IEC 61850 MMS server with the full IEC 62443 control set:
//! mutual TLS (IEC 62351-4) for device and user authentication, role-based
//! access control, and a tamper-evident audit log. It bootstraps a local CA,
//! issues viewer and engineer client certificates, then runs an in-process
//! client showing that a viewer is denied writes while an engineer is allowed.
//!
//! ```text
//! cargo run -p iec61850-examples --bin secure_server
//! ```

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iec61850_mms::{Client, ClientConfig, Server, ServerConfig};
use iec61850_model::{cdc, LogicalDevice, LogicalNode, Server as ModelServer, Value};
use iec61850_security::{client_config, engineer, server_config, viewer, AuditLog, Ca, Rbac};

fn build_model() -> Arc<ModelServer> {
    let srv = ModelServer::new("IED1");
    let xcbr = LogicalNode::new("XCBR1", "XCBR").with_do(cdc::dpc("Pos", 2));
    let mmxu = LogicalNode::new("MMXU1", "MMXU").with_do(cdc::mv("PhV", 230.0));
    srv.add_logical_device(LogicalDevice::new("SENSORS").with_ln(xcbr).with_ln(mmxu));
    srv
}

/// Collects the audit log in memory, so the example can verify its hash chain
/// and print it at the end.
#[derive(Clone, Default)]
struct SharedBuf(Arc<Mutex<Vec<u8>>>);

impl Write for SharedBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("audit buffer poisoned")
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();

    // 1. PKI bootstrap; use your own PKI in production.
    let ca = Ca::new("Demo Substation CA")?;
    let server_cert = ca.issue(
        "ied1.local",
        &["ied1.local", "localhost"],
        &[IpAddr::V4(Ipv4Addr::LOCALHOST)],
    )?;
    let viewer_cert = ca.issue("viewer@ops", &[], &[])?;
    let engineer_cert = ca.issue("engineer@ops", &[], &[])?;

    // 2. RBAC policy (IEC 62351-8 style roles), deny by default.
    let rbac = Arc::new(Rbac::new());
    rbac.add_role(viewer()).add_role(engineer());
    rbac.assign("viewer@ops", &["VIEWER"]);
    rbac.assign("engineer@ops", &["ENGINEER"]);

    // 3. Tamper-evident audit log; raise an alarm on every denial.
    let buf = SharedBuf::default();
    let audit = Arc::new(
        AuditLog::new(buf.clone())
            .with_on_deny(|info| tracing::warn!("SECURITY ALARM: access denied -> {info:?}")),
    );

    // 4. Hardened MMS server, requiring mutual TLS.
    let srv = Server::new(
        ServerConfig::new(build_model())
            .with_tls(server_config(&server_cert, Some(ca.root_store()?))?)
            .with_authorizer(Arc::clone(&rbac) as _)
            .with_audit(Arc::clone(&audit) as _)
            .with_max_conns(50)
            .with_read_timeout(Duration::from_secs(30)),
    );
    let listener = Server::bind("127.0.0.1:10103").await?;
    let addr = listener.local_addr()?.to_string();
    let serving = {
        let s = Arc::clone(&srv);
        tokio::spawn(async move { s.serve(listener).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    tracing::info!("secure MMS server (mutual TLS + RBAC) on {addr}");

    // 5a. Viewer: read allowed, write denied.
    let vc = Client::dial(
        &addr,
        ClientConfig::default().with_tls(
            client_config(Some(&viewer_cert), ca.root_store()?)?,
            "ied1.local",
        ),
    )
    .await?;
    if let Ok(v) = vc.read_value("SENSORS", "MMXU1$MX$PhV$mag$f").await {
        tracing::info!("[viewer] read PhV mag.f = {v}");
    }
    match vc
        .write_value("SENSORS", "XCBR1$ST$Pos$stVal", Value::Int(1))
        .await
    {
        Err(e) => tracing::info!("[viewer] write correctly denied: {e}"),
        Ok(()) => tracing::error!("[viewer] write was NOT denied"),
    }
    vc.close().await?;

    // 5b. Engineer: write allowed.
    let ec = Client::dial(
        &addr,
        ClientConfig::default().with_tls(
            client_config(Some(&engineer_cert), ca.root_store()?)?,
            "ied1.local",
        ),
    )
    .await?;
    match ec
        .write_value("SENSORS", "XCBR1$ST$Pos$stVal", Value::Int(1))
        .await
    {
        Ok(()) => tracing::info!("[engineer] write accepted"),
        Err(e) => tracing::warn!("[engineer] write failed: {e}"),
    }
    ec.close().await?;

    // 6. Verify the audit chain's integrity.
    let bytes = buf.0.lock().expect("audit buffer poisoned").clone();
    let result = iec61850_security::audit::verify_chain(bytes.as_slice());
    tracing::info!(
        "audit records: {}, chain valid: {}",
        result.as_ref().copied().unwrap_or(0),
        result.is_ok()
    );
    println!("audit log:\n{}", String::from_utf8_lossy(&bytes));

    srv.close();
    serving.abort();
    Ok(())
}
