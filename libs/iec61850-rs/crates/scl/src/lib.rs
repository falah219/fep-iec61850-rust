//! Parses IEC 61850-6 Substation Configuration description Language files
//! (SCD / ICD / CID / SSD, all sharing the SCL schema) and projects the IED
//! section onto the runtime [`iec61850_model::Server`] used by the MMS, GOOSE
//! and SV layers.
//!
//! The parser covers the sections most consumers need: `Header`,
//! `Communication` (subnetworks, connected APs, GSE/SMV addressing),
//! `Substation` (the single-line description) and
//! `IED → AccessPoint → Server → LDevice → LN → DataSet / ReportControl /
//! GSEControl / SampledValueControl`, plus `DataTypeTemplates`. It is tolerant
//! of the many optional attributes in the schema.
//!
//! Ported from the Go package `pkg/scl`. Go used `encoding/xml` struct tags;
//! this crate uses `quick-xml`'s serde support, so the shape of the types and
//! the field names carry over almost unchanged (`@attr` for attributes,
//! `$text` for character data).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::path::Path;

use serde::Deserialize;
use thiserror::Error;

pub mod build;
pub mod substation;
pub mod template;

pub use build::{GseConfig, SmvConfig};
pub use substation::{
    Bay, ConductingEquipment, ConnectivityNode, LNode, PowerTransformer, Substation, Terminal,
    TransformerWinding, Voltage, VoltageLevel,
};
pub use template::{
    basic_type_of, DaType, DataTypeTemplates, DoType, EnumType, LNodeType, TypeVal,
};

/// Errors produced by the SCL layer.
#[derive(Debug, Error)]
pub enum SclError {
    /// The document could not be parsed.
    #[error("scl: parse: {0}")]
    Parse(String),
    /// The file could not be read.
    #[error("scl: {path}: {source}")]
    Io {
        /// The path that failed.
        path: String,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The requested IED is not in the document.
    #[error("{0}")]
    NoIed(String),
}

impl SclError {
    /// Builds the "no IED" error with the Go wording.
    pub fn no_ied(name: &str) -> Self {
        if name.is_empty() {
            SclError::NoIed("scl: no IED found in document".into())
        } else {
            SclError::NoIed(format!("scl: IED {name} not found"))
        }
    }
}

/// Convenience result alias.
pub type Result<T> = core::result::Result<T, SclError>;

/// Rejects a document that is not an SCL file before deserializing it.
///
/// Two checks the deserializer does not make on its own:
///
/// * the root element must be `SCL`. Any other XML deserializes into an empty
///   document, so without this a caller is told the file has no IEDs rather
///   than that it is not an SCL file at all.
/// * a document type declaration is refused. Entities are never expanded —
///   an entity reference fails to parse — but a file carrying a DTD is not
///   something a configuration tool produces, and refusing it keeps external
///   entities out of reach by construction rather than by relying on the
///   parser's defaults.
fn check_document(xml: &str) -> Result<()> {
    let mut rest = xml.trim_start();
    loop {
        let trimmed = rest.trim_start();
        if let Some(after) = trimmed.strip_prefix("<?") {
            // XML declaration or processing instruction.
            let Some(end) = after.find("?>") else {
                return Err(SclError::Parse(
                    "unterminated processing instruction".into(),
                ));
            };
            rest = &after[end + 2..];
            continue;
        }
        if let Some(after) = trimmed.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return Err(SclError::Parse("unterminated comment".into()));
            };
            rest = &after[end + 3..];
            continue;
        }
        if trimmed.starts_with("<!DOCTYPE") || trimmed.starts_with("<!doctype") {
            return Err(SclError::Parse(
                "document type declarations are not accepted".into(),
            ));
        }
        rest = trimmed;
        break;
    }
    let Some(after) = rest.strip_prefix('<') else {
        return Err(SclError::Parse("no root element".into()));
    };
    let name = after
        .split(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .next()
        .unwrap_or_default();
    // A namespace prefix is allowed: some tools write <scl:SCL>.
    let local = name.rsplit(':').next().unwrap_or(name);
    if local != "SCL" {
        return Err(SclError::Parse(format!(
            "root element is <{name}>, not <SCL>"
        )));
    }
    Ok(())
}

