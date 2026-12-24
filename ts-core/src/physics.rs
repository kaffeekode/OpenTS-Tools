//! Physics table: a typed row model over a converted engine blueprint
//! (`cEngineBlueprint`) or engine simulation blueprint (`cEngineSimBlueprint`, diesel/electric or steam).
//!
//! Behaviour not verified against a real RailWorks run. Built from research notes (row lists, label = XML tag, columns
//! Item | Data | Key) and from one real KR50EX blueprint/simulation pair.
//! Assumptions: the scope of a tag inside the file (which container it must sit in) is guessed from the
//! tag lists; "Key" is shown as the section path; values are raw, without unit conversion; a missing tag gives
//! "<tag> was not found"; bool (`d:type="bool"` as 0/1, or `eTrue`/`eFalse` strings) and text (XML-escaped) leaves are
//! editable besides numbers.

use crate::editor::set_numeric_at;

/// What kind of value a row holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Num,
    Bool,
    Text,
    /// `Provider\Product\BlueprintID` composite; read-only.
    Ref,
    /// Path of a `CsvFile` child (curve file); editable as text.
    Csv,
}

/// Which table is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Blueprint,
    SimDiesel,
    SimSteam,
}

/// One grid row. `at` is the byte offset of the editable leaf element (`None`: read-only or missing).
#[derive(Debug, Clone, PartialEq)]
pub struct PhysRow {
    /// The XML tag (the "Item" column).
    pub label: String,
    pub kind: RowKind,
    /// Display value ("Data" column), XML-unescaped.
    pub value: String,
    /// Section path of the element ("Key" column in this port).
    pub key: String,
    pub at: Option<usize>,
    /// False for a listed tag that is not in the file ("<tag> was not found").
    pub found: bool,
    /// True if the tag is on the fixed list, false for unlisted numeric tags appended at the end.
    pub listed: bool,
}

impl PhysRow {
    pub fn editable(&self) -> bool {
        self.found && self.at.is_some() && self.kind != RowKind::Ref
    }
}

struct Elem {
    name: String,
    at: usize,
    dtype: Option<String>,
    parents: Vec<String>,
    /// Text range of a leaf element.
    leaf: Option<(usize, usize)>,
    end: usize,
}

fn scan(xml: &str) -> Vec<Elem> {
    let mut out: Vec<Elem> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut pos = 0;
    while let Some(i) = xml[pos..].find('<') {
        let at = pos + i;
        let rest = &xml[at..];
        let skip_to = |pat: &str| rest.find(pat).map(|k| at + k + pat.len());
        let next = if rest.starts_with("<!--") {
            skip_to("-->")
        } else if rest.starts_with("<![CDATA[") {
            skip_to("]]>")
        } else if rest.starts_with("<?") {
            skip_to("?>")
        } else if rest.starts_with("<!") {
            skip_to(">")
        } else if rest.starts_with("</") {
            let Some(gt) = rest.find('>') else { break };
            if let Some(idx) = stack.pop() {
                out[idx].end = at + gt + 1;
            }
            Some(at + gt + 1)
        } else {
            let Some(gt) = rest.find('>').map(|g| g + at) else { break };
            let body = &xml[at + 1..gt];
            let selfclosing = body.ends_with('/');
            let name_end = body.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(body.len());
            let attrs = &body[name_end..];
            let dtype = attrs.find("d:type=\"").and_then(|k| {
                let s = k + 8;
                attrs[s..].find('"').map(|e| attrs[s..s + e].to_string())
            });
            let leaf = if selfclosing {
                None
            } else {
                xml[gt + 1..].find('<').map(|l| gt + 1 + l).filter(|&lt| xml[lt..].starts_with("</")).map(|lt| (gt + 1, lt))
            };
            out.push(Elem {
                name: body[..name_end].to_string(),
                at,
                dtype,
                parents: stack.iter().map(|&s| out[s].name.clone()).collect(),
                leaf,
                end: gt + 1,
            });
            if !selfclosing {
                stack.push(out.len() - 1);
            }
            Some(gt + 1)
        };
        match next {
            Some(n) => pos = n,
            None => break,
        }
    }
    out
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

const NUM_TYPES: [&str; 9] = ["sFloat32", "sFloat64", "sInt16", "sInt32", "sInt64", "sUInt8", "sUInt16", "sUInt32", "sUInt64"];

fn leaf_text<'a>(xml: &'a str, e: &Elem) -> Option<&'a str> {
    e.leaf.map(|(a, b)| &xml[a..b])
}

