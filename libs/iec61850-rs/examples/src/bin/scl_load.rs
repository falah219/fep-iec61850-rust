//! Parses an SCL/SCD file, builds the runtime model for an IED, and prints the
//! logical devices, a sample value, and the GOOSE/SV network configuration
//! taken from the Communication section.
//!
//! ```text
//! cargo run -p iec61850-examples --bin scl_load -- --file testdata/example.scd
//! ```

use clap::Parser;
use iec61850_scl::Scl;

#[derive(Parser)]
#[command(about = "Parses an SCL file and prints the model it describes")]
struct Args {
    /// Path to an SCL/SCD/ICD/CID file.
    #[arg(long, default_value = "testdata/example.scd")]
    file: String,
    /// IED name; empty selects the first IED.
    #[arg(long, default_value = "")]
    ied: String,
}

fn mac(m: &[u8; 6]) -> String {
    m.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let doc = Scl::parse_file(&args.file)?;
    println!(
        "SCL {:?} (version {} revision {})",
        doc.header.id, doc.header.version, doc.header.revision
    );
    println!("IEDs: {}", doc.ieds.len());

    let srv = doc.build_server(&args.ied)?;
    println!("\nRuntime model for IED {:?}:", srv.ied_name);
    for ld in srv.logical_devices() {
        println!("  LD {}", ld.name);
        for ln in &ld.logical_nodes {
            for obj in &ln.data_objects {
                println!("    {}.{} ({})", ln.name, obj.name, obj.cdc);
            }
        }
    }

    if let Some(first) = srv.logical_devices().first() {
        let reference = format!("{}/MMXU1.PhV.cVal.mag.f", first.name);
        if let Some(attr) = srv.object_reference(&reference) {
            println!("\nConfigured PhV magnitude = {}", attr.get());
        }
    }

    println!("\nGOOSE control blocks (from Communication):");
    for g in doc.gse_configs() {
        println!(
            "  {}/{}  MAC={}  APPID=0x{:04x}  VLAN={}/pri{}",
            g.ied_name,
            g.cb_name,
            mac(&g.mac),
            g.app_id,
            g.vlan_id,
            g.vlan_pri
        );
    }
    println!("Sampled Value control blocks:");
    for m in doc.smv_configs() {
        println!(
            "  {}/{}  MAC={}  APPID=0x{:04x}",
            m.ied_name,
            m.cb_name,
            mac(&m.mac),
            m.app_id
        );
    }
    Ok(())
}