/// The root `SCL` element.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename = "SCL")]
pub struct Scl {
    /// SCL identification.
    #[serde(rename = "Header", default)]
    pub header: Header,
    /// Single-line substation descriptions.
    #[serde(rename = "Substation", default)]
    pub substations: Vec<Substation>,
    /// Subnetworks and connected access points.
    #[serde(rename = "Communication", default)]
    pub communication: Communication,
    /// The IEDs described by the document.
    #[serde(rename = "IED", default)]
    pub ieds: Vec<Ied>,
    /// Reusable type definitions.
    #[serde(rename = "DataTypeTemplates", default)]
    pub data_type_templates: DataTypeTemplates,
}

/// Carries the SCL identification.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Header {
    /// Project identifier.
    #[serde(rename = "@id", default)]
    pub id: String,
    /// Document version.
    #[serde(rename = "@version", default)]
    pub version: String,
    /// Document revision.
    #[serde(rename = "@revision", default)]
    pub revision: String,
    /// Identifier of the tool that wrote the file.
    #[serde(rename = "@toolID", default)]
    pub tool_id: String,
    /// Naming convention, usually `IEDName`.
    #[serde(rename = "@nameStructure", default)]
    pub name_structure: String,
}

/// Describes subnetworks and connected access points.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Communication {
    /// The subnetworks.
    #[serde(rename = "SubNetwork", default)]
    pub sub_networks: Vec<SubNetwork>,
}

/// Groups connected access points on one bus.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SubNetwork {
    /// Subnetwork name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Subnetwork type, e.g. `8-MMS`.
    #[serde(rename = "@type", default)]
    pub ty: String,
    /// The access points on this bus.
    #[serde(rename = "ConnectedAP", default)]
    pub connected_aps: Vec<ConnectedAp>,
}

/// Binds an IED access point to network addressing.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConnectedAp {
    /// IED this access point belongs to.
    #[serde(rename = "@iedName", default)]
    pub ied_name: String,
    /// Access point name.
    #[serde(rename = "@apName", default)]
    pub ap_name: String,
    /// IP / OSI addressing parameters.
    #[serde(rename = "Address", default)]
    pub address: Address,
    /// GOOSE control block addressing.
    #[serde(rename = "GSE", default)]
    pub gses: Vec<Gse>,
    /// Sampled Values control block addressing.
    #[serde(rename = "SMV", default)]
    pub smvs: Vec<Smv>,
}

/// A set of `P` elements (IP, OSI selectors, MAC, APPID, VLAN, ...).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Address {
    /// The parameters.
    #[serde(rename = "P", default)]
    pub p: Vec<P>,
}

impl Address {
    /// Returns the value of the first parameter whose type matches, ignoring
    /// case.
    pub fn get(&self, ty: &str) -> Option<&str> {
        self.p
            .iter()
            .find(|p| p.ty.eq_ignore_ascii_case(ty))
            .map(|p| p.value.trim())
    }
}

/// A single addressing parameter.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct P {
    /// Parameter type, e.g. `IP`, `MAC-Address`, `APPID`.
    #[serde(rename = "@type", default)]
    pub ty: String,
    /// Parameter value.
    #[serde(rename = "$text", default)]
    pub value: String,
}

/// Carries GOOSE control block network addressing (MAC, APPID, VLAN).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Gse {
    /// Logical device instance.
    #[serde(rename = "@ldInst", default)]
    pub ld_inst: String,
    /// Control block name.
    #[serde(rename = "@cbName", default)]
    pub cb_name: String,
    /// Addressing parameters.
    #[serde(rename = "Address", default)]
    pub address: Address,
    /// Fastest retransmission interval.
    #[serde(rename = "MinTime", default)]
    pub min_time: Option<PTime>,
    /// Keep-alive interval.
    #[serde(rename = "MaxTime", default)]
    pub max_time: Option<PTime>,
}

/// Carries Sampled Values control block network addressing.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Smv {
    /// Logical device instance.
    #[serde(rename = "@ldInst", default)]
    pub ld_inst: String,
    /// Control block name.
    #[serde(rename = "@cbName", default)]
    pub cb_name: String,
    /// Addressing parameters.
    #[serde(rename = "Address", default)]
    pub address: Address,
}

