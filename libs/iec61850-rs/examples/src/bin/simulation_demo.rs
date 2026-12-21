//! Runs a complete IEC 61850 substation scenario in a single process: two IED
//! simulators interconnected by GOOSE, and a SCADA master that receives their
//! reports and operates their breakers. It shows the cross-IED interlock
//! (closing one breaker blocks closing the other over GOOSE) and MMS reporting
//! and control end to end, with no separate processes, root or network setup.
//!
//! ```text
//! cargo run -p iec61850-examples --bin simulation_demo
//! ```
//!
//! For the multi-process version, run `ied_simulator` twice and
//! `scada_simulator`.

use std::sync::Arc;
use std::time::Duration;

use iec61850_l2::LoopbackBus;
use iec61850_mms::{Report, Server as MmsServer};
use iec61850_model::AddCause;
use iec61850_sim::{reason_name, stdout_logger, Ied, IedConfig, Master, ReportSink, SimError};
use tokio_util::sync::CancellationToken;

/// Takes an ephemeral port, then hands it to the IED about to bind it.
///
/// The Go demo passed `127.0.0.1:0` and polled `MMSServer().Addr()` until the
/// listener appeared; asking the OS for the port up front is deterministic.
async fn free_addr() -> Result<String, Box<dyn std::error::Error>> {
    let listener = MmsServer::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    drop(listener);
    Ok(addr)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_target(false)
        .without_time()
        .init();

    // A shared in-process GOOSE bus for the two IEDs.
    let bus = LoopbackBus::new();
    let addr1 = free_addr().await?;
    let addr2 = free_addr().await?;

    let ied1 = Ied::new(
        IedConfig::new("IED1", &addr1)
            .with_app_id(0x1001)
            .with_transport(bus.port())
            .with_log(stdout_logger()),
    )?;
    let ied2 = Ied::new(
        IedConfig::new("IED2", &addr2)
            .with_app_id(0x1002)
            .with_transport(bus.port())
            .with_log(stdout_logger()),
    )?;

    let cancel = CancellationToken::new();
    for ied in [&ied1, &ied2] {
        let ied = Arc::clone(ied);
        let c = cancel.clone();
        tokio::spawn(async move {
            if let Err(e) = ied.run(c).await {
                tracing::error!("IED stopped: {e}");
            }
        });
    }
    tokio::time::sleep(Duration::from_millis(200)).await;

    let sink: ReportSink = Arc::new(|ied: &str, r: Report| {
        let reason = r
            .reasons
            .first()
            .map(|&c| reason_name(c))
            .unwrap_or("update");
        let values: Vec<String> = r.values.iter().map(|v| v.to_string()).collect();
        tracing::info!(
            "[SCADA] REPORT from {ied:<5} seq={:<3} reason={reason:<20} values=[{}]",
            r.seq_num,
            values.join(", ")
        );
    });
    let master = Master::new(Some(stdout_logger()), Some(sink));
    master.connect("IED1", &addr1).await?;
    master.connect("IED2", &addr2).await?;
    master.enable_reports().await;

    tokio::time::sleep(Duration::from_millis(400)).await;
    master.general_interrogation("IED1").await?;
    master.general_interrogation("IED2").await?;
    tokio::time::sleep(Duration::from_millis(600)).await;
    println!("\n{}", master.dashboard_string().await);

    tracing::info!(">>> SCADA closes IED1 breaker");
    log_cause(master.operate("IED1", true).await);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    println!("\n{}", master.dashboard_string().await);

    tracing::info!(">>> SCADA tries to close IED2 breaker (IED1's GOOSE has interlocked it)");
    log_cause(master.operate("IED2", true).await);
    tokio::time::sleep(Duration::from_millis(800)).await;

    tracing::info!(">>> SCADA opens IED1 breaker (clears the interlock)");
    log_cause(master.operate("IED1", false).await);
    tokio::time::sleep(Duration::from_millis(1200)).await;

    tracing::info!(">>> SCADA closes IED2 breaker (now permitted)");
    log_cause(master.operate("IED2", true).await);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    println!("\n{}", master.dashboard_string().await);

    tracing::info!("demo complete");
    master.close().await;
    cancel.cancel();
    Ok(())
}

fn log_cause(result: Result<AddCause, SimError>) {
    match result {
        Err(e) => tracing::warn!("[SCADA]   control error: {e}"),
        Ok(AddCause::Success) => tracing::info!("[SCADA]   control OK"),
        Ok(cause) => tracing::warn!("[SCADA]   control REJECTED: {cause}"),
    }
}
