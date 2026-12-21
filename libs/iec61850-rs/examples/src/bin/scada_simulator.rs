//! A SCADA master / station HMI simulator. It connects to one or more IED
//! simulators over MMS, enables their report control blocks, prints incoming
//! reports, and issues select-before-operate breaker controls.
//!
//! Modes:
//! - `--demo` runs an automated sequence (connect, subscribe, general
//!   interrogation, close IED1, attempt to close IED2 — blocked by the GOOSE
//!   interlock — reopen, retry).
//! - otherwise it is interactive: type `help`, `list`, `dash`, `read`, `open`,
//!   `close`, `gi`.
//!
//! ```text
//! cargo run -p iec61850-examples --bin scada_simulator -- \
//!     --ied "IED1=127.0.0.1:10201,IED2=127.0.0.1:10202" --demo
//! ```

use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use iec61850_mms::Report;
use iec61850_model::AddCause;
use iec61850_sim::{reason_name, Master, ReportSink, SimError};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Parser)]
#[command(about = "A SCADA master driving IEC 61850 IED simulators")]
struct Args {
    /// Comma-separated `name=address` list.
    #[arg(long, default_value = "IED1=127.0.0.1:10201,IED2=127.0.0.1:10202")]
    ied: String,
    /// Run the automated demo instead of interactive mode.
    #[arg(long, default_value_t = false)]
    demo: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = Args::parse();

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
    let master = Master::new(Some(iec61850_sim::stdout_logger()), Some(sink));

    for spec in args.ied.split(',') {
        let spec = spec.trim();
        if spec.is_empty() {
            continue;
        }
        let (name, addr) = spec.split_once('=').unwrap_or((spec, spec));
        match master.connect(name, addr).await {
            Ok(()) => tracing::info!("[SCADA] connected to {name} at {addr}"),
            Err(e) => tracing::warn!("[SCADA] connect {name} ({addr}): {e}"),
        }
    }
    if master.names().await.is_empty() {
        return Err("[SCADA] no IEDs connected".into());
    }

    master.enable_reports().await;
    if args.demo {
        run_demo(&master).await;
    } else {
        interactive(&master).await?;
    }
    master.close().await;
    Ok(())
}

async fn run_demo(m: &Arc<Master>) {
    let names = m.names().await;
    tracing::info!("[SCADA] demo across IEDs: {names:?}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    for n in &names {
        let _ = m.general_interrogation(n).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    println!("\n{}", m.dashboard_string().await);

    if let Some(first) = names.first() {
        tracing::info!("[SCADA] --- close first IED's breaker ---");
        report(m.operate(first, true).await);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        println!("\n{}", m.dashboard_string().await);
    }
    if names.len() >= 2 {
        let (first, second) = (&names[0], &names[1]);
        tracing::info!("[SCADA] --- try to close second IED (interlocked via GOOSE) ---");
        report(m.operate(second, true).await);
        tokio::time::sleep(Duration::from_secs(1)).await;
        tracing::info!("[SCADA] --- open first IED (clears the interlock) ---");
        report(m.operate(first, false).await);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        tracing::info!("[SCADA] --- now close second IED (interlock cleared) ---");
        report(m.operate(second, true).await);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        println!("\n{}", m.dashboard_string().await);
    }
    tracing::info!("[SCADA] streaming reports for 3s...");
    tokio::time::sleep(Duration::from_secs(3)).await;
}

fn report(result: Result<AddCause, SimError>) {
    match result {
        Err(e) => tracing::warn!("[SCADA]   control error: {e}"),
        Ok(AddCause::Success) => tracing::info!("[SCADA]   control OK"),
        Ok(cause) => tracing::warn!("[SCADA]   control REJECTED: {cause}"),
    }
}

async fn interactive(m: &Arc<Master>) -> std::io::Result<()> {
    print_help();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        let mut out = tokio::io::stdout();
        out.write_all(b"scada> ").await?;
        out.flush().await?;
        let Some(line) = lines.next_line().await? else {
            return Ok(());
        };
        let f: Vec<&str> = line.split_whitespace().collect();
        match f.as_slice() {
            [] => continue,
            ["help"] | ["?"] => print_help(),
            ["list"] => {
                for n in m.names().await {
                    println!("  {n}");
                }
            }
            ["dash"] | ["dashboard"] => println!("\n{}", m.dashboard_string().await),
            ["gi", ied] => {
                if let Err(e) = m.general_interrogation(ied).await {
                    println!("  {e}");
                }
            }
            ["close", ied] => report(m.operate(ied, true).await),
            ["open", ied] => report(m.operate(ied, false).await),
            ["read", ied, item] => match m.read(ied, item).await {
                Ok(v) => println!("  {ied} {item} = {v}"),
                Err(e) => println!("  read error: {e}"),
            },
            ["quit"] | ["exit"] => return Ok(()),
            [cmd, ..] => println!("  unknown command {cmd:?} (try 'help')"),
        }
    }
}

fn print_help() {
    println!(
        r#"
Commands:
  list                 list connected IEDs
  dash                 read and print a dashboard of all IEDs
  gi <IED>             general interrogation (request a full report)
  read <IED> <item>    read an MMS item, e.g. read IED1 MMXU1$MX$Hz$mag$f
  close <IED>          close the breaker (select-before-operate)
  open <IED>           open the breaker
  quit                 exit
"#
    );
}
