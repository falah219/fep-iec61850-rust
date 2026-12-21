//! The `Substation` section: the single-line description of a substation
//! (IEC 61850-6 clause 9.3).
//!
//! Ported from `pkg/scl/substation.go`.

use serde::Deserialize;

/// Voltage levels, bays, primary equipment and the logical nodes that serve
/// each piece of equipment.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Substation {
    /// Substation name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Description.
    #[serde(rename = "@desc", default)]
    pub desc: String,
    /// The voltage levels.
    #[serde(rename = "VoltageLevel", default)]
    pub voltage_levels: Vec<VoltageLevel>,
    /// Transformers at substation level.
    #[serde(rename = "PowerTransformer", default)]
    pub power_transformers: Vec<PowerTransformer>,
    /// Logical nodes bound at substation level.
    #[serde(rename = "LNode", default)]
    pub lnodes: Vec<LNode>,
}

/// Groups the bays of one nominal voltage.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct VoltageLevel {
    /// Voltage level name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Description.
    #[serde(rename = "@desc", default)]
    pub desc: String,
    /// Nominal voltage.
    #[serde(rename = "Voltage", default)]
    pub voltage: Option<Voltage>,
    /// The bays.
    #[serde(rename = "Bay", default)]
    pub bays: Vec<Bay>,
    /// Transformers at voltage-level scope.
    #[serde(rename = "PowerTransformer", default)]
    pub power_transformers: Vec<PowerTransformer>,
    /// Logical nodes bound at voltage-level scope.
    #[serde(rename = "LNode", default)]
    pub lnodes: Vec<LNode>,
}

/// A nominal voltage value with SI unit and multiplier.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Voltage {
    /// SI unit, normally `V`.
    #[serde(rename = "@unit", default)]
    pub unit: String,
    /// SI multiplier, e.g. `k` or `M`.
    #[serde(rename = "@multiplier", default)]
    pub multiplier: String,
    /// The numeric value.
    #[serde(rename = "$text", default)]
    pub value: String,
}

impl Voltage {
    /// Returns the voltage in kV, or 0 when it cannot be parsed (Go `KV`).
    pub fn kv(&self) -> f64 {
        let Ok(f) = self.value.trim().parse::<f64>() else {
            return 0.0;
        };
        match self.multiplier.as_str() {
            "k" => f,
            "M" => f * 1000.0,
            "m" => f / 1e6,
            "" => f / 1000.0,
            _ => f,
        }
    }
}

/// A feeder, coupler or busbar section.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Bay {
    /// Bay name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Description.
    #[serde(rename = "@desc", default)]
    pub desc: String,
    /// Primary apparatus in the bay.
    #[serde(rename = "ConductingEquipment", default)]
    pub equipment: Vec<ConductingEquipment>,
    /// Transformers in the bay.
    #[serde(rename = "PowerTransformer", default)]
    pub power_transformers: Vec<PowerTransformer>,
    /// Electrical nodes in the bay.
    #[serde(rename = "ConnectivityNode", default)]
    pub connectivity_nodes: Vec<ConnectivityNode>,
    /// Logical nodes bound at bay scope.
    #[serde(rename = "LNode", default)]
    pub lnodes: Vec<LNode>,
}

/// A primary apparatus.
///
/// `ty` is the IEC 61850-6 code: `CBR` circuit breaker, `DIS` disconnector or
/// earthing switch, `CTR`/`VTR` instrument transformers, `IFL` infeeding line,
/// `CAB` cable, `GEN` generator, `BAT` battery, `MOT` motor, `CAP`/`REA`
/// capacitor or reactor, `SAR` surge arrester, `BSH` bushing, `EFN` Petersen
/// coil, `PSH` power shunt, ...
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConductingEquipment {
    /// Equipment name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Description.
    #[serde(rename = "@desc", default)]
    pub desc: String,
    /// IEC 61850-6 equipment type code.
    #[serde(rename = "@type", default)]
    pub ty: String,
    /// Whether the equipment is virtual.
    #[serde(rename = "@virtual", default)]
    pub virtual_: String,
    /// Terminals connecting it to connectivity nodes.
    #[serde(rename = "Terminal", default)]
    pub terminals: Vec<Terminal>,
    /// Logical nodes serving this equipment.
    #[serde(rename = "LNode", default)]
    pub lnodes: Vec<LNode>,
}

impl ConductingEquipment {
    /// Reports whether the equipment is marked virtual.
    pub fn is_virtual(&self) -> bool {
        crate::is_true(&self.virtual_)
    }
}

/// A transformer with its windings.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PowerTransformer {
    /// Transformer name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Description.
    #[serde(rename = "@desc", default)]
    pub desc: String,
    /// Transformer type.
    #[serde(rename = "@type", default)]
    pub ty: String,
    /// The windings.
    #[serde(rename = "TransformerWinding", default)]
    pub windings: Vec<TransformerWinding>,
    /// Logical nodes serving the transformer.
    #[serde(rename = "LNode", default)]
    pub lnodes: Vec<LNode>,
}