/// A time value with a unit and multiplier.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PTime {
    /// SI unit, usually `s`.
    #[serde(rename = "@unit", default)]
    pub unit: String,
    /// SI multiplier, e.g. `m` for milli.
    #[serde(rename = "@multiplier", default)]
    pub multiplier: String,
    /// The numeric value.
    #[serde(rename = "$text", default)]
    pub value: String,
}

impl PTime {
    /// Returns the value as a duration, applying the multiplier.
    ///
    /// This has no Go counterpart: the Go code exposed the raw string and left
    /// callers to interpret it, which they never did.
    pub fn duration(&self) -> Option<std::time::Duration> {
        let v: f64 = self.value.trim().parse().ok()?;
        let secs = match self.multiplier.as_str() {
            "m" => v / 1e3,
            "u" => v / 1e6,
            "n" => v / 1e9,
            "k" => v * 1e3,
            _ => v,
        };
        if secs < 0.0 {
            return None;
        }
        Some(std::time::Duration::from_secs_f64(secs))
    }
}

/// Describes an intelligent electronic device.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Ied {
    /// IED name, used as the MMS domain prefix.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// IED type.
    #[serde(rename = "@type", default)]
    pub ty: String,
    /// Manufacturer.
    #[serde(rename = "@manufacturer", default)]
    pub manufacturer: String,
    /// Configuration version.
    #[serde(rename = "@configVersion", default)]
    pub config_version: String,
    /// Communication endpoints.
    #[serde(rename = "AccessPoint", default)]
    pub access_points: Vec<AccessPoint>,
}

/// A communication endpoint of an IED.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AccessPoint {
    /// Access point name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// The hosted server, when this access point serves one.
    #[serde(rename = "Server", default)]
    pub server: Option<SclServer>,
}

/// Hosts logical devices.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SclServer {
    /// The logical devices.
    #[serde(rename = "LDevice", default)]
    pub ldevices: Vec<LDevice>,
}

/// A logical device.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LDevice {
    /// Instance name, appended to the IED name to form the MMS domain.
    #[serde(rename = "@inst", default)]
    pub inst: String,
    /// An explicit MMS domain name, which overrides `<IED name><inst>` when
    /// the configuration sets it (IEC 61850-6 §9.3.6).
    #[serde(rename = "@ldName", default)]
    pub ld_name: String,
    /// The mandatory `LLN0`.
    #[serde(rename = "LN0", default)]
    pub ln0: Option<Ln>,
    /// The other logical nodes.
    #[serde(rename = "LN", default)]
    pub lns: Vec<Ln>,
}

impl LDevice {
    /// The MMS domain this logical device is addressed by.
    ///
    /// `ldName` wins when the configuration sets it; otherwise the domain is
    /// the IED name followed by the instance, which is what most tools
    /// produce. A client that assumes the latter addresses a domain the
    /// device does not have.
    pub fn domain(&self, ied_name: &str) -> String {
        if self.ld_name.is_empty() {
            format!("{ied_name}{}", self.inst)
        } else {
            self.ld_name.clone()
        }
    }

    /// Returns `LN0` first, then the remaining logical nodes, as the Go build
    /// order did.
    pub fn all_lns(&self) -> Vec<&Ln> {
        let mut out = Vec::with_capacity(self.lns.len() + 1);
        if let Some(ln0) = &self.ln0 {
            out.push(ln0);
        }
        out.extend(self.lns.iter());
        out
    }
}

