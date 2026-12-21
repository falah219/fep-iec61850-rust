//! Projection of the SCL IED section onto the runtime model, and extraction of
//! GOOSE / Sampled Values network addressing from the `Communication` section.
//!
//! Ported from `pkg/scl/build.go`.

use std::sync::Arc;

use iec61850_model::{
    cdc, AttrRef, BasicType as T, DataAttribute, DataObject, FunctionalConstraint as FC,
    LogicalDevice, LogicalNode, Server, Value,
};

use crate::template::TemplateBuilder;
use crate::{app_id_hex, atoi, parse_mac, Address, Doi, Ln, Scl, SclError, Sdi};

/// The resolved network configuration for one GOOSE control block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GseConfig {
    /// IED the control block belongs to.
    pub ied_name: String,
    /// Logical device instance.
    pub ld_inst: String,
    /// Control block name.
    pub cb_name: String,
    /// Multicast destination MAC.
    pub mac: [u8; 6],
    /// APPID.
    pub app_id: u16,
    /// VLAN identifier.
    pub vlan_id: u16,
    /// VLAN priority.
    pub vlan_pri: u8,
    /// Fastest retransmission interval, when the file declares one.
    pub min_time: Option<std::time::Duration>,
    /// Keep-alive interval, when the file declares one.
    pub max_time: Option<std::time::Duration>,
}

/// The resolved network configuration for one Sampled Values control block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SmvConfig {
    /// IED the control block belongs to.
    pub ied_name: String,
    /// Logical device instance.
    pub ld_inst: String,
    /// Control block name.
    pub cb_name: String,
    /// Multicast destination MAC.
    pub mac: [u8; 6],
    /// APPID.
    pub app_id: u16,
    /// VLAN identifier.
    pub vlan_id: u16,
    /// VLAN priority.
    pub vlan_pri: u8,
}

/// Addressing fields shared by GSE and SMV blocks.
#[derive(Debug, Clone, Copy, Default)]
struct NetAddress {
    mac: [u8; 6],
    app_id: u16,
    vlan_id: u16,
    vlan_pri: u8,
}

/// Reads MAC, APPID and VLAN parameters out of an `Address`
/// (Go `applyAddress`).
fn read_address(addr: &Address) -> NetAddress {
    let mut out = NetAddress::default();
    for p in &addr.p {
        match p.ty.trim().to_ascii_uppercase().as_str() {
            "MAC-ADDRESS" => {
                if let Some(mac) = parse_mac(&p.value) {
                    out.mac = mac;
                }
            }
            "APPID" => out.app_id = app_id_hex(&p.value),
            "VLAN-ID" => out.vlan_id = app_id_hex(&p.value),
            "VLAN-PRIORITY" => out.vlan_pri = atoi(&p.value) as u8,
            _ => {}
        }
    }
    out
}

/// Returns a data object pre-populated for the given CDC, or a generic
/// single-attribute object when the CDC is unknown (Go `buildDOFromCDC`).
pub fn build_do_from_cdc(name: &str, cdc_name: &str) -> DataObject {
    match cdc_name.to_ascii_uppercase().as_str() {
        "SPS" | "SPC" => cdc::sps(name, false),
        "DPC" | "DPS" => cdc::dpc(name, 0),
        "MV" | "APC" => cdc::mv(name, 0.0),
        "CMV" => cdc::cmv(name, 0.0, 0.0),
        "INS" | "INC" => cdc::ins(name, 0),
        _ => DataObject::with_attributes(
            name,
            cdc_name,
            vec![DataAttribute::leaf(
                "stVal",
                T::VisibleString,
                FC::Status,
                "",
            )],
        ),
    }
}

