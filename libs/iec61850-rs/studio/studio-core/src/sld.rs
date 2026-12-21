//! Single-line diagrams for the HMI view.
//!
//! A diagram is a list of voltage levels, each with a busbar and bays; a bay is
//! an ordered chain of primary equipment hanging from the busbar. Every
//! switching device is bound to an MMS status object (`XCBR`/`XSWI.Pos`) and
//! optionally to a control object (`CSWI.Pos`). A diagram is generated from the
//! SCL Substation section or from a discovered IED model, edited in the UI, and
//! saved as JSON.
//!
//! Ported from `studio/sld.go`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use iec61850_mms::{ObjectName, TypedData, TypedResult};
use iec61850_scl::{Bay, ConductingEquipment, Scl};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::client::{Conn, ServerModel};
use crate::simulator::load_scl;
use crate::state::Studio;
use crate::values::{dbpos_text, quality_text};
use crate::StudioError;

/// A complete diagram (Go `SLDDiagram`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SldDiagram {
    /// Its title.
    pub title: String,
    /// Where it came from: `scl`, `auto` or `file`.
    pub source: String,
    /// Its voltage levels.
    pub levels: Vec<SldLevel>,
    /// Transformers linking two levels.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub transformers: Vec<SldTransformer>,
}

/// A voltage level with one busbar (Go `SLDLevel`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SldLevel {
    /// Its name.
    pub name: String,
    /// Its description.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub desc: String,
    /// Its nominal voltage, in kilovolts.
    pub kv: f64,
    /// Its bays.
    pub bays: Vec<SldBay>,
}

/// A feeder, incomer or coupler (Go `SLDBay`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SldBay {
    /// Its name.
    pub name: String,
    /// Its description.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub desc: String,
    /// Which IED serves it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ied: String,
    /// Drawn from the busbar upwards, for a transformer incomer.
    #[serde(skip_serializing_if = "is_false")]
    pub up: bool,
    /// Its primary equipment, in order from the busbar.
    pub elements: Vec<SldElement>,
    /// Measurements shown beside it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub meas: Vec<SldMeas>,
}

/// One piece of primary equipment (Go `SLDElement`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SldElement {
    /// A stable identifier within the diagram.
    pub id: String,
    /// `CBR`, `DIS`, `ES`, `CTR`, `VTR`, `LINE`, `CAB`, `LOAD`, `GEN`, `CAP`,
    /// `REA`, `SAR` or `OTHER`.
    pub kind: String,
    /// Its name.
    pub name: String,
    /// Its description.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub desc: String,
    /// Which IED serves it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ied: String,
    /// Its logical device (MMS domain).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub domain: String,
    /// Its status object, e.g. `XCBR1$ST$Pos`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    /// Its control object, e.g. `CSWI1$CO$Pos`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub control: String,
}

/// A measurement shown beside a bay (Go `SLDMeas`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SldMeas {
    /// Its label, e.g. `P`.
    pub label: String,
    /// Its unit, e.g. `MW`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unit: String,
    /// Which IED serves it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ied: String,
    /// Its logical device.
    pub domain: String,
    /// The item to read, e.g. `MMXU1$MX$TotW$mag$f`.
    pub item: String,
}

/// A transformer linking two bays of different voltage levels
/// (Go `SLDTransformer`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SldTransformer {
    /// Its name.
    pub name: String,
    /// Its description.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub desc: String,
    /// Its high-voltage end.
    pub hv: SldEnd,
    /// Its low-voltage end.
    pub lv: SldEnd,
}

/// Identifies a bay (Go `SLDEnd`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SldEnd {
    /// The voltage level's name.
    pub level: String,
    /// The bay's name.
    pub bay: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The standard MMXU measurements, in display order (Go `mmxuMeas`).
const MMXU_MEAS: [(&str, &str, &str); 5] = [
    ("P", "MW", "TotW$mag$f"),
    ("Q", "MVAr", "TotVAr$mag$f"),
    ("I", "A", "A$phsA$cVal$mag$f"),
    ("V", "kV", "PhV$phsA$cVal$mag$f"),
    ("f", "Hz", "Hz$mag$f"),
];

impl SldDiagram {
    /// How many bays the diagram holds (Go `bayCount`).
    pub fn bay_count(&self) -> usize {
        self.levels.iter().map(|l| l.bays.len()).sum()
    }

    /// Marks the lower-voltage end of each transformer as an incomer drawn
    /// upwards, and moves transformer bays to the first column so the
    /// transformer can be drawn between the two levels (Go `orient`).
    fn orient(&mut self) {
        let lows: Vec<SldEnd> = self
            .transformers
            .iter()
            .map(|t| {
                if self.level_kv(&t.lv.level) > self.level_kv(&t.hv.level) {
                    t.hv.clone()
                } else {
                    t.lv.clone()
                }
            })
            .collect();
        for level in &mut self.levels {
            for bay in &mut level.bays {
                if lows
                    .iter()
                    .any(|e| e.level == level.name && e.bay == bay.name)
                {
                    bay.up = true;
                }
            }
        }
        let trafo_bays: Vec<(String, String)> = self
            .transformers
            .iter()
            .flat_map(|t| {
                [
                    (t.hv.level.clone(), t.hv.bay.clone()),
                    (t.lv.level.clone(), t.lv.bay.clone()),
                ]
            })
            .collect();
        for level in &mut self.levels {
            let name = level.name.clone();
            level.bays.sort_by_key(|b| {
                !trafo_bays
                    .iter()
                    .any(|(l, bay)| *l == name && *bay == b.name)
            });
        }
    }

