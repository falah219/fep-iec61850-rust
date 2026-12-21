//! Demonstrates IEC 61850 reporting: an in-process server hosts a buffered
//! report control block over a dataset, and a client enables the report and
//! prints the data-change and integrity reports it receives as the server's
//! measurements change.
//!
//! ```text
//! cargo run -p iec61850-examples --bin report_client
//! ```

use std::sync::Arc;
use std::time::Duration;

use iec61850_mms::report::reason;
use iec61850_mms::{Client, ClientConfig, ReportControl, Server, ServerConfig};
use iec61850_model::{cdc, DataSet, LogicalDevice, LogicalNode, Server as ModelServer, Value};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();

    let model = ModelServer::new("IED1");
    let mmxu = LogicalNode::new("MMXU1", "MMXU")
        .with_do(cdc::mv("Hz", 50.0))
        .with_do(cdc::mv("PhV", 230.0));
    model.add_logical_device(LogicalDevice::new("SENSORS").with_ln(mmxu));

    let ds = DataSet::from_refs(
        "AnalogValues",
        &model,
        &["SENSORS/MMXU1.Hz.mag.f", "SENSORS/MMXU1.PhV.mag.f"],
    );

    let server = Server::new(ServerConfig::new(Arc::clone(&model)));
    let mut rc = ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds);
    rc.conf_rev = 1;
    rc.trg_ops = reason::DATA_CHANGE | reason::GI;
    rc.integrity_period = Duration::from_secs(1);
    rc.buf_time = Duration::from_millis(50);
    server.add_report_control(rc);

    let listener = Server::bind("127.0.0.1:10105").await?;
    let addr = listener.local_addr()?.to_string();
    let serving = {
        let s = Arc::clone(&server);
        tokio::spawn(async move { s.serve(listener).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Vary the frequency, so the client sees data-change reports.
    if let Some(f) = model.object_reference("SENSORS/MMXU1.Hz.mag.f") {
        tokio::spawn(async move {
            for i in 0.. {
                let _ = f.set(Value::Float32(50.0 + 0.1 * ((i as f64) / 3.0).sin() as f32));
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });
    }

    let c = Client::dial(&addr, ClientConfig::default()).await?;
    c.on_report(|r| {
        let reason = match r.reasons.first() {
            Some(&reason::DATA_CHANGE) => "data-change",
            Some(&reason::INTEGRITY) => "integrity",
            Some(&reason::GI) => "general-interrogation",
            _ => "?",
        };
        let values: Vec<String> = r.values.iter().map(|v| v.to_string()).collect();
        tracing::info!(
            "REPORT seq={} reason={reason:<20} values=[{}]",
            r.seq_num,
            values.join(", ")
        );
    });

    c.enable_report("SENSORS", "LLN0$BR$brcb01").await?;
    tracing::info!("report enabled; requesting general interrogation, then streaming for 3s");
    c.general_interrogation("SENSORS", "LLN0$BR$brcb01").await?;

    tokio::time::sleep(Duration::from_secs(3)).await;
    c.close().await?;
    server.close();
    serving.abort();
    Ok(())
}