/// A logical node (`LN0` uses the same shape).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Ln {
    /// Name prefix.
    #[serde(rename = "@prefix", default)]
    pub prefix: String,
    /// Four-character class, e.g. `MMXU`.
    #[serde(rename = "@lnClass", default)]
    pub ln_class: String,
    /// Instance number.
    #[serde(rename = "@inst", default)]
    pub inst: String,
    /// Referenced `LNodeType` identifier.
    #[serde(rename = "@lnType", default)]
    pub ln_type: String,
    /// Configured data object instances.
    #[serde(rename = "DOI", default)]
    pub dois: Vec<Doi>,
    /// Dataset definitions.
    #[serde(rename = "DataSet", default)]
    pub data_sets: Vec<SclDataSet>,
    /// Report control blocks.
    #[serde(rename = "ReportControl", default)]
    pub report_controls: Vec<ReportControl>,
    /// GOOSE control blocks.
    #[serde(rename = "GSEControl", default)]
    pub gse_controls: Vec<GseControl>,
    /// Sampled Values control blocks.
    #[serde(rename = "SampledValueControl", default)]
    pub smv_controls: Vec<SvControl>,
}

impl Ln {
    /// Returns the LN instance name (prefix + class + inst), e.g. `MMXU1`
    /// (Go `LN.Name`).
    pub fn name(&self) -> String {
        if self.ln_class == "LLN0" {
            return "LLN0".to_string();
        }
        format!("{}{}{}", self.prefix, self.ln_class, self.inst)
    }
}

/// A data object instance holding configured attribute values.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Doi {
    /// Data object name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Configured attributes.
    #[serde(rename = "DAI", default)]
    pub dais: Vec<Dai>,
    /// Configured sub-structures.
    #[serde(rename = "SDI", default)]
    pub sdis: Vec<Sdi>,
}

/// A structured (sub) data instance.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Sdi {
    /// Attribute name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Configured attributes.
    #[serde(rename = "DAI", default)]
    pub dais: Vec<Dai>,
    /// Nested sub-structures.
    #[serde(rename = "SDI", default)]
    pub sdis: Vec<Sdi>,
}

/// A data attribute instance with a configured value.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Dai {
    /// Attribute name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Configured value.
    #[serde(rename = "Val", default)]
    pub val: String,
}

/// An SCL dataset definition.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SclDataSet {
    /// Dataset name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// The members.
    #[serde(rename = "FCDA", default)]
    pub fcdas: Vec<Fcda>,
}

/// A functionally constrained data attribute reference.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Fcda {
    /// Logical device instance.
    #[serde(rename = "@ldInst", default)]
    pub ld_inst: String,
    /// LN name prefix.
    #[serde(rename = "@prefix", default)]
    pub prefix: String,
    /// LN class.
    #[serde(rename = "@lnClass", default)]
    pub ln_class: String,
    /// LN instance.
    #[serde(rename = "@lnInst", default)]
    pub ln_inst: String,
    /// Data object name.
    #[serde(rename = "@doName", default)]
    pub do_name: String,
    /// Data attribute name, possibly dotted.
    #[serde(rename = "@daName", default)]
    pub da_name: String,
    /// Functional constraint.
    #[serde(rename = "@fc", default)]
    pub fc: String,
}

impl Fcda {
    /// Renders the FCDA as an object reference `LD/LN.DO[.DA]` (Go `Ref`).
    pub fn reference(&self) -> String {
        let ln = if self.ln_class == "LLN0" {
            "LLN0".to_string()
        } else {
            format!("{}{}{}", self.prefix, self.ln_class, self.ln_inst)
        };
        let mut r = format!("{}/{}.{}", self.ld_inst, ln, self.do_name);
        if !self.da_name.is_empty() {
            r.push('.');
            r.push_str(&self.da_name);
        }
        r
    }

    /// The functional constraint as a model value, when one is set.
    pub fn functional_constraint(&self) -> Option<iec61850_model::FunctionalConstraint> {
        if self.fc.is_empty() {
            None
        } else {
            Some(iec61850_model::FunctionalConstraint::parse(&self.fc))
        }
    }
}

/// Trigger options of a report control block.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TrgOps {
    /// Data change.
    #[serde(rename = "@dchg", default)]
    pub dchg: String,
    /// Quality change.
    #[serde(rename = "@qchg", default)]
    pub qchg: String,
    /// Data update.
    #[serde(rename = "@dupd", default)]
    pub dupd: String,
    /// Periodic integrity.
    #[serde(rename = "@period", default)]
    pub period: String,
    /// General interrogation.
    #[serde(rename = "@gi", default)]
    pub gi: String,
}