/// Converts an SCL string value to a model value for a basic type
/// (Go `coerce`).
///
/// This is the enumeration-unaware fallback used when no template is
/// available; [`TemplateBuilder::coerce_value`] handles enumeration literals.
pub fn coerce(t: T, val: &str) -> Value {
    let val = val.trim();
    match t {
        T::Boolean => Value::Bool(val == "true" || val == "1"),
        T::Int8 | T::Int16 | T::Int32 | T::Int64 | T::Int128 | T::Enum | T::CodedEnum => {
            Value::Int(val.parse().unwrap_or(0))
        }
        T::Uint8 | T::Uint16 | T::Uint32 => Value::Uint(val.parse().unwrap_or(0)),
        T::Float32 => Value::Float32(val.parse().unwrap_or(0.0)),
        T::Float64 => Value::Float64(val.parse().unwrap_or(0.0)),
        _ => Value::VisibleString(val.to_string()),
    }
}

/// Writes configured DAI/SDI values into a data object (Go `applyDOI`).
pub fn apply_doi(obj: &DataObject, doi: &Doi) {
    for dai in &doi.dais {
        if let Some(attr) = obj.attr(&dai.name) {
            let _ = attr.set(coerce(attr.ty, &dai.val));
        }
    }
    for sdi in &doi.sdis {
        if let Some(attr) = obj.attr(&sdi.name) {
            apply_sdi(&attr, sdi);
        }
    }
}

fn apply_sdi(attr: &AttrRef, sdi: &Sdi) {
    for dai in &sdi.dais {
        if let Some(child) = attr.child(&dai.name) {
            let _ = child.set(coerce(child.ty, &dai.val));
        }
    }
    for sub in &sdi.sdis {
        if let Some(child) = attr.child(&sub.name) {
            apply_sdi(&child, sub);
        }
    }
}

impl Scl {
    /// Projects the named IED, or the first IED when `ied_name` is empty, onto
    /// a runtime [`Server`] (Go `BuildServer`).
    ///
    /// Logical devices are named by the SCL convention `iedName + ldInst`.
    /// Data objects are created from the `LNodeType`/`DOType` templates when
    /// present; otherwise a minimal object is created from the CDC, or from the
    /// DOI names found in the LN. Configured DAI values are applied to the
    /// built data objects where the DO/DA names match.
    pub fn build_server(&self, ied_name: &str) -> crate::Result<Arc<Server>> {
        let ied = self
            .find_ied(ied_name)
            .ok_or_else(|| SclError::no_ied(ied_name))?;
        let srv = Server::new(&ied.name);
        let mut builder = TemplateBuilder::new(self);

        for ap in &ied.access_points {
            let Some(server) = &ap.server else {
                continue;
            };
            for ld in &server.ldevices {
                let mut mld = LogicalDevice::new(ld.domain(&ied.name));
                for ln in ld.all_lns() {
                    if ln.ln_class.is_empty() {
                        continue;
                    }
                    let mln = self
                        .build_ln_from_template(ln, &mut builder)
                        .unwrap_or_else(|| self.build_ln(ln));
                    mld.push_ln(mln);
                }
                srv.add_logical_device(mld);
            }
        }
        Ok(srv)
    }

    /// Builds a logical node from its DOI names and CDCs, with no templates
    /// (Go `buildLN`).
    pub fn build_ln(&self, ln: &Ln) -> LogicalNode {
        let mut mln = LogicalNode::new(ln.name(), &ln.ln_class);
        let ln_type = self.find_lnode_type(&ln.ln_type);
        for doi in &ln.dois {
            let mut cdc_name = String::new();
            if let Some(lnt) = ln_type {
                for d in &lnt.dos {
                    if d.name == doi.name {
                        if let Some(dot) = self.find_do_type(&d.ty) {
                            cdc_name = dot.cdc.clone();
                        }
                    }
                }
            }
            let obj = build_do_from_cdc(&doi.name, &cdc_name);
            apply_doi(&obj, doi);
            mln.push_do(obj);
        }
        mln
    }