fn in_scope(e: &Elem, scope: &str) -> bool {
    match scope {
        "" => true,
        "@top" => e.parents.last().is_some_and(|p| p.ends_with("ComponentBlueprint") || p.ends_with("SubSystemBlueprint")),
        s => e.parents.iter().any(|p| p == s),
    }
}

fn section(e: &Elem) -> String {
    let n = e.parents.len();
    e.parents[n.saturating_sub(2)..].join(">")
}

fn kind_of(e: &Elem, text: &str) -> RowKind {
    let t = text.trim();
    match e.dtype.as_deref() {
        Some("bool") if matches!(t, "0" | "1") => RowKind::Bool,
        Some(d) if NUM_TYPES.contains(&d) && t.replace(',', ".").parse::<f64>().is_ok() => RowKind::Num,
        _ if matches!(t, "eTrue" | "eFalse") => RowKind::Bool,
        _ => RowKind::Text,
    }
}

/// `true` if the text holds an engine simulation with steam parts (Injector, Boiler, cut-off curve ...).
pub fn looks_like_steam(xml: &str) -> bool {
    ["<Injector", "<Boiler", "<SafetyValve", "<TractiveEffortVsCutoff"].iter().any(|t| xml.contains(t))
}

/// `Some(true)` if the `EngineType` of an engine blueprint names steam.
pub fn engine_type_is_steam(xml: &str) -> Option<bool> {
    let e = scan(xml).into_iter().find(|e| e.name == "EngineType" && e.leaf.is_some())?;
    Some(leaf_text(xml, &e)?.to_ascii_lowercase().contains("steam"))
}

fn has_root(xml: &str, name: &str) -> bool {
    let open = format!("<{name}");
    xml.match_indices(&open).any(|(i, _)| matches!(xml.as_bytes().get(i + open.len()), Some(b'>' | b' ' | b'\r' | b'\n' | b'\t')))
}

/// Which table suits the text. `steam` overrides the automatic choice for simulation files
/// (automatic: steam tags present). `None` if it is neither blueprint kind.
pub fn detect(xml: &str, steam: Option<bool>) -> Option<DocKind> {
    if has_root(xml, "cEngineBlueprint") {
        Some(DocKind::Blueprint)
    } else if has_root(xml, "cEngineSimBlueprint") {
        Some(if steam.unwrap_or_else(|| looks_like_steam(xml)) { DocKind::SimSteam } else { DocKind::SimDiesel })
    } else {
        None
    }
}