/// Optional fields of a report control block.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OptFields {
    /// Include the sequence number.
    #[serde(rename = "@seqNum", default)]
    pub seq_num: String,
    /// Include the report timestamp.
    #[serde(rename = "@timeStamp", default)]
    pub time_stamp: String,
    /// Include the dataset name.
    #[serde(rename = "@dataSet", default)]
    pub data_set: String,
    /// Include reason codes.
    #[serde(rename = "@reasonCode", default)]
    pub reason_code: String,
    /// Include data references.
    #[serde(rename = "@dataRef", default)]
    pub data_ref: String,
    /// Include the entry identifier.
    #[serde(rename = "@entryID", default)]
    pub entry_id: String,
    /// Include the configuration revision.
    #[serde(rename = "@configRef", default)]
    pub config_ref: String,
    /// Include the buffer-overflow flag.
    #[serde(rename = "@bufOvfl", default)]
    pub buf_ovfl: String,
}

/// How many clients may enable the report.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RptEnabled {
    /// Maximum number of enabled clients.
    #[serde(rename = "@max", default)]
    pub max: String,
}

/// A buffered or unbuffered report control block.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReportControl {
    /// Control block name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Referenced dataset name.
    #[serde(rename = "@datSet", default)]
    pub dat_set: String,
    /// Report identifier.
    #[serde(rename = "@rptID", default)]
    pub rpt_id: String,
    /// Configuration revision.
    #[serde(rename = "@confRev", default)]
    pub conf_rev: String,
    /// Whether the report is buffered.
    #[serde(rename = "@buffered", default)]
    pub buffered: String,
    /// Integrity period in milliseconds.
    #[serde(rename = "@intgPd", default)]
    pub intg_pd: String,
    /// Buffer time in milliseconds.
    #[serde(rename = "@bufTime", default)]
    pub buf_time: String,
    /// `indexed`: whether the device names the instances `name01`..`nameNN`.
    /// Absent means true (IEC 61850-6 §9.3.11).
    #[serde(rename = "@indexed", default)]
    pub indexed: String,
    /// Trigger options.
    #[serde(rename = "TrgOps", default)]
    pub trg_ops: TrgOps,
    /// Optional fields.
    #[serde(rename = "OptFields", default)]
    pub opt_fields: OptFields,
    /// Client limit.
    #[serde(rename = "RptEnabled", default)]
    pub rpt_enabled: RptEnabled,
}

impl ReportControl {
    /// Reports whether the block is buffered (a BRCB).
    /// The names of the control block instances this definition creates.
    ///
    /// A report control is a template: unless `indexed="false"`, the device
    /// instantiates `RptEnabled max` copies named `name01`, `name02` and so
    /// on, and those are the names a client addresses. The unindexed name is
    /// not a block that exists.
    pub fn instances(&self) -> Vec<String> {
        if self.indexed.trim() == "false" {
            return vec![self.name.clone()];
        }
        let max = self
            .rpt_enabled
            .max
            .trim()
            .parse::<u32>()
            .unwrap_or(1)
            .max(1);
        (1..=max).map(|i| format!("{}{i:02}", self.name)).collect()
    }

    /// Whether this is a buffered report control block.
    pub fn is_buffered(&self) -> bool {
        is_true(&self.buffered)
    }
}

/// A GOOSE control block definition.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GseControl {
    /// Control block name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Referenced dataset name.
    #[serde(rename = "@datSet", default)]
    pub dat_set: String,
    /// Application identifier.
    #[serde(rename = "@appID", default)]
    pub app_id: String,
    /// Configuration revision.
    #[serde(rename = "@confRev", default)]
    pub conf_rev: String,
    /// Control block type.
    #[serde(rename = "@type", default)]
    pub ty: String,
    /// Whether fixed offsets are used.
    #[serde(rename = "@fixedOffs", default)]
    pub fixed_offs: String,
}