    /// Extracts GOOSE addressing from the `Communication` section
    /// (Go `GSEConfigs`).
    pub fn gse_configs(&self) -> Vec<GseConfig> {
        let mut out = Vec::new();
        for sn in &self.communication.sub_networks {
            for ap in &sn.connected_aps {
                for g in &ap.gses {
                    let addr = read_address(&g.address);
                    out.push(GseConfig {
                        ied_name: ap.ied_name.clone(),
                        ld_inst: g.ld_inst.clone(),
                        cb_name: g.cb_name.clone(),
                        mac: addr.mac,
                        app_id: addr.app_id,
                        vlan_id: addr.vlan_id,
                        vlan_pri: addr.vlan_pri,
                        min_time: g.min_time.as_ref().and_then(|t| t.duration()),
                        max_time: g.max_time.as_ref().and_then(|t| t.duration()),
                    });
                }
            }
        }
        out
    }

    /// Extracts Sampled Values addressing from the `Communication` section
    /// (Go `SMVConfigs`).
    pub fn smv_configs(&self) -> Vec<SmvConfig> {
        let mut out = Vec::new();
        for sn in &self.communication.sub_networks {
            for ap in &sn.connected_aps {
                for m in &ap.smvs {
                    let addr = read_address(&m.address);
                    out.push(SmvConfig {
                        ied_name: ap.ied_name.clone(),
                        ld_inst: m.ld_inst.clone(),
                        cb_name: m.cb_name.clone(),
                        mac: addr.mac,
                        app_id: addr.app_id,
                        vlan_id: addr.vlan_id,
                        vlan_pri: addr.vlan_pri,
                    });
                }
            }
        }
        out
    }

    /// Returns the GOOSE configuration for one control block, if present.
    pub fn gse_config(&self, ied_name: &str, ld_inst: &str, cb_name: &str) -> Option<GseConfig> {
        self.gse_configs()
            .into_iter()
            .find(|g| g.ied_name == ied_name && g.ld_inst == ld_inst && g.cb_name == cb_name)
    }