/// One winding of a power transformer.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TransformerWinding {
    /// Winding name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Winding type.
    #[serde(rename = "@type", default)]
    pub ty: String,
    /// Terminals of the winding.
    #[serde(rename = "Terminal", default)]
    pub terminals: Vec<Terminal>,
    /// Logical nodes serving the winding.
    #[serde(rename = "LNode", default)]
    pub lnodes: Vec<LNode>,
}

/// Connects equipment to a connectivity node.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Terminal {
    /// Terminal name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Connectivity node path.
    #[serde(rename = "@connectivityNode", default)]
    pub connectivity_node: String,
    /// Connectivity node name.
    #[serde(rename = "@cNodeName", default)]
    pub c_node_name: String,
    /// Bay the node belongs to.
    #[serde(rename = "@bayName", default)]
    pub bay_name: String,
    /// Voltage level the node belongs to.
    #[serde(rename = "@voltageLevelName", default)]
    pub voltage_level_name: String,
    /// Substation the node belongs to.
    #[serde(rename = "@substationName", default)]
    pub substation_name: String,
}

/// An electrical node inside a bay.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConnectivityNode {
    /// Node name.
    #[serde(rename = "@name", default)]
    pub name: String,
    /// Full path name.
    #[serde(rename = "@pathName", default)]
    pub path_name: String,
}

/// Binds a function or piece of equipment to an IED logical node.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LNode {
    /// IED hosting the logical node, or `None` when unbound.
    #[serde(rename = "@iedName", default)]
    pub ied_name: String,
    /// Logical device instance.
    #[serde(rename = "@ldInst", default)]
    pub ld_inst: String,
    /// Name prefix.
    #[serde(rename = "@prefix", default)]
    pub prefix: String,
    /// LN class.
    #[serde(rename = "@lnClass", default)]
    pub ln_class: String,
    /// LN instance.
    #[serde(rename = "@lnInst", default)]
    pub ln_inst: String,
    /// Referenced `LNodeType`.
    #[serde(rename = "@lnType", default)]
    pub ln_type: String,
}

impl LNode {
    /// The logical node name (prefix + class + instance) (Go `LNName`).
    pub fn ln_name(&self) -> String {
        format!("{}{}{}", self.prefix, self.ln_class, self.ln_inst)
    }

    /// The MMS domain (IED name + LD instance) for the usual `IEDName` name
    /// structure (Go `Domain`).
    pub fn domain(&self) -> String {
        format!("{}{}", self.ied_name, self.ld_inst)
    }

    /// Reports whether the LNode refers to a real IED (not `None`)
    /// (Go `Bound`).
    pub fn bound(&self) -> bool {
        !self.ied_name.is_empty() && self.ied_name != "None"
    }

    /// The full object reference of the bound logical node, when bound.
    pub fn reference(&self) -> Option<String> {
        if !self.bound() {
            return None;
        }
        Some(format!("{}/{}", self.domain(), self.ln_name()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::testdata;
    use crate::Scl;

    /// Port of `TestParseSubstation`.
    #[test]
    fn parse_substation() {
        let s = Scl::parse_file(testdata("substation_gi.scd")).expect("parse");
        assert_eq!(s.substations.len(), 1);
        let sub = &s.substations[0];
        assert_eq!(sub.voltage_levels.len(), 2);
        assert_eq!(sub.voltage_levels[0].voltage.as_ref().unwrap().kv(), 150.0);
        assert_eq!(sub.power_transformers.len(), 1);

        // Bays[0] is the busbar; PHT_A is the next one.
        let bay = &sub.voltage_levels[0].bays[1];
        assert_eq!(bay.name, "PHT_A");
        assert_eq!(bay.equipment.len(), 7);
        assert_eq!(bay.lnodes.len(), 1);

        let cb = &bay.equipment[1];
        assert_eq!(cb.ty, "CBR");
        assert_eq!(cb.lnodes.len(), 2);
        assert_eq!(cb.lnodes[1].ln_name(), "XCBR1");
        assert_eq!(cb.lnodes[1].domain(), "RTU1L1");
        assert_eq!(cb.lnodes[1].reference().as_deref(), Some("RTU1L1/XCBR1"));

        let es = &bay.equipment[4];
        assert_eq!(es.name, "QC9");
        assert_eq!(es.terminals[1].c_node_name, "grounded");
    }

    #[test]
    fn voltage_multipliers() {
        let v = |value: &str, mult: &str| Voltage {
            unit: "V".into(),
            multiplier: mult.into(),
            value: value.into(),
        };
        assert_eq!(v("150", "k").kv(), 150.0);
        assert_eq!(v("0.4", "M").kv(), 400.0);
        assert_eq!(v("20000", "").kv(), 20.0);
        assert_eq!(v("nonsense", "k").kv(), 0.0);
    }

    #[test]
    fn unbound_lnodes_are_recognised() {
        let n = LNode {
            ied_name: "None".into(),
            ln_class: "CSWI".into(),
            ln_inst: "1".into(),
            ..Default::default()
        };
        assert!(!n.bound());
        assert!(n.reference().is_none());
        assert_eq!(n.ln_name(), "CSWI1");
    }
}