/// A Sampled Values control block definition.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SvControl {
    /// Control block name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Referenced dataset name.
    #[serde(rename = "@datSet", default)]
    pub dat_set: String,
    /// Stream identifier.
    #[serde(rename = "@smvID", default)]
    pub smv_id: String,
    /// Configuration revision.
    #[serde(rename = "@confRev", default)]
    pub conf_rev: String,
    /// Samples per nominal period.
    #[serde(rename = "@smpRate", default)]
    pub smp_rate: String,
    /// ASDUs per frame.
    #[serde(rename = "@nofASDU", default)]
    pub nof_asdu: String,
}

impl Scl {
    /// Parses an SCL document from a string (Go `Parse`).
    pub fn parse(xml: &str) -> Result<Self> {
        check_document(xml)?;
        // The Go decoder ran with Strict = false to tolerate the loose XML real
        // tools emit; quick-xml's equivalents are enabled here.
        let mut de = quick_xml::de::Deserializer::from_str(xml);
        Self::deserialize(&mut de).map_err(|e| SclError::Parse(e.to_string()))
    }

    /// Reads and parses an SCL file from disk (Go `ParseFile`).
    pub fn parse_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| SclError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(&text)
    }

    /// Returns the named IED, or the first one when `name` is empty
    /// (Go `findIED`).
    pub fn find_ied(&self, name: &str) -> Option<&Ied> {
        if name.is_empty() {
            return self.ieds.first();
        }
        self.ieds.iter().find(|i| i.name == name)
    }

    /// Returns the names of every IED in the document.
    pub fn ied_names(&self) -> Vec<String> {
        self.ieds.iter().map(|i| i.name.clone()).collect()
    }

    /// Returns every logical node across all access points of an IED, with the
    /// logical device instance each belongs to.
    pub fn lns_of(&self, ied_name: &str) -> Vec<(String, &Ln)> {
        let mut out = Vec::new();
        if let Some(ied) = self.find_ied(ied_name) {
            for ap in &ied.access_points {
                if let Some(server) = &ap.server {
                    for ld in &server.ldevices {
                        for ln in ld.all_lns() {
                            if !ln.ln_class.is_empty() {
                                out.push((ld.inst.clone(), ln));
                            }
                        }
                    }
                }
            }
        }
        out
    }
}

/// Parses an integer, returning 0 on error (SCL values are decimal)
/// (Go `atoi`).
pub fn atoi(s: &str) -> i64 {
    s.trim().parse().unwrap_or(0)
}

/// Parses a `GSEControl`/`SVControl` `appID`, VLAN id or similar that may be
/// hexadecimal (`0x1234`) or decimal (Go `AppIDHex`).
pub fn app_id_hex(s: &str) -> u16 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    let (digits, radix) = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(rest) => (rest, 16),
        None => (s, 10),
    };
    u16::from_str_radix(digits, radix).unwrap_or(0)
}

/// Interprets an SCL boolean attribute.
pub fn is_true(s: &str) -> bool {
    let s = s.trim();
    s.eq_ignore_ascii_case("true") || s == "1"
}

/// Parses a MAC address written with `-` or `:` separators (Go `parseMAC`).
pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let s = s.trim();
    let parts: Vec<&str> = if s.split('-').count() == 6 {
        s.split('-').collect()
    } else {
        s.split(':').collect()
    };
    if parts.len() != 6 {
        return None;
    }
    let mut mac = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        mac[i] = u8::from_str_radix(p.trim(), 16).ok()?;
    }
    Some(mac)
}

#[cfg(test)]
mod addressing_tests {
    use super::*;

    /// Anything that is not an SCL document is refused as one, rather than
    /// deserializing into a document with no IEDs.
    #[test]
    fn a_document_that_is_not_scl_is_refused() {
        for (what, xml) in [
            ("another root", "<foo/>"),
            ("another root with content", "<Project><SCL/></Project>"),
            ("empty", ""),
            ("not xml", "hello"),
            (
                "a doctype",
                r#"<?xml version="1.0"?><!DOCTYPE SCL [<!ENTITY x SYSTEM "file:///etc/passwd">]><SCL/>"#,
            ),
            (
                "a doctype after a comment",
                "<!-- note --><!DOCTYPE SCL><SCL/>",
            ),
        ] {
            assert!(Scl::parse(xml).is_err(), "{what} should be refused");
        }

        // The real thing still parses, declaration, comments and a namespace
        // prefix included.
        for xml in [
            "<SCL/>",
            r#"<?xml version="1.0" encoding="UTF-8"?><SCL xmlns="http://www.iec.ch/61850/2003/SCL"/>"#,
            "<!-- generated --> <SCL></SCL>",
            r#"<?xml version="1.0"?><scl:SCL xmlns:scl="http://www.iec.ch/61850/2003/SCL"/>"#,
        ] {
            assert!(Scl::parse(xml).is_ok(), "{xml} should parse");
        }
    }