    /// Returns the Sampled Values configuration for one control block, if
    /// present.
    pub fn smv_config(&self, ied_name: &str, ld_inst: &str, cb_name: &str) -> Option<SmvConfig> {
        self.smv_configs()
            .into_iter()
            .find(|m| m.ied_name == ied_name && m.ld_inst == ld_inst && m.cb_name == cb_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::testdata;

    /// Port of `TestParseAndBuild`.
    #[test]
    fn parse_and_build() {
        let s = Scl::parse_file(testdata("example.scd")).expect("parse");
        assert_eq!(s.header.id, "ExampleSubstation");
        assert_eq!(s.ieds.len(), 1);
        assert_eq!(s.ieds[0].name, "IED1");

        let srv = s.build_server("IED1").expect("build");
        let ld = srv
            .logical_device("IED1SENSORS")
            .expect("logical device IED1SENSORS not built");
        assert!(ld.logical_node("MMXU1").is_some(), "MMXU1 not built");

        // The configured DAI value (230.0) is applied to the PhV magnitude.
        let attr = srv
            .object_reference("IED1SENSORS/MMXU1.PhV.cVal.mag.f")
            .expect("could not resolve PhV magnitude");
        assert_eq!(attr.get(), Value::Float32(230.0));

        // The breaker position stVal is configured to 2.
        let pos = srv
            .object_reference("IED1SENSORS/XCBR1.Pos.stVal")
            .expect("could not resolve breaker position");
        assert_eq!(pos.get().as_i64(), Some(2));
    }

    /// Port of `TestCommunicationConfigs`.
    #[test]
    fn communication_configs() {
        let s = Scl::parse_file(testdata("example.scd")).expect("parse");
        let gses = s.gse_configs();
        assert_eq!(gses.len(), 1);
        let g = &gses[0];
        assert_eq!(g.app_id, 0x0001);
        assert_eq!(g.mac, [0x01, 0x0C, 0xCD, 0x01, 0x00, 0x01]);
        assert_eq!(g.vlan_id, 1);
        assert_eq!(g.vlan_pri, 4);
        assert_eq!(g.ied_name, "IED1");
        assert_eq!(g.ld_inst, "SENSORS");
        assert_eq!(g.cb_name, "gcb01");

        let smvs = s.smv_configs();
        assert_eq!(smvs.len(), 1);
        assert_eq!(smvs[0].app_id, 0x4001);
        assert_eq!(smvs[0].mac, [0x01, 0x0C, 0xCD, 0x04, 0x00, 0x01]);

        // Lookup by control block.
        assert!(s.gse_config("IED1", "SENSORS", "gcb01").is_some());
        assert!(s.gse_config("IED1", "SENSORS", "nope").is_none());
        assert!(s.smv_config("IED1", "SENSORS", "msvcb01").is_some());
    }

    /// Port of the `BuildServer("RTU1")` leg of `TestParseSubstation`.
    #[test]
    fn builds_the_substation_rtu() {
        let s = Scl::parse_file(testdata("substation_gi.scd")).expect("parse");
        let srv = s.build_server("RTU1").expect("build RTU1");
        assert!(
            !srv.logical_devices().is_empty(),
            "RTU1 should have logical devices"
        );
    }

    #[test]
    fn builds_from_the_bay_controller_icd() {
        let s = Scl::parse_file(testdata("bay_controller.icd")).expect("parse");
        let srv = s.build_server("").expect("build the first IED");
        let lds = srv.logical_devices();
        assert!(!lds.is_empty());
        // Every logical device has at least LLN0.
        for ld in &lds {
            assert!(
                ld.logical_node("LLN0").is_some(),
                "{} should host LLN0",
                ld.name
            );
        }
    }

    #[test]
    fn unknown_ied_is_an_error() {
        let s = Scl::parse_file(testdata("example.scd")).unwrap();
        let err = s.build_server("NOPE").unwrap_err();
        assert!(err.to_string().contains("NOPE"), "got {err}");

        let empty = Scl::default();
        let err = empty.build_server("").unwrap_err();
        assert!(err.to_string().contains("no IED found"), "got {err}");
    }

    #[test]
    fn cdc_fallback_layouts() {
        for (cdc_name, want) in [
            ("SPS", "SPS"),
            ("SPC", "SPS"),
            ("DPC", "DPC"),
            ("MV", "MV"),
            ("CMV", "CMV"),
            ("INS", "INS"),
        ] {
            let obj = build_do_from_cdc("X", cdc_name);
            assert_eq!(obj.cdc, want, "CDC {cdc_name}");
            assert!(!obj.attributes.is_empty());
        }
        // An unknown CDC yields a single stVal visible string.
        let obj = build_do_from_cdc("X", "WHAT");
        assert_eq!(obj.cdc, "WHAT");
        assert_eq!(obj.attributes.len(), 1);
        assert_eq!(obj.attributes[0].name, "stVal");
    }

    #[test]
    fn coerce_without_templates() {
        assert_eq!(coerce(T::Boolean, "true"), Value::Bool(true));
        assert_eq!(coerce(T::Int32, "2"), Value::Int(2));
        assert_eq!(coerce(T::Uint32, "7"), Value::Uint(7));
        assert_eq!(coerce(T::Float32, "230.0"), Value::Float32(230.0));
        assert_eq!(coerce(T::Float64, "1.5"), Value::Float64(1.5));
        assert_eq!(
            coerce(T::VisibleString, " hi "),
            Value::VisibleString("hi".into())
        );
        // Unparseable numbers become zero, as in Go.
        assert_eq!(coerce(T::Int32, "junk"), Value::Int(0));
    }

    #[test]
    fn address_parsing_is_case_insensitive_on_the_type() {
        let addr = Address {
            p: vec![
                crate::P {
                    ty: "mac-address".into(),
                    value: "01-0C-CD-01-00-09".into(),
                },
                crate::P {
                    ty: "AppId".into(),
                    value: "0x1234".into(),
                },
                crate::P {
                    ty: "VLAN-Id".into(),
                    value: "0x00A".into(),
                },
                crate::P {
                    ty: "vlan-priority".into(),
                    value: "4".into(),
                },
            ],
        };
        let got = read_address(&addr);
        assert_eq!(got.mac, [0x01, 0x0C, 0xCD, 0x01, 0x00, 0x09]);
        assert_eq!(got.app_id, 0x1234);
        assert_eq!(got.vlan_id, 10);
        assert_eq!(got.vlan_pri, 4);
    }
}