type Group = (&'static str, &'static [&'static str]);

const BLUEPRINT: &[Group] = &[
    ("", &["Name", "English", "NumberingList", "FrontCouplingBlueprintID", "RearCouplingBlueprintID", "Mass", "EaseOfDerailment",
        "FrontPivotX", "FrontPivotY", "BackPivotX", "BackPivotY", "CollisionCentreX", "CollisionCentreY", "CollisionWidth",
        "CollisionHeight", "CollisionLength", "DragCoefficient", "RollingFrictionCoefficient", "DryFriction", "WetFriction",
        "SnowFriction", "SandFrictionMultiplier", "BogeyPivotX", "BogeyPivotY", "BogeyBlueprint", "StopgoRemapper",
        "IntermediateRemapper", "ExpertRemapper", "BogieAudioControlName", "CouplingAudioControlName", "EngineType", "EngineName",
        "DriverPresent", "HeadOutCameraBlueprint", "PrimaryNamedTextureSet", "SecondaryNamedTextureSet", "GeometryID",
        "CollisionGeometryID", "Pickable", "ShadowType", "HeatHaze", "TexText"]),
    ("ProjectedLightElement", &["TextureID", "FOV", "Type"]),
    ("", &["Instancable", "DetailLevelGenerationRange", "HighestLevel_1isHighest", "LowestLevel_10isLowest"]),
    ("AnimSet", &["AnimationID", "AnimationName", "AnimateInEditor"]),
    ("", &["EngineSimulationContainer", "InteriorGeometryID", "NumberOfCabs", "InteriorCamera", "CabOcclusion",
        "CarriageInteriorInterface", "ControlName", "DefaultValue", "MinimumValue", "MaximumValue", "ChildName"]),
    ("ScriptComponent", &["Name"]),
    ("CargoComponent", &["Capacity", "BulkFreightType", "AnimationID", "CargoBlueprintID"]),
];

const BRAKE: &[&str] = &["EquipmentType", "MaxForcePercentOfVehicleWeight", "CabControlName", "MaxQuickReleaseRate",
    "EmergencyApplicationRate", "MinimumReductionPressure", "FullServicePressureDrop", "MaxPressureDropInNormalApplication",
    "MinContinuousServiceReleaseRate", "MaxForce", "GraduatedRelease", "ProportionalBrake", "MaxReleaseRate", "MaxApplicationRate",
    "MaxCylinderPressure", "PressureForMaxForce", "MaxSystemPressure", "MinSystemPressure"];
const TRAIN_EXTRA: &[&str] = &["TriggerRate", "ReservoirPressure", "ReservoirCapacity", "ReservoirVolumeMultiplier", "ApplicationRate",
    "ChargeRate", "MaxChargingRate", "MaxReservoirPressure", "PressureUsedFromPipePerPoundGained", "PressureGainedFromOnePipePounds",
    "RetainerType", "TripleValve", "TripleValveRatio", "RetainerSlowReleaseRate"];

const SIM_DIESEL: &[Group] = &[
    ("", &["Name"]),
    ("LocoBrakeAssembly", BRAKE),
    ("TrainBrakeAssembly", BRAKE),
    ("TrainBrakeAssembly", TRAIN_EXTRA),
    ("@top", &["MaxPower", "MaxForce", "Has3rdRailPowerSupply", "MaxSpeed", "StartupTime", "ShutdownTime"]),
    ("", &["TractiveForceVSpeed", "TractiveEffortVThrottle", "TractiveEffortVsSpeed", "TractiveEffortVsThrottle",
        "AntiSlipBrakeCylinderPressure", "HasThyristorControl", "QuickPowerOffAtZeroThrottle", "SlowSpeedFittedPresent",
        "SlowSpeedFittedSpeedLimit", "CylinderPressureForBrakeToCutPower", "MaxContinuousForce", "HasLowPressureTest",
        "MinAirPressure", "CutOutPressure", "RestartPressure", "ReservoirVolume", "MainResMaxAirPressure"]),
    ("Compressor", &["Type", "PowerRating"]),
    ("DynamicBrakesSystem", &["DelayBeforeEngaging", "MaxEffectiveSpeed", "AutomaticCutInSpeed", "MinimumUsableSpeed", "MaxForce",
        "MaxResistorCurrent", "BrakeEffortVsSpeed", "DynamicBrakeEffortVsSpeed", "CausesAutoBailOff"]),
    ("", &["DieselUsedPerHourAtMaxPower", "DieselUsedPerHourAtIdle", "TimeToGetToMaxForce", "MaxCurrent", "OverloadCurrent",
        "TractiveEffortVFieldDivertProportion", "IdleRPM", "MaxRpm", "MaxRpmChangePerSecond", "MaxPowerAtRail", "ThrottleSettleTime",
        "AudioRpmAttackTime", "AudioRpmHoldTime", "AudioRpmReleaseTime", "Gear"]),
    ("EngineBraking", &["CoastingResistance", "ForceForEngineSlowing"]),
    ("", &["Automatic", "EngineBrakingForce", "ChangeUpPoint", "ChangeDownPoint", "ActivationSpeed"]),
    ("cScriptComponentBlueprint", &["Name"]),
];

const SIM_STEAM: &[Group] = &[
    ("", &["Name"]),
    ("LocoBrakeAssembly", BRAKE),
    ("TrainBrakeAssembly", BRAKE),
    ("@top", &["MaxPower", "MaxForce", "Has3rdRailPowerSupply", "MaxSpeed", "StartupTime", "ShutdownTime"]),
    ("Injector", &["Type", "MinBoilerPressure", "MinInjectorProportion", "MaxInjectorProportion", "Size", "FeedRateMultiplier",
        "PrimingFailureLevel", "SteamUsageMultiplier"]),
    ("", &["TenderRequired", "TractiveEffortVsCutoff", "TractiveEffortLinearVsSpeed", "CutoffSteamUsageScaler", "SpeedSteamUsageScaler",
        "TotalSteamUsageScaler", "BasicSteamUsage", "ConditionChangeVsTemp", "BurnRateVsSteamUsageRate", "MinTemp", "MaxTemp",
        "MaxFuelMass", "IdealFuelMass", "IdleFuelMass", "GrateLimit", "BasicCoalUsageRate", "ManuallyStoked", "MinStokingRate",
        "MaxStokingRate", "MinStokingRateSteamUsage", "MaxStokingRateSteamUsage", "MinOperatingPressureForStoker",
        "SmokePerPoundOfFuel", "MaxSmokeRate"]),
    ("Boiler", &["Volume", "MaxPressure", "ExhaustLimit", "BlastExponent", "MaxOutput", "DraftingEffect", "Effectiveness",
        "MaxWaterHeightMultiple", "MinPrimingLevel", "PrimingFactor", "PrimingReductionWithCylinderCocksOpen",
        "PrimingPowerLossProportion", "MaxWaterMass", "PrimingWaterUsageIncreaseProportion"]),
    ("Superheater", &["Responsiveness", "Length"]),
    ("", &["GaugeHeight"]),
    ("SafetyValve", &["PressureForOpen", "PressureForClose", "SteamUsage"]),
    ("", &["CylinderCocksPowerEfficiency", "AutomatedCylinderCocks", "NumCylinders", "NumStrokes", "Stroke", "Diameter", "Effectivity"]),
    ("Blower", &["EffectExponent", "EfficiencyExponent", "MaxSteamUsageRate", "ProportionOfBlastEffect"]),
    ("Regulator", &["Type", "SecondValveStartPos", "PilotValveFullOpening", "MainValveInitialOpening"]),
    ("Generator", &["Present", "MinWorkingPressure", "SteamUsageRate"]),
    ("CompressorEjector", &["HasLowPressureTest", "MinAirPressure", "CutOutPressure", "RestartPressure", "ReservoirVolume",
        "MainResMaxAirPressure"]),
    ("SmallEjector", &["Present", "VacuumCreationRate", "MinBoilerPressureForMaxVacuum", "BoilerPressureForZeroVacuum", "SteamUsageRate"]),
    ("LargeEjector", &["Present", "VacuumCreationRate", "MinBoilerPressureForMaxVacuum", "BoilerPressureForZeroVacuum", "SteamUsageRate"]),
    ("VacuumPump", &["Present", "SpeedOfMaxEffect", "Power", "CompressorSteamUsageRate"]),
    ("SteamHeating", &["Present", "MaxPressure", "MaxSupplyRate", "FuelBurnRate"]),
    ("cScriptComponentBlueprint", &["Name"]),
];

/// The fixed tag list of a table: (scope, tags) groups in display order.
pub fn tag_list(doc: DocKind) -> &'static [Group] {
    match doc {
        DocKind::Blueprint => BLUEPRINT,
        DocKind::SimDiesel => SIM_DIESEL,
        DocKind::SimSteam => SIM_STEAM,
    }
}

/// Number of tags on the fixed list of a table.
pub fn listed_count(doc: DocKind) -> usize {
    tag_list(doc).iter().map(|(_, t)| t.len()).sum()
}

fn find_row(xml: &str, elems: &[Elem], used: &mut [bool], scope: &str, tag: &str) -> Option<PhysRow> {
    for (i, e) in elems.iter().enumerate() {
        if used[i] || e.name != tag || !in_scope(e, scope) {
            continue;
        }
        if let Some(raw) = leaf_text(xml, e) {
            used[i] = true;
            let value = unescape(raw);
            return Some(PhysRow { label: tag.into(), kind: kind_of(e, raw), value, key: section(e), at: Some(e.at), found: true, listed: true });
        }
        // Container: a CsvFile child makes a curve row, a BlueprintID child a reference row.
        let inner = || elems[i + 1..].iter().take_while(|c| c.at < e.end);
        let child = |n: &str| inner().find(|c| c.name == n && c.leaf.is_some());
        if let Some(c) = child("CsvFile") {
            used[i] = true;
            return Some(PhysRow {
                label: tag.into(), kind: RowKind::Csv, value: unescape(leaf_text(xml, c).unwrap_or("")), key: section(e),
                at: Some(c.at), found: true, listed: true,
            });
        }
        if let Some(b) = child("BlueprintID") {
            used[i] = true;
            let get = |n: &str| child(n).and_then(|c| leaf_text(xml, c)).map(unescape).unwrap_or_default();
            let (pv, pd, id) = (get("Provider"), get("Product"), unescape(leaf_text(xml, b).unwrap_or("")));
            let value = if pv.is_empty() && pd.is_empty() && id.is_empty() { String::new() } else { format!("{pv}\\{pd}\\{id}") };
            return Some(PhysRow { label: tag.into(), kind: RowKind::Ref, value, key: section(e), at: None, found: true, listed: true });
        }
    }
    None
}

/// Builds the table: listed tags in list order (missing ones with `found == false`), then every unlisted
/// numeric or `d:type="bool"` leaf (matrix elements `e` excluded). Offsets refer to `xml`; rebuild after every edit.
pub fn build_rows(xml: &str, doc: DocKind) -> Vec<PhysRow> {
    let elems = scan(xml);
    let mut used = vec![false; elems.len()];
    let mut rows = Vec::new();
    for (scope, tags) in tag_list(doc) {
        for tag in *tags {
            rows.push(find_row(xml, &elems, &mut used, scope, tag).unwrap_or_else(|| PhysRow {
                label: (*tag).into(), kind: RowKind::Text, value: String::new(), key: String::new(), at: None, found: false, listed: true,
            }));
        }
    }
    for (i, e) in elems.iter().enumerate() {
        if used[i] || e.name == "e" {
            continue;
        }
        if let Some(raw) = leaf_text(xml, e) {
            let kind = kind_of(e, raw);
            if kind == RowKind::Num || (kind == RowKind::Bool && e.dtype.as_deref() == Some("bool")) {
                rows.push(PhysRow { label: e.name.clone(), kind, value: raw.trim().into(), key: section(e), at: Some(e.at), found: true, listed: false });
            }
        }
    }
    rows
}

/// Parses a user entry as a bool (`0/1`, `true/false`, `eTrue/eFalse`, `yes/no`).
pub fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "etrue" | "yes" | "ja" => Some(true),
        "0" | "false" | "efalse" | "no" | "nein" => Some(false),
        _ => None,
    }
}