    fn level_kv(&self, name: &str) -> f64 {
        self.levels
            .iter()
            .find(|l| l.name == name)
            .map(|l| l.kv)
            .unwrap_or(0.0)
    }
}

/// Matches the names substations give earthing switches (Go `earthName`).
fn earth_name() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(^|[^A-Z])(QC|QE|ES)\d*|earth|ground|tanah").expect("a valid pattern")
    })
}

/// Maps an SCL equipment type to a diagram symbol (Go `sclKind`).
fn scl_kind(ce: &ConductingEquipment) -> &'static str {
    match ce.ty.to_ascii_uppercase().as_str() {
        "CBR" => "CBR",
        "DIS" => {
            // IEC 61850-6 has no separate earthing-switch type: one is a
            // disconnector tied to the "grounded" node, or named QC/QE.
            let grounded = ce.terminals.iter().any(|t| {
                t.c_node_name.eq_ignore_ascii_case("grounded")
                    || t.connectivity_node
                        .to_ascii_lowercase()
                        .ends_with("/grounded")
            });
            if grounded || earth_name().is_match(&ce.name) || earth_name().is_match(&ce.desc) {
                "ES"
            } else {
                "DIS"
            }
        }
        "CTR" => "CTR",
        "VTR" => "VTR",
        "IFL" | "LIN" => "LINE",
        "CAB" => "CAB",
        "GEN" => "GEN",
        "CAP" => "CAP",
        "REA" => "REA",
        "SAR" => "SAR",
        "MOT" | "PSH" | "BAT" => "LOAD",
        _ => "OTHER",
    }
}

/// The standard measurements of an MMXU, keeping only those the device has
/// when `have` is given (Go `mmxuMeasFor`).
fn mmxu_meas_for(
    ied: &str,
    domain: &str,
    ln: &str,
    have: Option<&std::collections::HashSet<String>>,
) -> Vec<SldMeas> {
    MMXU_MEAS
        .iter()
        .filter_map(|(label, unit, path)| {
            let item = format!("{ln}$MX${path}");
            if let Some(have) = have {
                if !have.contains(&item) {
                    return None;
                }
            }
            Some(SldMeas {
                label: (*label).to_string(),
                unit: (*unit).to_string(),
                ied: ied.to_string(),
                domain: domain.to_string(),
                item,
            })
        })
        .collect()
}

fn first_non_empty(values: &[&str]) -> String {
    values
        .iter()
        .find(|v| !v.is_empty())
        .unwrap_or(&"")
        .to_string()
}

/// Builds a bay from an SCL bay (Go `sclBay`).
fn scl_bay(bay: &Bay) -> SldBay {
    let mut b = SldBay {
        name: bay.name.clone(),
        desc: bay.desc.clone(),
        ..Default::default()
    };
    for (i, ce) in bay.equipment.iter().enumerate() {
        let mut e = SldElement {
            id: format!("{}.{}.{i}", bay.name, ce.name),
            name: ce.name.clone(),
            desc: ce.desc.clone(),
            kind: scl_kind(ce).to_string(),
            ..Default::default()
        };
        for ln in ce.lnodes.iter().filter(|ln| ln.bound()) {
            match ln.ln_class.as_str() {
                "XCBR" | "XSWI" => {
                    e.ied = ln.ied_name.clone();
                    e.domain = ln.domain();
                    e.status = format!("{}$ST$Pos", ln.ln_name());
                }
                "CSWI" => {
                    if e.domain.is_empty() {
                        e.ied = ln.ied_name.clone();
                        e.domain = ln.domain();
                    }
                    e.control = format!("{}$CO$Pos", ln.ln_name());
                    if e.status.is_empty() {
                        e.status = format!("{}$ST$Pos", ln.ln_name());
                    }
                }
                _ => {
                    if e.domain.is_empty() {
                        e.ied = ln.ied_name.clone();
                        e.domain = ln.domain();
                    }
                }
            }
        }
        // A switch's own status wins over a controller's, whatever the order.
        for ln in ce
            .lnodes
            .iter()
            .filter(|ln| ln.bound() && (ln.ln_class == "XCBR" || ln.ln_class == "XSWI"))
        {
            e.status = format!("{}$ST$Pos", ln.ln_name());
            e.domain = ln.domain();
        }
        if b.ied.is_empty() {
            b.ied = e.ied.clone();
        }
        b.elements.push(e);
    }
    for ln in bay
        .lnodes
        .iter()
        .filter(|ln| ln.bound() && ln.ln_class == "MMXU")
    {
        b.meas.extend(mmxu_meas_for(
            &ln.ied_name,
            &ln.domain(),
            &ln.ln_name(),
            None,
        ));
        if b.ied.is_empty() {
            b.ied = ln.ied_name.clone();
        }
    }
    b
}