    /// `ldName` is the MMS domain when the configuration sets it; a client
    /// that assumes `<IED name><inst>` would address a domain the device
    /// does not have.
    #[test]
    fn a_logical_device_is_addressed_by_ld_name_when_it_has_one() {
        let implicit = LDevice {
            inst: "LD0".into(),
            ..Default::default()
        };
        assert_eq!(implicit.domain("SIMIED1"), "SIMIED1LD0");

        let explicit = LDevice {
            inst: "LD0".into(),
            ld_name: "BAY1CTRL".into(),
            ..Default::default()
        };
        assert_eq!(
            explicit.domain("SIMIED1"),
            "BAY1CTRL",
            "ldName wins over the IED name and instance"
        );
    }

    /// A report control is a template: the blocks a client addresses are its
    /// numbered instances.
    #[test]
    fn report_control_instances_are_numbered_unless_told_otherwise() {
        let rc = ReportControl {
            name: "Events".into(),
            rpt_enabled: RptEnabled { max: "3".into() },
            ..Default::default()
        };
        assert_eq!(rc.instances(), vec!["Events01", "Events02", "Events03"]);

        // No RptEnabled: one instance, still numbered.
        let one = ReportControl {
            name: "Events".into(),
            ..Default::default()
        };
        assert_eq!(one.instances(), vec!["Events01"]);

        // indexed="false": the name is the instance.
        let plain = ReportControl {
            name: "Events".into(),
            indexed: "false".into(),
            rpt_enabled: RptEnabled { max: "4".into() },
            ..Default::default()
        };
        assert_eq!(plain.instances(), vec!["Events"]);

        // A malformed max is one instance, not none.
        let odd = ReportControl {
            name: "Events".into(),
            rpt_enabled: RptEnabled {
                max: "banyak".into(),
            },
            ..Default::default()
        };
        assert_eq!(odd.instances(), vec!["Events01"]);
        let zero = ReportControl {
            name: "Events".into(),
            rpt_enabled: RptEnabled { max: "0".into() },
            ..Default::default()
        };
        assert_eq!(zero.instances(), vec!["Events01"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn testdata(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata")
            .join(name)
    }

    #[test]
    fn helpers() {
        assert_eq!(app_id_hex("0x0001"), 1);
        assert_eq!(app_id_hex("0X4001"), 0x4001);
        assert_eq!(app_id_hex("4097"), 4097);
        assert_eq!(app_id_hex(""), 0);
        assert_eq!(app_id_hex("nonsense"), 0);

        assert_eq!(atoi(" 42 "), 42);
        assert_eq!(atoi("x"), 0);

        assert!(is_true("true"));
        assert!(is_true("1"));
        assert!(!is_true("false"));
        assert!(!is_true(""));

        assert_eq!(
            parse_mac("01-0C-CD-01-00-01"),
            Some([0x01, 0x0C, 0xCD, 0x01, 0x00, 0x01])
        );
        assert_eq!(
            parse_mac("01:0c:cd:04:00:01"),
            Some([0x01, 0x0C, 0xCD, 0x04, 0x00, 0x01])
        );
        assert_eq!(parse_mac("01-0C-CD"), None);
        assert_eq!(parse_mac("zz-0C-CD-01-00-01"), None);
    }

    #[test]
    fn ln_and_fcda_names() {
        let ln = Ln {
            prefix: "".into(),
            ln_class: "MMXU".into(),
            inst: "1".into(),
            ..Default::default()
        };
        assert_eq!(ln.name(), "MMXU1");
        let ln0 = Ln {
            ln_class: "LLN0".into(),
            ..Default::default()
        };
        assert_eq!(ln0.name(), "LLN0");

        let f = Fcda {
            ld_inst: "SENSORS".into(),
            ln_class: "MMXU".into(),
            ln_inst: "1".into(),
            do_name: "A".into(),
            da_name: "cVal.mag.f".into(),
            fc: "MX".into(),
            ..Default::default()
        };
        assert_eq!(f.reference(), "SENSORS/MMXU1.A.cVal.mag.f");
        assert_eq!(
            f.functional_constraint(),
            Some(iec61850_model::FunctionalConstraint::Measurand)
        );

        let whole_do = Fcda {
            ld_inst: "SENSORS".into(),
            ln_class: "XCBR".into(),
            ln_inst: "1".into(),
            do_name: "Pos".into(),
            fc: "ST".into(),
            ..Default::default()
        };
        assert_eq!(whole_do.reference(), "SENSORS/XCBR1.Pos");

        let on_ln0 = Fcda {
            ld_inst: "LD0".into(),
            ln_class: "LLN0".into(),
            do_name: "Mod".into(),
            ..Default::default()
        };
        assert_eq!(on_ln0.reference(), "LD0/LLN0.Mod");
    }

    #[test]
    fn parses_the_example_document() {
        let s = Scl::parse_file(testdata("example.scd")).expect("parse");
        assert_eq!(s.header.id, "ExampleSubstation");
        assert_eq!(s.header.name_structure, "IEDName");
        assert_eq!(s.ied_names(), vec!["IED1".to_string()]);

        let ied = s.find_ied("IED1").unwrap();
        assert_eq!(ied.manufacturer, "ExampleCorp");
        assert_eq!(ied.access_points.len(), 1);
        let server = ied.access_points[0].server.as_ref().unwrap();
        assert_eq!(server.ldevices.len(), 1);
        assert_eq!(server.ldevices[0].inst, "SENSORS");

        // LN0 comes first in the build order.
        let lns = server.ldevices[0].all_lns();
        assert_eq!(lns[0].ln_class, "LLN0");
        assert!(lns.len() > 1);

        // Datasets hang off LN0.
        let ln0 = server.ldevices[0].ln0.as_ref().unwrap();
        assert!(!ln0.data_sets.is_empty());
        assert_eq!(ln0.data_sets[0].name, "AnalogValues");
        assert_eq!(ln0.data_sets[0].fcdas.len(), 2);
        assert_eq!(
            ln0.data_sets[0].fcdas[0].reference(),
            "SENSORS/MMXU1.A.cVal.mag.f"
        );
    }

    #[test]
    fn find_ied_falls_back_to_the_first() {
        let s = Scl::parse_file(testdata("example.scd")).unwrap();
        assert_eq!(s.find_ied("").map(|i| i.name.as_str()), Some("IED1"));
        assert!(s.find_ied("NOPE").is_none());
    }

    #[test]
    fn address_lookup_is_case_insensitive() {
        let s = Scl::parse_file(testdata("example.scd")).unwrap();
        let ap = &s.communication.sub_networks[0].connected_aps[0];
        assert_eq!(ap.address.get("IP"), Some("192.168.1.10"));
        assert_eq!(
            ap.gses[0].address.get("mac-address"),
            Some("01-0C-CD-01-00-01")
        );
        assert_eq!(ap.gses[0].address.get("APPID"), Some("0x0001"));
        assert!(ap.address.get("NOTHING").is_none());
    }

    #[test]
    fn gse_times_parse_as_durations() {
        let s = Scl::parse_file(testdata("example.scd")).unwrap();
        let gse = &s.communication.sub_networks[0].connected_aps[0].gses[0];
        assert_eq!(
            gse.min_time.as_ref().and_then(|t| t.duration()),
            Some(std::time::Duration::from_millis(4))
        );
        assert_eq!(
            gse.max_time.as_ref().and_then(|t| t.duration()),
            Some(std::time::Duration::from_millis(1000))
        );
    }

    #[test]
    fn malformed_xml_is_an_error() {
        assert!(Scl::parse("<SCL><unclosed>").is_err());
        assert!(Scl::parse_file(testdata("does-not-exist.scd")).is_err());
    }
}
