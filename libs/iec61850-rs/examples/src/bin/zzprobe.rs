//! Probes a third-party IEC 61850 server over the full OSI stack: it browses
//! the named logical devices, reads every status and measurand data object in
//! pages, and prints each value with the validity taken from its quality bit
//! string.
//!
//! ```text
//! cargo run -p iec61850-examples --bin zzprobe -- --addr 192.168.212.14:102
//! ```

use std::time::Duration;

use clap::Parser;
use iec61850_mms::{Client, ClientConfig, ObjectName, TypedData, TypedResult};

#[derive(Parser)]
#[command(about = "Reads the status and measurand objects of a third-party IED")]
struct Args {
    /// Server address.
    #[arg(long, default_value = "192.168.212.14:102")]
    addr: String,
    /// Logical devices (MMS domains) to probe.
    #[arg(
        long,
        value_delimiter = ',',
        default_value = "iec61850SC01_LD0,iec61850SYSTEM"
    )]
    domains: Vec<String>,
    /// How many items to read per request.
    #[arg(long, default_value_t = 20)]
    page: usize,
}

/// The validity of a value, read from the quality bit string among its
/// children: the first two bits are the validity field, and `00` is good.
fn validity(data: &TypedData) -> &'static str {
    for child in data.children() {
        if let TypedData::BitString { bits, .. } = child {
            if bits.len() >= 13 {
                return if !bits[0] && !bits[1] { "GOOD" } else { "inv" };
            }
        }
    }
    "?"
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();

    let c = match Client::dial(
        &args.addr,
        ClientConfig::full_stack()
            .with_dial_timeout(Duration::from_secs(4))
            .with_request_timeout(Duration::from_secs(5)),
    )
    .await
    {
        Ok(c) => c,
        Err(e) => {
            println!("dial: {e}");
            return Ok(());
        }
    };

    for ld in &args.domains {
        let items = c.get_name_list(ld).await.unwrap_or_default();
        // Keep the LN$FC$DO status and measurand objects, read as a whole.
        let dos: Vec<&String> = items
            .iter()
            .filter(|it| {
                let p: Vec<&str> = it.split('$').collect();
                p.len() == 3 && (p[1] == "ST" || p[1] == "MX")
            })
            .collect();

        for page in dos.chunks(args.page.max(1)) {
            let names: Vec<ObjectName> = page
                .iter()
                .map(|d| ObjectName::new(ld.as_str(), d.as_str()))
                .collect();
            let results = match c.read_typed(&names).await {
                Ok(r) => r,
                Err(e) => {
                    println!("ERR {e}");
                    continue;
                }
            };
            for (item, result) in page.iter().zip(results) {
                let TypedResult::Success(data) = result else {
                    continue;
                };
                if item.ends_with("$Beh") || item.ends_with("$Mod") {
                    continue;
                }
                println!(
                    "{:<5} {}/{item} = {data}",
                    validity(&data),
                    ld.strip_prefix("iec61850").unwrap_or(ld)
                );
            }
        }
    }
    c.close().await?;
    Ok(())
}