/// Builds a diagram from the Substation section of an SCL document
/// (Go `sldFromSCL`).
pub fn from_scl(doc: &Scl) -> Result<SldDiagram, StudioError> {
    if doc.substations.is_empty() {
        return Err(StudioError::Message(
            "file SCL tidak memiliki bagian <Substation>; gunakan 'Buat dari model IED'".into(),
        ));
    }
    let mut d = SldDiagram {
        source: "scl".into(),
        ..Default::default()
    };
    for sub in &doc.substations {
        if d.title.is_empty() {
            d.title = first_non_empty(&[&sub.desc, &sub.name]);
        }
        // Transformers can be declared at the substation, voltage level or bay.
        let mut transformers: Vec<&iec61850_scl::PowerTransformer> =
            sub.power_transformers.iter().collect();
        for vl in &sub.voltage_levels {
            let mut level = SldLevel {
                name: vl.name.clone(),
                desc: vl.desc.clone(),
                kv: vl.voltage.as_ref().map(|v| v.kv()).unwrap_or(0.0),
                bays: Vec::new(),
            };
            transformers.extend(vl.power_transformers.iter());
            for bay in &vl.bays {
                transformers.extend(bay.power_transformers.iter());
                let b = scl_bay(bay);
                // A busbar section carries neither equipment nor measurements.
                if b.elements.is_empty() && b.meas.is_empty() {
                    continue;
                }
                level.bays.push(b);
            }
            d.levels.push(level);
        }
        for pt in transformers {
            let mut ends = Vec::new();
            for w in &pt.windings {
                for t in &w.terminals {
                    let (mut level, mut bay) = (t.voltage_level_name.clone(), t.bay_name.clone());
                    if level.is_empty() || bay.is_empty() {
                        // Derive from the path "Substation/VoltageLevel/Bay/CN".
                        let p: Vec<&str> = t.connectivity_node.split('/').collect();
                        if p.len() >= 4 {
                            level = p[p.len() - 3].to_string();
                            bay = p[p.len() - 2].to_string();
                        }
                    }
                    if !level.is_empty() && !bay.is_empty() {
                        ends.push(SldEnd { level, bay });
                    }
                }
            }
            if ends.len() >= 2 {
                d.transformers.push(SldTransformer {
                    name: pt.name.clone(),
                    desc: pt.desc.clone(),
                    hv: ends[0].clone(),
                    lv: ends[1].clone(),
                });
            }
        }
    }
    d.orient();
    Ok(d)
}

/// Splits a logical-node name into prefix, class and instance
/// (Go `lnNameRe` and `lnInfo`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LnInfo {
    name: String,
    prefix: String,
    class: String,
    inst: String,
}

fn ln_name_re() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(.*?)(XCBR|XSWI|CSWI|TCTR|TVTR|MMXU|YPTR)(\d+)$").expect("a valid pattern")
    })
}

fn parse_ln(name: &str) -> Option<LnInfo> {
    let c = ln_name_re().captures(name)?;
    Some(LnInfo {
        name: name.to_string(),
        prefix: c[1].to_string(),
        class: c[2].to_string(),
        inst: c[3].to_string(),
    })
}

/// Orders logical nodes by class, prefix and numeric instance
/// (Go `lnLess`).
fn ln_sort_key(l: &LnInfo) -> (String, String, u32) {
    (
        l.class.clone(),
        l.prefix.clone(),
        l.inst.parse().unwrap_or(0),
    )
}

/// Finds the switch controller for a switch: same prefix and instance first,
/// then the same instance, then any controller with the same prefix
/// (Go `pairCSWI`).
fn pair_cswi(sw: &LnInfo, lns: &BTreeMap<String, LnInfo>) -> String {
    let same = format!("{}CSWI{}", sw.prefix, sw.inst);
    if lns.get(&same).is_some_and(|l| l.class == "CSWI") {
        return same;
    }
    let bare = format!("CSWI{}", sw.inst);
    if lns.get(&bare).is_some_and(|l| l.class == "CSWI") {
        return bare;
    }
    if !sw.prefix.is_empty() {
        if let Some((name, _)) = lns
            .iter()
            .find(|(_, l)| l.class == "CSWI" && l.prefix == sw.prefix)
        {
            return name.clone();
        }
    }
    String::new()
}