fn replace_text(xml: &str, at: usize, new: &str) -> Option<String> {
    let gt = xml.get(at..)?.find('>')? + at;
    let end = xml[gt + 1..].find('<')? + gt + 1;
    Some(format!("{}{}{}", &xml[..gt + 1], new, &xml[end..]))
}

/// Sets the value of `row` in `xml` and returns the new text. Offsets of all rows are stale afterwards:
/// call [`build_rows`] again. Errors are user-readable messages.
pub fn set_value(xml: &str, row: &PhysRow, value: &str) -> Result<String, String> {
    if !row.found {
        return Err(format!("{} was not found", row.label));
    }
    let at = row.at.filter(|_| row.kind != RowKind::Ref).ok_or_else(|| format!("{} ist schreibgeschützt", row.label))?;
    if !xml.get(at..).is_some_and(|s| s.starts_with('<')) {
        return Err(format!("{}: Text hat sich geändert, Tabelle neu aufbauen", row.label));
    }
    let gt = xml[at..].find('>').map(|g| g + at).ok_or("Tag unvollständig")?;
    let head = &xml[at..gt];
    match row.kind {
        RowKind::Num => {
            let n: f64 = value.trim().replace(',', ".").parse().map_err(|_| format!("{}: keine Zahl", row.label))?;
            if head.contains("d:type=\"sInt") || head.contains("d:type=\"sUInt") {
                if n.fract() != 0.0 || (head.contains("d:type=\"sUInt") && n < 0.0) {
                    return Err(format!("{}: ganze Zahl erwartet", row.label));
                }
            }
            set_numeric_at(xml, at, value).ok_or_else(|| format!("{}: Wert nicht übernommen", row.label))
        }
        RowKind::Bool => {
            let b = parse_bool(value).ok_or_else(|| format!("{}: 0/1 oder eTrue/eFalse erwartet", row.label))?;
            let text = if head.contains("d:type=\"bool\"") { if b { "1" } else { "0" } } else if b { "eTrue" } else { "eFalse" };
            replace_text(xml, at, text).ok_or_else(|| format!("{}: Wert nicht übernommen", row.label))
        }
        RowKind::Text | RowKind::Csv => replace_text(xml, at, &escape(value)).ok_or_else(|| format!("{}: Wert nicht übernommen", row.label)),
        RowKind::Ref => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIESEL: &str = r#"<?xml version="1.0"?>
<cBlueprintLoader xmlns:d="x"><Blueprint><cEngineSimBlueprint>
<Name d:type="cDeltaString">Diesel &amp; Co</Name>
<EngineSimComponent><cEngineSimComponentBlueprint>
<Name d:type="cDeltaString">Sub</Name>
<LocoBrakeAssembly/>
<TrainBrakeAssembly><EquipmentType d:type="cDeltaString">eAir</EquipmentType><MaxForce d:type="sFloat32" d:alt_encoding="0000000000005940" d:precision="string">100</MaxForce></TrainBrakeAssembly>
<MaxPower d:type="sFloat32" d:alt_encoding="0000000000F4A440" d:precision="string">2682</MaxPower>
<MaxForce d:type="sFloat32" d:alt_encoding="0000000000002640" d:precision="string">11</MaxForce>
<Has3rdRailPowerSupply d:type="cDeltaString">eFalse</Has3rdRailPowerSupply>
<TractiveForceVSpeed><cCSVContainer><CsvFile d:type="cDeltaString">A\B\Curve</CsvFile></cCSVContainer></TractiveForceVSpeed>
<Extra d:type="sFloat32" d:alt_encoding="0000000000000000" d:precision="string">0</Extra>
<Flag d:type="bool">0</Flag>
<Count d:type="sInt32">3</Count>
</cEngineSimComponentBlueprint></EngineSimComponent>
<cScriptComponentBlueprint><Name d:type="cDeltaString">Script</Name></cScriptComponentBlueprint>
</cEngineSimBlueprint></Blueprint></cBlueprintLoader>"#;

    const STEAM: &str = r#"<cBlueprintLoader><Blueprint><cEngineSimBlueprint><Name d:type="cDeltaString">S</Name>
<EngineSimComponent><cEngineSimComponentBlueprint>
<MaxPower d:type="sFloat32">5</MaxPower>
<Injector><Type d:type="cDeltaString">eLive</Type><Size d:type="sFloat32">2</Size></Injector>
<Boiler><MaxPressure d:type="sFloat32">200</MaxPressure><Volume d:type="sFloat32">9</Volume></Boiler>
<SafetyValve><PressureForOpen d:type="sFloat32">190</PressureForOpen></SafetyValve>
<TractiveEffortVsCutoff><cCSVContainer><CsvFile d:type="cDeltaString">X\Cut</CsvFile></cCSVContainer></TractiveEffortVsCutoff>
</cEngineSimComponentBlueprint></EngineSimComponent></cEngineSimBlueprint></Blueprint></cBlueprintLoader>"#;

    const BP: &str = r#"<cBlueprintLoader><Blueprint><cEngineBlueprint><Name d:type="cDeltaString">Loco</Name>
<RailVehicleComponent><cEngineComponentBlueprint>
<Mass d:type="sFloat32" d:alt_encoding="0000000000004440" d:precision="string">40</Mass>
<EngineType d:type="cDeltaString">Steam</EngineType>
<Instancable d:type="bool">0</Instancable>
<FrontCouplingBlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID>
<Provider d:type="cDeltaString">P</Provider><Product d:type="cDeltaString">Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID>
<BlueprintID d:type="cDeltaString">R\x.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></FrontCouplingBlueprintID>
<m><e d:type="sFloat32">1</e></m>
</cEngineComponentBlueprint></RailVehicleComponent></cEngineBlueprint></Blueprint></cBlueprintLoader>"#;

    fn row<'a>(rows: &'a [PhysRow], label: &str) -> &'a PhysRow {
        rows.iter().find(|r| r.label == label && r.found).unwrap_or_else(|| panic!("row {label}"))
    }

    #[test]
    fn kind_detection() {
        assert_eq!(detect(DIESEL, None), Some(DocKind::SimDiesel));
        assert_eq!(detect(STEAM, None), Some(DocKind::SimSteam));
        assert_eq!(detect(STEAM, Some(false)), Some(DocKind::SimDiesel));
        assert_eq!(detect(DIESEL, Some(true)), Some(DocKind::SimSteam));
        assert_eq!(detect(BP, None), Some(DocKind::Blueprint));
        assert_eq!(detect("<a/>", None), None);
        assert_eq!(engine_type_is_steam(BP), Some(true));
    }

    #[test]
    fn diesel_rows_and_scopes() {
        let rows = build_rows(DIESEL, DocKind::SimDiesel);
        assert_eq!(row(&rows, "Name").value, "Diesel & Co");
        assert_eq!(row(&rows, "MaxPower").value, "2682");
        // Both MaxForce leaves are listed: first the brake one, later the traction one.
        let forces: Vec<_> = rows.iter().filter(|r| r.label == "MaxForce" && r.found).map(|r| r.value.as_str()).collect();
        assert_eq!(forces, ["100", "11"]);
        assert_eq!(row(&rows, "Has3rdRailPowerSupply").kind, RowKind::Bool);
        let c = row(&rows, "TractiveForceVSpeed");
        assert_eq!((c.kind, c.value.as_str()), (RowKind::Csv, "A\\B\\Curve"));
        assert_eq!(row(&rows, "Name").key, "Blueprint>cEngineSimBlueprint");
        assert!(!rows.iter().find(|r| r.label == "Boiler" || r.label == "Injector").is_some());
        // Unlisted numerics appended (after the listed ones), not the missing/listed ones.
        let extra: Vec<_> = rows.iter().filter(|r| !r.listed).map(|r| r.label.as_str()).collect();
        assert_eq!(extra, ["Extra", "Flag", "Count"]);
        assert_eq!(rows.iter().filter(|r| r.listed).count(), listed_count(DocKind::SimDiesel));
        assert!(rows.iter().any(|r| r.label == "StartupTime" && !r.found));
        // Script component name.
        let names: Vec<_> = rows.iter().filter(|r| r.label == "Name" && r.found).map(|r| r.value.as_str()).collect();
        assert_eq!(names, ["Diesel & Co", "Script"]);
    }

    #[test]
    fn steam_rows() {
        let rows = build_rows(STEAM, DocKind::SimSteam);
        assert_eq!(row(&rows, "Size").value, "2");
        assert_eq!(row(&rows, "PressureForOpen").value, "190");
        assert_eq!(row(&rows, "Volume").value, "9");
        assert_eq!(row(&rows, "TractiveEffortVsCutoff").kind, RowKind::Csv);
        let types: Vec<_> = rows.iter().filter(|r| r.label == "Type" && r.found).collect();
        assert_eq!(types.len(), 1);
        assert_eq!(types[0].key, "cEngineSimComponentBlueprint>Injector");
    }

    #[test]
    fn blueprint_ref_and_matrix() {
        let rows = build_rows(BP, DocKind::Blueprint);
        let r = row(&rows, "FrontCouplingBlueprintID");
        assert_eq!((r.kind, r.value.as_str(), r.editable()), (RowKind::Ref, "P\\Q\\R\\x.xml", false));
        assert!(set_value(BP, r, "x").is_err());
        assert_eq!(row(&rows, "Instancable").kind, RowKind::Bool);
        assert!(rows.iter().all(|r| r.label != "e"));
        assert!(!rows.iter().find(|r| r.label == "Capacity").unwrap().found);
    }

    #[test]
    fn edit_round_trip_and_alt_encoding() {
        let rows = build_rows(DIESEL, DocKind::SimDiesel);
        let t = set_value(DIESEL, row(&rows, "MaxPower"), "100").unwrap();
        assert!(t.contains("d:alt_encoding=\"0000000000005940\" d:precision=\"string\">100</MaxPower>"));
        let back = build_rows(&t, DocKind::SimDiesel);
        assert_eq!(row(&back, "MaxPower").value, "100");
        // Restoring the old value restores the exact text.
        assert_eq!(set_value(&t, row(&back, "MaxPower"), "2682").unwrap(), DIESEL);
        assert!(set_value(DIESEL, row(&rows, "MaxPower"), "abc").is_err());
        assert!(set_value(DIESEL, rows.iter().find(|r| !r.found).unwrap(), "1").is_err());
        // Integer type rejects fractions.
        assert!(set_value(DIESEL, row(&rows, "Count"), "2.5").is_err());
        assert!(set_value(DIESEL, row(&rows, "Count"), "4").unwrap().contains(">4</Count>"));
        // Bool in both styles.
        assert!(set_value(DIESEL, row(&rows, "Has3rdRailPowerSupply"), "true").unwrap().contains(">eTrue</Has3rd"));
        assert!(set_value(DIESEL, row(&rows, "Flag"), "1").unwrap().contains(">1</Flag>"));
        assert!(set_value(DIESEL, row(&rows, "Flag"), "maybe").is_err());
    }

    #[test]
    fn text_escaping() {
        let rows = build_rows(DIESEL, DocKind::SimDiesel);
        let t = set_value(DIESEL, row(&rows, "Name"), "A <b> & \"c\"").unwrap();
        assert!(t.contains(">A &lt;b&gt; &amp; \"c\"</Name>"));
        assert_eq!(row(&build_rows(&t, DocKind::SimDiesel), "Name").value, "A <b> & \"c\"");
        let c = set_value(DIESEL, row(&rows, "TractiveForceVSpeed"), "X\\Y").unwrap();
        assert!(c.contains(">X\\Y</CsvFile>"));
    }

    #[test]
    fn offsets_after_several_edits() {
        let mut t = DIESEL.to_string();
        for (label, v) in [("Name", "A much longer name than before"), ("MaxPower", "7"), ("Has3rdRailPowerSupply", "1"), ("Extra", "12345.5"), ("Count", "10")] {
            let rows = build_rows(&t, DocKind::SimDiesel);
            t = set_value(&t, row(&rows, label), v).unwrap();
        }
        let rows = build_rows(&t, DocKind::SimDiesel);
        let get = |l: &str| row(&rows, l).value.clone();
        assert_eq!((get("Name").as_str(), get("MaxPower").as_str(), get("Has3rdRailPowerSupply").as_str()), ("A much longer name than before", "7", "eTrue"));
        assert_eq!((get("Extra").as_str(), get("Count").as_str()), ("12345.5", "10"));
        assert_eq!(row(&rows, "MaxForce").value, "100");
    }

    /// Manual check against real converted files: `PHYS_XML=<file> cargo test -p ts-core --lib real_file -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_file() {
        let Ok(p) = std::env::var("PHYS_XML") else { return };
        let xml = String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned();
        let doc = detect(&xml, None).unwrap();
        let rows = build_rows(&xml, doc);
        let found = rows.iter().filter(|r| r.listed && r.found).count();
        println!("{doc:?}: listed {} found {found} extra {}", listed_count(doc), rows.iter().filter(|r| !r.listed).count());
        for r in rows.iter().filter(|r| r.listed) {
            println!("{} {:?} {} | {} | {}", if r.found { "+" } else { "-" }, r.kind, r.label, r.value, r.key);
        }
    }
}