/// Derives bays from the item names of each logical device. `read_int` reads
/// `XSWI.SwTyp`, where 3 and 4 mean an earthing switch (Go `sldFromModel`).
pub fn from_model(
    title: &str,
    model: &ServerModel,
    mut read_int: impl FnMut(&str, &str) -> Option<i64>,
) -> SldDiagram {
    let mut level = SldLevel {
        name: "Bus".into(),
        ..Default::default()
    };
    let mut meas_only: Vec<SldBay> = Vec::new();

    for dm in &model.domains {
        let have: std::collections::HashSet<String> = dm.items.iter().cloned().collect();
        let mut lns: BTreeMap<String, LnInfo> = BTreeMap::new();
        for it in &dm.items {
            let ln = it.split('$').next().unwrap_or("");
            if let Some(info) = parse_ln(ln) {
                lns.insert(ln.to_string(), info);
            }
        }
        let mut names: Vec<&LnInfo> = lns.values().collect();
        names.sort_by_key(|l| ln_sort_key(l));

        let mut bay = SldBay {
            name: dm.name.clone(),
            ied: title.to_string(),
            ..Default::default()
        };
        let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
        let (mut breakers, mut disconnectors, mut earths, mut cts, mut vts) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());

        for l in &names {
            if l.class != "XCBR" && l.class != "XSWI" {
                continue;
            }
            if !have.contains(&format!("{}$ST$Pos", l.name))
                && !have.contains(&format!("{}$ST$Pos$stVal", l.name))
            {
                continue;
            }
            let mut e = SldElement {
                id: format!("{}.{}", dm.name, l.name),
                name: l.name.clone(),
                ied: title.to_string(),
                domain: dm.name.clone(),
                status: format!("{}$ST$Pos", l.name),
                kind: if l.class == "XCBR" { "CBR" } else { "DIS" }.to_string(),
                ..Default::default()
            };
            let ctl = pair_cswi(l, &lns);
            if !ctl.is_empty() && have.contains(&format!("{ctl}$CO$Pos$Oper")) {
                e.control = format!("{ctl}$CO$Pos");
                used.insert(ctl);
            }
            if l.class == "XSWI" {
                if earth_name().is_match(&l.prefix) {
                    e.kind = "ES".into();
                } else if have.contains(&format!("{}$ST$SwTyp$stVal", l.name)) {
                    if let Some(v) = read_int(&dm.name, &format!("{}$ST$SwTyp$stVal", l.name)) {
                        if v == 3 || v == 4 {
                            e.kind = "ES".into();
                        }
                    }
                }
            }
            match e.kind.as_str() {
                "CBR" => breakers.push(e),
                "ES" => earths.push(e),
                _ => disconnectors.push(e),
            }
        }

        // A switch controller with no switch logical node is shown itself.
        for l in &names {
            if l.class != "CSWI"
                || used.contains(&l.name)
                || !have.contains(&format!("{}$CO$Pos$Oper", l.name))
            {
                continue;
            }
            let upper = l.prefix.to_ascii_uppercase();
            let breaker = upper.contains("QA") || upper.contains("CB") || breakers.is_empty();
            let e = SldElement {
                id: format!("{}.{}", dm.name, l.name),
                name: l.name.clone(),
                ied: title.to_string(),
                domain: dm.name.clone(),
                status: format!("{}$ST$Pos", l.name),
                control: format!("{}$CO$Pos", l.name),
                kind: if breaker { "CBR" } else { "DIS" }.to_string(),
                ..Default::default()
            };
            if breaker {
                breakers.push(e);
            } else {
                disconnectors.push(e);
            }
        }

        for l in &names {
            match l.class.as_str() {
                "TCTR" => cts.push(SldElement {
                    id: format!("{}.{}", dm.name, l.name),
                    name: l.name.clone(),
                    kind: "CTR".into(),
                    ied: title.to_string(),
                    domain: dm.name.clone(),
                    ..Default::default()
                }),
                "TVTR" => vts.push(SldElement {
                    id: format!("{}.{}", dm.name, l.name),
                    name: l.name.clone(),
                    kind: "VTR".into(),
                    ied: title.to_string(),
                    domain: dm.name.clone(),
                    ..Default::default()
                }),
                "MMXU" if bay.meas.is_empty() => {
                    bay.meas = mmxu_meas_for(title, &dm.name, &l.name, Some(&have));
                }
                _ => {}
            }
        }

        // A typical feeder, from the busbar outwards: bus disconnector,
        // breaker, CT, line disconnectors, earthing switch, VT, line.
        if !disconnectors.is_empty() {
            bay.elements.push(disconnectors[0].clone());
        }
        bay.elements.extend(breakers.iter().cloned());
        if let Some(ct) = cts.first() {
            bay.elements.push(ct.clone());
        }
        if disconnectors.len() > 1 {
            bay.elements.extend(disconnectors[1..].iter().cloned());
        }
        bay.elements.extend(earths.iter().cloned());
        if let Some(vt) = vts.first() {
            bay.elements.push(vt.clone());
        }
        if breakers.is_empty() && disconnectors.is_empty() && earths.is_empty() {
            if !bay.meas.is_empty() {
                meas_only.push(bay);
            }
            continue;
        }
        bay.elements.push(SldElement {
            id: format!("{}.LINE", dm.name),
            kind: "LINE".into(),
            ..Default::default()
        });
        level.bays.push(bay);
    }

    // Measurement-only logical devices join the single switchgear bay when
    // there is exactly one; otherwise they get their own column.
    for mut mb in meas_only {
        if level.bays.len() == 1 && level.bays[0].meas.is_empty() {
            level.bays[0].meas = mb.meas;
            continue;
        }
        mb.elements = vec![SldElement {
            id: format!("{}.LINE", mb.name),
            kind: "LINE".into(),
            ..Default::default()
        }];
        level.bays.push(mb);
    }

    SldDiagram {
        title: title.to_string(),
        source: "auto".into(),
        levels: vec![level],
        transformers: Vec::new(),
    }
}

/// Asks for the state of one switch or one measurement (Go `SLDProbe`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SldProbe {
    /// Identifies the probe in the answer.
    pub key: String,
    /// The logical device to read from.
    pub domain: String,
    /// A data object reference, e.g. `XCBR1$ST$Pos`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    /// A measurement leaf.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub item: String,
}

/// The decoded state of a probe (Go `SLDState`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SldState {
    /// Which probe this answers.
    pub key: String,
    /// Whether the read succeeded.
    pub ok: bool,
    /// `open`, `closed`, `intermediate` or `bad`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pos: String,
    /// The measured value.
    pub value: f64,
    /// The value, rendered.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// The quality, decoded.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub quality: String,
    /// `good`, `invalid` or `questionable`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub valid: String,
    /// Whether the value is a test value.
    #[serde(skip_serializing_if = "is_false")]
    pub test: bool,
    /// Whether updates are blocked by an operator.
    #[serde(skip_serializing_if = "is_false")]
    pub blocked: bool,
    /// The value's timestamp.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub time: String,
    /// Why the read failed, when it did.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// Maps a measurement leaf to its quality attribute, e.g.
/// `MMXU1$MX$A$phsA$cVal$mag$f` to `MMXU1$MX$A$phsA$q` (Go `measQuality`).
pub fn meas_quality(item: &str) -> String {
    let p: Vec<&str> = item.split('$').collect();
    let mut i = p.len();
    while i > 3 {
        i -= 1;
        if matches!(p[i], "mag" | "cVal" | "instMag" | "instCVal" | "f" | "i") {
            continue;
        }
        return format!("{}$q", p[..=i].join("$"));
    }
    if p.len() >= 3 {
        return format!("{}$q", p[..3].join("$"));
    }
    String::new()
}

/// Decodes a switch position, however the device encodes it (Go `posOf`).
pub fn pos_of(td: &TypedData) -> &'static str {
    match td {
        TypedData::BitString { bits, .. } if bits.len() >= 2 => {
            match dbpos_text(&bits[..2]).as_str() {
                "on" => "closed",
                "off" => "open",
                "intermediate" => "intermediate",
                _ => "bad",
            }
        }
        // Some devices send a Dbpos as a plain enumeration.
        TypedData::Integer(n) => match n {
            0 => "intermediate",
            1 => "open",
            2 => "closed",
            _ => "bad",
        },
        TypedData::Unsigned(n) => match n {
            0 => "intermediate",
            1 => "open",
            2 => "closed",
            _ => "bad",
        },
        // An SPS or SPC status.
        TypedData::Boolean(true) => "closed",
        TypedData::Boolean(false) => "open",
        _ => "bad",
    }
}

fn as_f64(td: &TypedData) -> Option<f64> {
    match td {
        TypedData::Float32(f) if !f.is_nan() => Some(*f as f64),
        TypedData::Float64(f) if !f.is_nan() => Some(*f),
        TypedData::Integer(n) => Some(*n as f64),
        TypedData::Unsigned(n) => Some(*n as f64),
        _ => None,
    }
}

/// How many variables are read per request (Go's `batch`).
const BATCH: usize = 60;

impl Studio {
    /// Builds a diagram from the Substation section of an SCL file
    /// (Go `SLDFromSCL`).
    pub fn sld_from_scl(&self, path: &str) -> Result<SldDiagram, StudioError> {
        let doc = load_scl(path)?;
        let d = from_scl(&doc)?;
        self.log(
            "info",
            "hmi",
            format!(
                "Diagram dari SCL: {} level, {} bay",
                d.levels.len(),
                d.bay_count()
            ),
        );
        Ok(d)
    }

    /// Builds a diagram from the logical nodes of a connected IED: one bay per
    /// logical device that holds switchgear (Go `SLDAuto`).
    pub async fn sld_auto(&self, id: &str) -> Result<SldDiagram, StudioError> {
        let conn = self.conn(id)?;
        let model = self.discover(id).await?;
        // Reading SwTyp needs the association, which the builder cannot await
        // in, so the values it may ask for are fetched first.
        let sw_types = read_switch_types(&conn, &model).await;
        let d = from_model(&conn.config().name, &model, |domain, item| {
            sw_types.get(&format!("{domain}/{item}")).copied()
        });
        self.log(
            "info",
            "hmi",
            format!(
                "Diagram otomatis dari {}: {} bay",
                conn.config().name,
                d.bay_count()
            ),
        );
        Ok(d)
    }

    /// Reads the state of every probe of one association, in as few MMS
    /// requests as possible (Go `SLDRead`).
    pub async fn sld_read(
        &self,
        id: &str,
        probes: Vec<SldProbe>,
    ) -> Result<Vec<SldState>, StudioError> {
        let conn = self.conn(id)?;
        // Which probe and attribute each name belongs to.
        let mut names: Vec<ObjectName> = Vec::new();
        let mut slots: Vec<(usize, &'static str)> = Vec::new();
        for (i, p) in probes.iter().enumerate() {
            if !p.status.is_empty() {
                for attr in ["stVal", "q", "t"] {
                    names.push(ObjectName::new(
                        p.domain.as_str(),
                        format!("{}${attr}", p.status),
                    ));
                    slots.push((i, attr));
                }
            } else if !p.item.is_empty() {
                names.push(ObjectName::new(p.domain.as_str(), p.item.as_str()));
                slots.push((i, "mag"));
                let q = meas_quality(&p.item);
                if !q.is_empty() {
                    names.push(ObjectName::new(p.domain.as_str(), q));
                    slots.push((i, "q"));
                }
            }
        }

        let mut out: Vec<SldState> = probes
            .iter()
            .map(|p| SldState {
                key: p.key.clone(),
                ..Default::default()
            })
            .collect();

        for (chunk, chunk_slots) in names.chunks(BATCH).zip(slots.chunks(BATCH)) {
            let r = conn.client().read_typed(chunk).await;
            let res = match r {
                Ok(res) => res,
                Err(e) => {
                    for (probe, _) in chunk_slots {
                        out[*probe].error = e.to_string();
                    }
                    continue;
                }
            };
            for ((probe, attr), result) in chunk_slots.iter().zip(res) {
                let st = &mut out[*probe];
                let data = match result {
                    TypedResult::Failure(code) => {
                        if *attr == "stVal" || *attr == "mag" {
                            st.error = iec61850_mms::data_access_error::name(code).to_string();
                        }
                        continue;
                    }
                    TypedResult::Success(data) => data,
                };
                match *attr {
                    "stVal" => {
                        st.ok = true;
                        st.pos = pos_of(&data).to_string();
                        st.text = crate::values::to_jvalue(&data, "stVal").text;
                    }
                    "mag" => {
                        st.ok = true;
                        match as_f64(&data) {
                            Some(f) => {
                                st.value = f;
                                st.text = format!("{f}");
                            }
                            None => st.text = crate::values::to_jvalue(&data, "").text,
                        }
                    }
                    "q" => {
                        if let TypedData::BitString { bits, .. } = &data {
                            st.quality = quality_text(bits);
                            st.valid = st
                                .quality
                                .split_whitespace()
                                .next()
                                .unwrap_or_default()
                                .to_string();
                            st.test = bits.get(11).copied().unwrap_or(false);
                            st.blocked = bits.get(12).copied().unwrap_or(false);
                        }
                    }
                    "t" => st.time = crate::values::to_jvalue(&data, "t").text,
                    _ => {}
                }
            }
        }
        Ok(out)
    }
}

/// Reads `XSWI.SwTyp` for every switch of a model, so the diagram builder can
/// tell an earthing switch from a disconnector without awaiting.
async fn read_switch_types(conn: &Arc<Conn>, model: &ServerModel) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    for dm in &model.domains {
        let names: Vec<ObjectName> = dm
            .items
            .iter()
            .filter(|it| it.ends_with("$ST$SwTyp$stVal"))
            .map(|it| ObjectName::new(dm.name.as_str(), it.as_str()))
            .collect();
        for chunk in names.chunks(BATCH) {
            let Ok(res) = conn.client().read_typed(chunk).await else {
                continue;
            };
            for (name, result) in chunk.iter().zip(res) {
                if let TypedResult::Success(td) = result {
                    if let Some(v) = as_f64(&td) {
                        out.insert(format!("{}/{}", name.domain, name.item), v as i64);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::DomainModel;

    fn testdata(name: &str) -> String {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn a_file_without_a_substation_section_is_refused() {
        let doc = load_scl(&testdata("example.scd")).unwrap();
        let err = from_scl(&doc).unwrap_err().to_string();
        assert!(err.contains("<Substation>"), "{err}");
    }

    #[test]
    fn the_substation_example_becomes_a_diagram() {
        let app = Studio::headless();
        let d = app.sld_from_scl("builtin-gi").expect("diagram");
        assert_eq!(d.source, "scl");
        assert!(!d.title.is_empty());
        assert!(d.levels.len() >= 2, "a GI has at least two voltage levels");
        assert!(d.bay_count() > 0);

        // Levels carry their nominal voltage, and bays their equipment.
        let kvs: Vec<f64> = d.levels.iter().map(|l| l.kv).collect();
        assert!(kvs.iter().any(|kv| *kv > 100.0), "a 150 kV level: {kvs:?}");
        let bay = d
            .levels
            .iter()
            .flat_map(|l| &l.bays)
            .find(|b| b.elements.iter().any(|e| e.kind == "CBR"))
            .expect("a bay with a breaker");
        let cbr = bay.elements.iter().find(|e| e.kind == "CBR").unwrap();
        assert!(
            cbr.status.ends_with("$ST$Pos"),
            "a breaker is bound to a status object: {cbr:?}"
        );
        assert!(!cbr.domain.is_empty());

        // A transformer links two levels, and its lower-voltage end is drawn
        // upwards from that level's busbar.
        let t = d
            .transformers
            .first()
            .expect("the example has a transformer");
        assert_ne!(t.hv.level, t.lv.level);
        let kv_of = |name: &str| d.levels.iter().find(|l| l.name == name).unwrap().kv;
        let low = if kv_of(&t.lv.level) <= kv_of(&t.hv.level) {
            &t.lv
        } else {
            &t.hv
        };
        let level = d.levels.iter().find(|l| l.name == low.level).unwrap();
        let bay = level
            .bays
            .iter()
            .find(|b| b.name == low.bay)
            .expect("the transformer's bay");
        assert!(bay.up, "the incomer is drawn upwards: {bay:?}");
        assert_eq!(
            level.bays[0].name, low.bay,
            "the transformer bay comes first in its level"
        );
    }

    #[test]
    fn earthing_switches_are_recognised_by_type_and_name() {
        let mut ce = ConductingEquipment {
            name: "QB1".into(),
            ty: "DIS".into(),
            ..Default::default()
        };
        assert_eq!(scl_kind(&ce), "DIS");
        ce.name = "QC1".into();
        assert_eq!(scl_kind(&ce), "ES", "QC is an earthing switch by name");
        ce.name = "QB1".into();
        ce.desc = "Earth switch".into();
        assert_eq!(scl_kind(&ce), "ES");

        ce.desc = String::new();
        ce.terminals = vec![iec61850_scl::Terminal {
            c_node_name: "grounded".into(),
            ..Default::default()
        }];
        assert_eq!(scl_kind(&ce), "ES", "a grounded terminal makes it one");

        for (ty, kind) in [
            ("CBR", "CBR"),
            ("CTR", "CTR"),
            ("VTR", "VTR"),
            ("IFL", "LINE"),
            ("CAB", "CAB"),
            ("GEN", "GEN"),
            ("CAP", "CAP"),
            ("REA", "REA"),
            ("SAR", "SAR"),
            ("MOT", "LOAD"),
            ("ZZZ", "OTHER"),
        ] {
            let ce = ConductingEquipment {
                name: "X".into(),
                ty: ty.into(),
                ..Default::default()
            };
            assert_eq!(scl_kind(&ce), kind, "{ty}");
        }
    }

    #[test]
    fn a_feeder_is_derived_from_a_browsed_model() {
        let items: Vec<String> = [
            "QB1XSWI1$ST$Pos",
            "QB1XSWI1$ST$Pos$stVal",
            "QA1XCBR1$ST$Pos",
            "QA1XCBR1$ST$Pos$stVal",
            "QA1CSWI1$CO$Pos$Oper",
            "QC1XSWI1$ST$Pos",
            "TCTR1$ST$x",
            "TVTR1$ST$x",
            "MMXU1$MX$TotW$mag$f",
            "MMXU1$MX$Hz$mag$f",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let model = ServerModel {
            conn_id: "C1".into(),
            domains: vec![DomainModel {
                name: "BAY1".into(),
                items,
                ..Default::default()
            }],
            ..Default::default()
        };

        let d = from_model("RTU1", &model, |_, _| None);
        assert_eq!(d.source, "auto");
        assert_eq!(d.levels.len(), 1);
        assert_eq!(d.levels[0].bays.len(), 1);
        let bay = &d.levels[0].bays[0];
        assert_eq!(bay.name, "BAY1");
        assert_eq!(bay.ied, "RTU1");

        let kinds: Vec<&str> = bay.elements.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec!["DIS", "CBR", "CTR", "ES", "VTR", "LINE"],
            "a feeder runs from the busbar outwards"
        );
        let cbr = bay.elements.iter().find(|e| e.kind == "CBR").unwrap();
        assert_eq!(cbr.status, "QA1XCBR1$ST$Pos");
        assert_eq!(
            cbr.control, "QA1CSWI1$CO$Pos",
            "the breaker is paired with its controller"
        );
        // QC1 is an earthing switch by name, with no control object.
        let es = bay.elements.iter().find(|e| e.kind == "ES").unwrap();
        assert_eq!(es.status, "QC1XSWI1$ST$Pos");
        assert!(es.control.is_empty());

        // Only the measurements the device actually has are listed.
        let labels: Vec<&str> = bay.meas.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, vec!["P", "f"]);
        assert_eq!(bay.meas[0].item, "MMXU1$MX$TotW$mag$f");
    }

    #[test]
    fn switch_type_three_marks_an_earthing_switch() {
        let model = ServerModel {
            domains: vec![DomainModel {
                name: "BAY1".into(),
                items: ["QB9XSWI1$ST$Pos", "QB9XSWI1$ST$SwTyp$stVal"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        // Without SwTyp it is a disconnector.
        let d = from_model("RTU1", &model, |_, _| None);
        assert_eq!(d.levels[0].bays[0].elements[0].kind, "DIS");
        // SwTyp 3 makes it an earthing switch.
        let d = from_model("RTU1", &model, |_, _| Some(3));
        assert_eq!(d.levels[0].bays[0].elements[0].kind, "ES");
    }

    #[test]
    fn a_measurement_only_device_joins_the_single_bay() {
        let model = ServerModel {
            domains: vec![
                DomainModel {
                    name: "BAY1".into(),
                    items: ["QA1XCBR1$ST$Pos"].iter().map(|s| s.to_string()).collect(),
                    ..Default::default()
                },
                DomainModel {
                    name: "MEAS".into(),
                    items: ["MMXU1$MX$TotW$mag$f"]
                        .iter()
                        .map(|s| s.to_string())
                        .collect(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let d = from_model("RTU1", &model, |_, _| None);
        assert_eq!(d.levels[0].bays.len(), 1, "MEAS joined BAY1");
        assert_eq!(d.levels[0].bays[0].meas.len(), 1);
        assert_eq!(d.levels[0].bays[0].meas[0].domain, "MEAS");
    }

    #[test]
    fn a_controller_without_a_switch_is_shown_itself() {
        let model = ServerModel {
            domains: vec![DomainModel {
                name: "BAY1".into(),
                items: ["QA1CSWI1$CO$Pos$Oper", "QA1CSWI1$ST$Pos"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let d = from_model("RTU1", &model, |_, _| None);
        let bay = &d.levels[0].bays[0];
        assert_eq!(bay.elements[0].kind, "CBR");
        assert_eq!(bay.elements[0].control, "QA1CSWI1$CO$Pos");
    }

    #[test]
    fn switch_positions_decode_from_every_encoding() {
        assert_eq!(
            pos_of(&TypedData::BitString {
                raw: vec![],
                bits: vec![true, false]
            }),
            "closed"
        );
        assert_eq!(
            pos_of(&TypedData::BitString {
                raw: vec![],
                bits: vec![false, true]
            }),
            "open"
        );
        assert_eq!(
            pos_of(&TypedData::BitString {
                raw: vec![],
                bits: vec![false, false]
            }),
            "intermediate"
        );
        assert_eq!(
            pos_of(&TypedData::BitString {
                raw: vec![],
                bits: vec![true, true]
            }),
            "bad"
        );
        assert_eq!(pos_of(&TypedData::Integer(2)), "closed");
        assert_eq!(pos_of(&TypedData::Unsigned(1)), "open");
        assert_eq!(pos_of(&TypedData::Integer(7)), "bad");
        assert_eq!(pos_of(&TypedData::Boolean(true)), "closed");
        assert_eq!(pos_of(&TypedData::Boolean(false)), "open");
        assert_eq!(pos_of(&TypedData::VisibleString("x".into())), "bad");
    }

    #[test]
    fn measurement_quality_attributes_are_derived() {
        assert_eq!(
            meas_quality("MMXU1$MX$A$phsA$cVal$mag$f"),
            "MMXU1$MX$A$phsA$q"
        );
        assert_eq!(meas_quality("MMXU1$MX$TotW$mag$f"), "MMXU1$MX$TotW$q");
        assert_eq!(meas_quality("MMXU1$MX$Hz$mag$f"), "MMXU1$MX$Hz$q");
        assert_eq!(meas_quality("MMXU1$MX$Hz"), "MMXU1$MX$Hz$q");
        assert_eq!(meas_quality("x"), "");
    }

    #[test]
    fn controllers_pair_by_prefix_then_instance() {
        let mut lns = BTreeMap::new();
        for n in ["QA1XCBR1", "QA1CSWI1", "CSWI2", "QB1XSWI2"] {
            lns.insert(n.to_string(), parse_ln(n).expect(n));
        }
        let cbr = parse_ln("QA1XCBR1").unwrap();
        assert_eq!(
            pair_cswi(&cbr, &lns),
            "QA1CSWI1",
            "same prefix and instance"
        );
        let swi = parse_ln("QB1XSWI2").unwrap();
        assert_eq!(pair_cswi(&swi, &lns), "CSWI2", "same instance");
        let lone = parse_ln("QZ9XSWI9").unwrap();
        assert_eq!(pair_cswi(&lone, &lns), "", "no controller");
    }

    #[test]
    fn logical_node_names_are_split_and_ordered() {
        let l = parse_ln("QA1XCBR12").expect("a switch");
        assert_eq!(
            (l.prefix.as_str(), l.class.as_str(), l.inst.as_str()),
            ("QA1", "XCBR", "12")
        );
        assert!(parse_ln("LLN0").is_none());
        assert!(parse_ln("GGIO1").is_none(), "not a diagram class");

        // Instances order numerically, not as text.
        let mut names: Vec<LnInfo> = ["XCBR2", "XCBR10", "XCBR1"]
            .iter()
            .map(|n| parse_ln(n).unwrap())
            .collect();
        names.sort_by_key(ln_sort_key);
        let order: Vec<&str> = names.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(order, vec!["XCBR1", "XCBR2", "XCBR10"]);
    }

    #[test]
    fn a_diagram_round_trips_through_json() {
        let app = Studio::headless();
        let d = app.sld_from_scl("builtin-gi").expect("diagram");
        let json = serde_json::to_string(&d).expect("serialise");
        let back: SldDiagram = serde_json::from_str(&json).expect("parse");
        assert_eq!(back.title, d.title);
        assert_eq!(back.bay_count(), d.bay_count());
        assert_eq!(back.transformers.len(), d.transformers.len());
    }
}
