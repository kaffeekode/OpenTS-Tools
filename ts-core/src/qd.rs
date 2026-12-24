//! Quick-Drive (QD) consists and fragments: build, check, edit, add routes
//! (build QD consists or fragments, check or edit existing ones, add routes in batch).
//!
//! # Behaviour implemented
//! * Build: the file is assembled from built-in text skeletons (consist: five parts; fragment: fragment header + middle part +
//!   fragment tail) by replacing the placeholders `aaaaaa`..`hhhhhh` and `nnnnnn` (d:id). The result is written as XML to
//!   `Tempfiles`, converted with serz to `.bin` and copied to the PreLoad folder. Fields: consist name (= file name, must be
//!   unique), locomotive name, display name, engine type (Diesel/Electric/Steam), drivable, pantograph, 3rd rail shoe, 4th rail,
//!   era start/end, consist type. Fragment names must contain "Frag" (e.g. "Scotsman Fragment").
//! * Check/Edit: "Drivable Consist must be either eTrue or eFalse"; saving after changing the display name needs a new unique
//!   name; `.bin.bak` is written.
//! * "Add selected routes to all selected QD Consists": per selected route one `cConsistValidRoute` with the route GUID read
//!   from `RouteProperties.xml` is inserted into `ValidBuildAndDriveRoutes`.
//!
//! # Assumptions
//! Behaviour not verified against a real RailWorks run. The XML skeleton structure is verified against real converted
//! QD files of an installed RailWorks (a consist, a fragment and a consist with several valid routes).
//! d:id values are a running counter (the game does not care); duplicate route GUIDs are skipped; the validity
//! rules in [`check_qd`] are derived from the real files, not from a full specification. "Batch Edit QD Scenarios" is
//! implemented as the batch "add routes to selected QD consists" -- an assumption.

use std::fs;
use std::path::{Path, PathBuf};

use crate::consists::{element_range, parse_consist, to_serz_text, ConsistKind, Vehicle};
use crate::error::{Error, Result};

const QD1: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<cBlueprintLoader xmlns:d=\"http://www.kuju.com/TnT/2003/Delta\" d:version=\"1.0\">\n\t<Blueprint>\n\t\t<cConsistBlueprint>\n\t\t\t<ConsistEntry>\n";
const QDF1_HEAD: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<cBlueprintLoader xmlns:d=\"http://www.kuju.com/TnT/2003/Delta\" d:version=\"1.0\">\n\t<Blueprint>\n\t\t<cConsistFragmentBlueprint>\n\t\t\t<Name d:type=\"cDeltaString\">";
const QDF3: &str = "\t\t\t</ConsistEntry>\n\t\t</cConsistFragmentBlueprint>\n\t</Blueprint>\n</cBlueprintLoader>\n";

/// One `cConsistEntry` (template QD2).
fn entry_xml(id: usize, v: &Vehicle) -> String {
    let b = &v.blueprint;
    format!(
        "\t\t\t\t<cConsistEntry d:id=\"{id}\">\n\t\t\t\t\t<BlueprintName>\n\t\t\t\t\t\t<iBlueprintLibrary-cAbsoluteBlueprintID>\n\t\t\t\t\t\t\t<BlueprintSetID>\n\t\t\t\t\t\t\t\t<iBlueprintLibrary-cBlueprintSetID>\n\t\t\t\t\t\t\t\t\t<Provider d:type=\"cDeltaString\">{}</Provider>\n\t\t\t\t\t\t\t\t\t<Product d:type=\"cDeltaString\">{}</Product>\n\t\t\t\t\t\t\t\t</iBlueprintLibrary-cBlueprintSetID>\n\t\t\t\t\t\t\t</BlueprintSetID>\n\t\t\t\t\t\t\t<BlueprintID d:type=\"cDeltaString\">{}</BlueprintID>\n\t\t\t\t\t\t</iBlueprintLibrary-cAbsoluteBlueprintID>\n\t\t\t\t\t</BlueprintName>\n\t\t\t\t\t<Flipped d:type=\"cDeltaString\">{}</Flipped>\n\t\t\t\t</cConsistEntry>\n",
        to_serz_text(&b.provider),
        to_serz_text(&b.product),
        to_serz_text(&b.id),
        if v.flipped { "eTrue" } else { "eFalse" }
    )
}

fn route_xml(id: usize, guid: &str) -> String {
    format!(
        "\t\t\t\t<cConsistValidRoute d:id=\"{id}\">\n\t\t\t\t\t<RouteGUID d:type=\"cDeltaString\">{}</RouteGUID>\n\t\t\t\t</cConsistValidRoute>\n",
        to_serz_text(guid)
    )
}

fn loc_string(tag: &str, english: &str) -> String {
    let langs = ["French", "Italian", "German", "Spanish", "Dutch", "Polish", "Russian"];
    let mut s = format!("\t\t\t<{tag}>\n\t\t\t\t<Localisation-cUserLocalisedString>\n\t\t\t\t\t<English d:type=\"cDeltaString\">{}</English>\n", to_serz_text(english));
    for l in langs {
        s.push_str(&format!("\t\t\t\t\t<{l} d:type=\"cDeltaString\"></{l}>\n"));
    }
    s.push_str("\t\t\t\t\t<Other/>\n\t\t\t\t\t<Key d:type=\"cDeltaString\"></Key>\n\t\t\t\t</Localisation-cUserLocalisedString>\n");
    s.push_str(&format!("\t\t\t</{tag}>\n"));
    s
}

fn tf(b: bool) -> &'static str {
    if b {
        "eTrue"
    } else {
        "eFalse"
    }
}

/// Engine types offered by the dialog ("Diesel, Electric or Steam").
pub const ENGINE_TYPES: [&str; 3] = ["Diesel", "Electric", "Steam"];

/// Consist types seen in real files (game enum `eConsistType...`); a list is offered, whose
/// exact content was not read -- these are the values found in installed files.
pub const CONSIST_TYPES: [&str; 8] = [
    "eConsistTypePassengerRegional",
    "eConsistTypePassengerLongDistance",
    "eConsistTypePassengerCommuter",
    "eConsistTypeFreight",
    "eConsistTypeMixed",
    "eConsistTypeLightEngine",
    "eConsistTypeMaintenance",
    "eConsistTypeOther",
];

/// Everything the "Set up new QD consist" form collects.
#[derive(Debug, Clone)]
pub struct QdSpec {
    /// File name without `.bin` (must be unique in the PreLoad folder).
    pub file_name: String,
    pub loco_name: String,
    pub display_name: String,
    pub engine_type: String,
    pub era_start: u32,
    pub era_end: u32,
    pub drivable: bool,
    pub consist_type: String,
    pub pantograph: bool,
    pub third_rail: bool,
    pub fourth_rail: bool,
    pub vehicles: Vec<Vehicle>,
    /// Route GUIDs (`DevString`) for `ValidBuildAndDriveRoutes`.
    pub routes: Vec<String>,
}

impl Default for QdSpec {
    fn default() -> Self {
        QdSpec {
            file_name: String::new(),
            loco_name: String::new(),
            display_name: String::new(),
            engine_type: "Diesel".into(),
            era_start: 1830,
            era_end: 2050,
            drivable: true,
            consist_type: CONSIST_TYPES[0].into(),
            pantograph: false,
            third_rail: false,
            fourth_rail: false,
            vehicles: Vec::new(),
            routes: Vec::new(),
        }
    }
}

/// Problems that block building (empty = fine). Wording follows the game's QD wording.
pub fn validate_spec(s: &QdSpec) -> Vec<String> {
    let mut p = Vec::new();
    if s.file_name.trim().is_empty() || s.file_name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        p.push("Consist name is empty or contains invalid file name characters".into());
    }
    if s.vehicles.is_empty() {
        p.push("The consist has no rolling stock".into());
    }
    if s.loco_name.trim().is_empty() {
        p.push("Locomotive name is empty".into());
    }
    if s.display_name.trim().is_empty() {
        p.push("Display name is empty".into());
    }
    if !ENGINE_TYPES.contains(&s.engine_type.as_str()) {
        p.push("Locomotive type must be Diesel, Electric or Steam".into());
    }
    if s.era_start > s.era_end {
        p.push("Era start year is after the end year".into());
    }
    p
}

/// Builds the XML of a new QD consist (templates QD1 + QD2 per vehicle + QD3 + QD4 per route + QD5).
pub fn build_consist_xml(s: &QdSpec) -> String {
    let mut x = String::from(QD1);
    let mut id = 10_000usize;
    for v in &s.vehicles {
        x.push_str(&entry_xml(id, v));
        id += 7;
    }
    x.push_str("\t\t\t</ConsistEntry>\n");
    x.push_str(&loc_string("LocoName", &s.loco_name));
    x.push_str(&loc_string("DisplayName", &s.display_name));
    x.push_str(&format!(
        "\t\t\t<EngineType d:type=\"cDeltaString\">{}</EngineType>\n\t\t\t<EraStartYear d:type=\"sUInt32\">{}</EraStartYear>\n\t\t\t<EraEndYear d:type=\"sUInt32\">{}</EraEndYear>\n\t\t\t<DrivingEngineIndex d:type=\"sUInt32\">0</DrivingEngineIndex>\n",
        to_serz_text(&s.engine_type),
        s.era_start,
        s.era_end
    ));
    if s.routes.is_empty() {
        x.push_str("\t\t\t<ValidBuildAndDriveRoutes/>\n");
    } else {
        x.push_str("\t\t\t<ValidBuildAndDriveRoutes>\n");
        for (i, g) in s.routes.iter().enumerate() {
            x.push_str(&route_xml(20_000 + i * 2, g));
        }
        x.push_str("\t\t\t</ValidBuildAndDriveRoutes>\n");
    }
    x.push_str(&format!(
        "\t\t\t<DrivableConsist d:type=\"cDeltaString\">{}</DrivableConsist>\n\t\t\t<ConsistType d:type=\"cDeltaString\">{}</ConsistType>\n\t\t\t<HasPantograph d:type=\"cDeltaString\">{}</HasPantograph>\n\t\t\t<Has3rdRailShoe d:type=\"cDeltaString\">{}</Has3rdRailShoe>\n\t\t\t<Requires4thRail d:type=\"cDeltaString\">{}</Requires4thRail>\n\t\t</cConsistBlueprint>\n\t</Blueprint>\n</cBlueprintLoader>\n",
        tf(s.drivable),
        to_serz_text(&s.consist_type),
        tf(s.pantograph),
        tf(s.third_rail),
        tf(s.fourth_rail)
    ));
    x
}

/// A fragment name must contain the word "Fragment" (menu texts); only "Frag" is tested.
pub fn fragment_name_ok(name: &str) -> bool {
    !name.trim().is_empty() && name.to_lowercase().contains("frag")
}

/// Builds the XML of a new QD fragment (QDF1 + QD2 per vehicle + QDF3).
pub fn build_fragment_xml(name: &str, vehicles: &[Vehicle]) -> String {
    let mut x = String::from(QDF1_HEAD);
    x.push_str(&to_serz_text(name));
    x.push_str("</Name>\n\t\t\t<ConsistEntry>\n");
    for (i, v) in vehicles.iter().enumerate() {
        x.push_str(&entry_xml(10_000 + i * 7, v));
    }
    x.push_str(QDF3);
    x
}

fn bad(msg: impl Into<String>) -> Error {
    Error::Io(std::io::Error::other(msg.into()))
}

/// Builds a QD consist and writes `<preload>\<file_name>.bin`. Fails when the file already exists
/// ("must be unique") or the specification is invalid. Returns the written path.
pub fn build_consist_file(preload: &Path, serz: &Path, work: &Path, s: &QdSpec) -> Result<PathBuf> {
    let problems = validate_spec(s);
    if !problems.is_empty() {
        return Err(bad(problems.join("; ")));
    }
    write_new(preload, &s.file_name, &build_consist_xml(s), serz, work)
}

/// Builds a QD fragment and writes `<preload>\<name>.bin`.
pub fn build_fragment_file(preload: &Path, serz: &Path, work: &Path, name: &str, vehicles: &[Vehicle]) -> Result<PathBuf> {
    if !fragment_name_ok(name) {
        return Err(bad("Fragment names must include the word 'Fragment'"));
    }
    if vehicles.is_empty() {
        return Err(bad("The fragment has no rolling stock"));
    }
    write_new(preload, name, &build_fragment_xml(name, vehicles), serz, work)
}

fn write_new(preload: &Path, name: &str, xml: &str, serz: &Path, work: &Path) -> Result<PathBuf> {
    if name.trim().is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        return Err(bad("invalid file name"));
    }
    let target = preload.join(format!("{}.bin", name.trim()));
    if target.exists() {
        return Err(bad(format!("{} exists already (name must be unique)", target.display())));
    }
    fs::create_dir_all(preload)?;
    crate::editor::save_document(&target, xml, serz, work)?;
    Ok(target)
}

/// Check of an existing QD consist/fragment (converted XML). Empty = no findings.
pub fn check_qd(xml: &str) -> Vec<String> {
    let mut p = Vec::new();
    let Some(c) = parse_consist(xml) else {
        return vec!["Not a QD consist or fragment (no cConsistBlueprint / cConsistFragmentBlueprint)".into()];
    };
    if c.vehicles.is_empty() {
        p.push("No rolling stock".into());
    }
    match c.kind {
        // The 'Fragment' naming rule applies only when building (installed fragments such as "REX" break it).
        ConsistKind::Fragment => {}
        ConsistKind::Consist => {
            for tag in ["DrivableConsist", "HasPantograph", "Has3rdRailShoe", "Requires4thRail"] {
                match tag_text(xml, tag).as_deref() {
                    Some("eTrue" | "eFalse") => {}
                    _ => p.push(format!("{tag} must be either eTrue or eFalse, please correct it")),
                }
            }
            if !ENGINE_TYPES.contains(&c.engine_type.as_str()) {
                p.push(format!("EngineType '{}' is not Diesel, Electric or Steam", c.engine_type));
            }
            if c.loco_name.is_empty() {
                p.push("LocoName (English) is empty".into());
            }
            if c.name.is_empty() {
                p.push("DisplayName (English) is empty".into());
            }
            if let (Some(a), Some(b)) = (tag_text(xml, "EraStartYear"), tag_text(xml, "EraEndYear")) {
                if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    if a > b {
                        p.push("Era start year is after the end year".into());
                    }
                }
            }
        }
    }
    p
}

fn tag_text(xml: &str, tag: &str) -> Option<String> {
    let (s, e, _) = element_range(xml, tag, 0)?;
    Some(xml[s..e].trim().to_string())
}

fn set_tag(xml: &mut String, tag: &str, value: &str) -> bool {
    let Some((s, e, _)) = element_range(xml, tag, 0) else { return false };
    xml.replace_range(s..e, &to_serz_text(value));
    true
}

/// Header fields of an existing QD consist that the editor may change.
#[derive(Debug, Clone, Default)]
pub struct QdEdit {
    pub loco_name: Option<String>,
    pub display_name: Option<String>,
    pub engine_type: Option<String>,
    pub era_start: Option<u32>,
    pub era_end: Option<u32>,
    pub drivable: Option<bool>,
    pub consist_type: Option<String>,
    pub pantograph: Option<bool>,
    pub third_rail: Option<bool>,
    pub fourth_rail: Option<bool>,
    /// Which consist entry is the driven locomotive (`DrivingEngineIndex`, counted from 0).
    pub driving_engine_index: Option<u32>,
}

/// Sets the English text of a localised string (`LocoName`/`DisplayName`) and keeps the other
/// languages as they are. Returns false when the tag is missing.
fn set_english(xml: &mut String, tag: &str, value: &str) -> bool {
    let Some((s, e, _)) = element_range(xml, tag, 0) else { return false };
    let mut block = xml[s..e].to_string();
    if !set_tag(&mut block, "English", value) {
        return false;
    }
    xml.replace_range(s..e, &block);
    true
}

/// Applies header edits to a consist XML. `None` when the file is not a consist or a tag is missing.
pub fn edit_qd_xml(xml: &str, e: &QdEdit) -> Option<String> {
    element_range(xml, "cConsistBlueprint", 0)?;
    let mut out = xml.to_string();
    let mut ok = true;
    if let Some(v) = &e.loco_name {
        ok &= set_english(&mut out, "LocoName", v);
    }
    if let Some(v) = &e.display_name {
        ok &= set_english(&mut out, "DisplayName", v);
    }
    if let Some(v) = &e.engine_type {
        ok &= set_tag(&mut out, "EngineType", v);
    }
    if let Some(v) = e.era_start {
        ok &= set_tag(&mut out, "EraStartYear", &v.to_string());
    }
    if let Some(v) = e.era_end {
        ok &= set_tag(&mut out, "EraEndYear", &v.to_string());
    }
    if let Some(v) = e.drivable {
        ok &= set_tag(&mut out, "DrivableConsist", tf(v));
    }
    if let Some(v) = &e.consist_type {
        ok &= set_tag(&mut out, "ConsistType", v);
    }
    if let Some(v) = e.pantograph {
        ok &= set_tag(&mut out, "HasPantograph", tf(v));
    }
    if let Some(v) = e.third_rail {
        ok &= set_tag(&mut out, "Has3rdRailShoe", tf(v));
    }
    if let Some(v) = e.fourth_rail {
        ok &= set_tag(&mut out, "Requires4thRail", tf(v));
    }
    if let Some(v) = e.driving_engine_index {
        ok &= set_tag(&mut out, "DrivingEngineIndex", &v.to_string());
    }
    ok.then_some(out)
}

/// `DrivingEngineIndex` of a consist.
pub fn driving_engine_index(xml: &str) -> Option<u32> {
    tag_text(xml, "DrivingEngineIndex")?.parse().ok()
}

/// Removes the routes with the given GUIDs (case-insensitive) from `ValidBuildAndDriveRoutes`. Returns the new XML and
/// the number removed; `None` for a fragment or a file that is not a consist. An emptied list is written as
/// `<ValidBuildAndDriveRoutes/>`.
pub fn remove_routes_xml(xml: &str, guids: &[String]) -> Option<(String, usize)> {
    element_range(xml, "cConsistBlueprint", 0)?;
    let (s, e, _) = element_range(xml, "ValidBuildAndDriveRoutes", 0)?;
    if s == e {
        return Some((xml.to_string(), 0));
    }
    let body = &xml[s..e];
    let want: Vec<String> = guids.iter().map(|g| g.trim().to_lowercase()).collect();
    let (mut kept, mut removed, mut pos, mut any_left) = (String::new(), 0, 0, false);
    while let Some((_, _, after)) = element_range(body, "cConsistValidRoute", pos) {
        let open = body[pos..after].rfind("<cConsistValidRoute").map_or(pos, |i| pos + i);
        let item = &body[open..after];
        let (a, b, _) = element_range(item, "RouteGUID", 0)?;
        if want.contains(&item[a..b].trim().to_lowercase()) {
            removed += 1;
            kept.push_str(body[pos..open].trim_end_matches([' ', '\t']));
        } else {
            kept.push_str(&body[pos..after]);
            any_left = true;
        }
        pos = after;
    }
    if removed == 0 {
        return Some((xml.to_string(), 0));
    }
    kept.push_str(&body[pos..]);
    let mut out = xml.to_string();
    if any_left {
        out.replace_range(s..e, &kept);
    } else {
        // `<ValidBuildAndDriveRoutes>…</ValidBuildAndDriveRoutes>` becomes the empty element
        let open = out[..s].rfind("<ValidBuildAndDriveRoutes")?;
        let end = e + "</ValidBuildAndDriveRoutes>".len();
        out.replace_range(open..end, "<ValidBuildAndDriveRoutes/>");
    }
    Some((out, removed))
}

/// The route GUIDs of `route_folders` (read from their `RouteProperties.xml`).
pub fn route_guids(routes_dir: &Path, route_folders: &[String], serz: &Path, work: &Path) -> Result<Vec<String>> {
    let mut guids = Vec::new();
    for f in route_folders {
        let dir = routes_dir.join(f);
        let p = ["RouteProperties.xml", "RouteProperties.bin"]
            .iter()
            .map(|n| dir.join(n))
            .find(|p| p.is_file())
            .ok_or_else(|| bad(format!("{f}: no RouteProperties file")))?;
        let xml = crate::editor::open_document(&p, serz, work)?;
        guids.push(route_guid(&xml).ok_or_else(|| bad(format!("{f}: no route GUID")))?);
    }
    Ok(guids)
}

/// Removes the routes of `route_folders` from every consist of `files` (numbered `.bak` per file, read back).
pub fn remove_routes_from_files(routes_dir: &Path, route_folders: &[String], files: &[PathBuf], serz: &Path, work: &Path) -> Result<Vec<AddRoutesResult>> {
    if files.is_empty() {
        return Err(bad("You have not selected any consists?"));
    }
    if route_folders.is_empty() {
        return Err(bad("You have not selected any routes?"));
    }
    let guids = route_guids(routes_dir, route_folders, serz, work)?;
    let mut out = Vec::new();
    for file in files {
        let mut r = AddRoutesResult { file: file.clone(), added: 0, error: None };
        match crate::editor::open_document(file, serz, work) {
            Err(e) => r.error = Some(e.to_string()),
            Ok(xml) => match remove_routes_xml(&xml, &guids) {
                None => r.error = Some("fragment or not a QD consist".into()),
                Some((new, n)) if n > 0 => match crate::editor::save_document_numbered(file, &new, serz, work).and_then(|_| crate::editor::open_document(file, serz, work)) {
                    Ok(back) if valid_routes(&back).iter().all(|g| !guids.iter().any(|x| x.eq_ignore_ascii_case(g))) => r.added = n,
                    Ok(_) => r.error = Some("the written file still lists the routes".into()),
                    Err(e) => r.error = Some(e.to_string()),
                },
                Some(_) => {}
            },
        }
        out.push(r);
    }
    Ok(out)
}

/// Sets the driven locomotive (`DrivingEngineIndex`) of consists, numbered `.bak` per file. `index` must be smaller
/// than the number of entries of each file. Returns the result per file (`added` = 1 when written).
pub fn set_driving_engine(files: &[PathBuf], index: u32, serz: &Path, work: &Path) -> Vec<AddRoutesResult> {
    files
        .iter()
        .map(|file| {
            let mut r = AddRoutesResult { file: file.clone(), added: 0, error: None };
            let res = (|| -> Result<bool> {
                let xml = crate::editor::open_document(file, serz, work)?;
                let c = parse_consist(&xml).ok_or_else(|| bad("not a QD consist"))?;
                if (index as usize) >= c.vehicles.len() {
                    return Err(bad(format!("index {index} but only {} entries", c.vehicles.len())));
                }
                if driving_engine_index(&xml) == Some(index) {
                    return Ok(false);
                }
                let new = edit_qd_xml(&xml, &QdEdit { driving_engine_index: Some(index), ..Default::default() }).ok_or_else(|| bad("not a QD consist"))?;
                crate::editor::save_document_numbered(file, &new, serz, work)?;
                let back = crate::editor::open_document(file, serz, work)?;
                if driving_engine_index(&back) != Some(index) {
                    return Err(bad("the written file does not show the change"));
                }
                Ok(true)
            })();
            match res {
                Ok(w) => r.added = w as usize,
                Err(e) => r.error = Some(e.to_string()),
            }
            r
        })
        .collect()
}

/// "Save as": copies a consist or fragment to `<same folder>\<new_name>.bin` (the name must be new and valid).
pub fn save_qd_as(path: &Path, new_name: &str, serz: &Path, work: &Path) -> Result<PathBuf> {
    let xml = crate::editor::open_document(path, serz, work)?;
    parse_consist(&xml).ok_or_else(|| bad("not a QD consist or fragment"))?;
    write_new(path.parent().unwrap_or(Path::new(".")), new_name, &xml, serz, work)
}

/// Route GUIDs (`RouteGUID`) listed in `ValidBuildAndDriveRoutes`.
pub fn valid_routes(xml: &str) -> Vec<String> {
    let Some((s, e, _)) = element_range(xml, "ValidBuildAndDriveRoutes", 0) else { return Vec::new() };
    let body = &xml[s..e];
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some((a, b, next)) = element_range(body, "RouteGUID", pos) {
        out.push(body[a..b].trim().to_string());
        pos = next;
    }
    out
}

/// The route's own GUID: `DevString` below `<ID>` of `RouteProperties.xml`.
pub fn route_guid(route_properties_xml: &str) -> Option<String> {
    let (s, e, _) = element_range(route_properties_xml, "ID", 0)?;
    let g = tag_text(&route_properties_xml[s..e], "DevString")?;
    (!g.is_empty()).then_some(g)
}

/// Adds route GUIDs to `ValidBuildAndDriveRoutes` (template QD6 per route). Already listed GUIDs
/// are skipped (case-insensitive). Returns the new XML and the number added; `None` if the file
/// is not a consist (fragments have no route list).
pub fn add_routes_xml(xml: &str, guids: &[String]) -> Option<(String, usize)> {
    element_range(xml, "cConsistBlueprint", 0)?;
    let have: Vec<String> = valid_routes(xml).iter().map(|g| g.to_lowercase()).collect();
    let mut new: Vec<&String> = Vec::new();
    for g in guids {
        let l = g.to_lowercase();
        if !have.contains(&l) && !new.iter().any(|n| n.to_lowercase() == l) {
            new.push(g);
        }
    }
    if new.is_empty() {
        return Some((xml.to_string(), 0));
    }
    // Next free d:id.
    let mut id = xml
        .match_indices("d:id=\"")
        .filter_map(|(i, m)| xml[i + m.len()..].split('"').next()?.parse::<usize>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    let mut items = String::new();
    for g in &new {
        items.push_str(&route_xml(id, g));
        id += 2;
    }
    let (s, e, _) = element_range(xml, "ValidBuildAndDriveRoutes", 0)?;
    let mut out = xml.to_string();
    if s == e && xml[..s].ends_with("/>") {
        out.replace_range(s - 2..s, &format!(">\n{items}\t\t\t</ValidBuildAndDriveRoutes>"));
    } else {
        let body = out[s..e].trim_end().to_string();
        out.replace_range(s..e, &format!("{}\n{}\n\t\t\t", body, items.trim_end_matches('\n')));
    }
    Some((out, new.len()))
}

/// Result per file of [`add_routes_to_files`].
#[derive(Debug, Clone)]
pub struct AddRoutesResult {
    pub file: PathBuf,
    pub added: usize,
    pub error: Option<String>,
}

/// "Add selected routes to all selected QD consists": for each route folder reads the GUID from
/// `Content\Routes\<folder>\RouteProperties.xml`, then adds all to every consist file (`.bak` once).
/// Fragments are reported as errors (no route list).
pub fn add_routes_to_files(
    routes_dir: &Path,
    route_folders: &[String],
    files: &[PathBuf],
    serz: &Path,
    work: &Path,
) -> Result<Vec<AddRoutesResult>> {
    if files.is_empty() {
        return Err(bad("You have not selected any consists?"));
    }
    if route_folders.is_empty() {
        return Err(bad("You have not selected any routes?"));
    }
    let guids = route_guids(routes_dir, route_folders, serz, work)?;
    let mut out = Vec::new();
    for file in files {
        let mut r = AddRoutesResult { file: file.clone(), added: 0, error: None };
        match crate::editor::open_document(file, serz, work) {
            Err(e) => r.error = Some(e.to_string()),
            Ok(xml) => match add_routes_xml(&xml, &guids) {
                None => r.error = Some("fragment or not a QD consist".into()),
                Some((new, n)) => {
                    r.added = n;
                    if n > 0 {
                        if let Err(e) = crate::editor::save_document(file, &new, serz, work) {
                            r.error = Some(e.to_string());
                            r.added = 0;
                        }
                    }
                }
            },
        }
        out.push(r);
    }
    Ok(out)
}

/// Reads a QD file as XML text (for the editor view).
pub fn read_qd(path: &Path, serz: &Path, work: &Path) -> Result<String> {
    crate::editor::open_document(path, serz, work)
}

/// Saves edited header fields of a QD consist (with `.bak`).
pub fn save_qd_edit(path: &Path, serz: &Path, work: &Path, edit: &QdEdit) -> Result<()> {
    let xml = crate::editor::open_document(path, serz, work)?;
    let new = edit_qd_xml(&xml, edit).ok_or_else(|| bad("not a QD consist"))?;
    crate::editor::save_document(path, &new, serz, work)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::BlueprintRef;

    // Real QD files are NOT part of the repository (third-party add-on content). With TS_RAILWORKS set,
    // `testenv::qd_samples()` finds suitable PreLoad files itself (converted to temp XML, install untouched);
    // optionally `qd/*.xml` below TS_TEST_DATA is used too. Without samples these tests skip.
    fn consist_sample() -> Option<&'static str> {
        crate::testenv::qd_samples().consist.as_deref()
    }
    fn fragment_sample() -> Option<&'static str> {
        crate::testenv::qd_samples().fragment.as_deref()
    }
    fn multi_sample() -> Option<&'static str> {
        crate::testenv::qd_samples().multi_route.as_deref()
    }

    fn veh(id: &str, flipped: bool) -> Vehicle {
        Vehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() }, flipped }
    }

    fn spec() -> QdSpec {
        QdSpec {
            file_name: "Test_QD".into(),
            loco_name: "Loco \u{c4}".into(),
            display_name: "Zug & Co".into(),
            engine_type: "Electric".into(),
            pantograph: true,
            vehicles: vec![veh("Loco\\a.xml", true), veh("Wagon\\w.xml", false)],
            routes: vec!["3045addc-5d92-4b7d-8d5b-a2fe6a759dad".into()],
            ..Default::default()
        }
    }

    #[test]
    fn real_samples_pass_the_check_and_parse() {
        for x in [consist_sample(), fragment_sample(), multi_sample()].into_iter().flatten() {
            assert!(check_qd(x).is_empty(), "{:?}", check_qd(x));
            let c = parse_consist(x).unwrap();
            assert!(!c.vehicles.is_empty());
        }
        if let Some(m) = multi_sample() {
            assert!(valid_routes(m).len() >= 2);
        }
    }

    #[test]
    fn built_consist_parses_back_and_matches_real_structure() {
        let rex = consist_sample().unwrap_or_default().to_string();
        let s = spec();
        let xml = build_consist_xml(&s);
        let c = parse_consist(&xml).unwrap();
        assert_eq!(c.kind, ConsistKind::Consist);
        assert_eq!((c.name.as_str(), c.engine_type.as_str()), ("Zug & Co", "Electric"));
        assert_eq!(c.vehicles, s.vehicles);
        assert!(c.drivable);
        assert!(check_qd(&xml).is_empty());
        assert_eq!(valid_routes(&xml), s.routes);
        // Same element order as the real file.
        let order = |x: &str| {
            ["<ConsistEntry>", "<LocoName>", "<DisplayName>", "<EngineType", "<EraStartYear", "<EraEndYear", "<DrivingEngineIndex", "<ValidBuildAndDriveRoutes", "<DrivableConsist", "<ConsistType", "<HasPantograph", "<Has3rdRailShoe", "<Requires4thRail"]
                .iter()
                .map(|t| x.find(t).unwrap_or_else(|| panic!("{t}")))
                .collect::<Vec<_>>()
        };
        for x in [Some(&xml), (!rex.is_empty()).then_some(&rex)].into_iter().flatten() {
            let o = order(x);
            assert!(o.windows(2).all(|w| w[0] < w[1]), "{o:?}");
        }
        assert!(xml.contains('\u{ffc4}'));
        // No routes: self-closing like the real file.
        let mut s2 = spec();
        s2.routes.clear();
        assert!(build_consist_xml(&s2).contains("<ValidBuildAndDriveRoutes/>"));
    }

    #[test]
    fn built_fragment_matches_real_structure() {
        let frag = fragment_sample().unwrap_or_default().to_string();
        let v = vec![veh("a.xml", false), veh("b.xml", true)];
        let xml = build_fragment_xml("Scotsman Fragment", &v);
        let f = parse_consist(&xml).unwrap();
        assert_eq!((f.kind, f.name.as_str()), (ConsistKind::Fragment, "Scotsman Fragment"));
        assert_eq!(f.vehicles, v);
        assert!(check_qd(&xml).is_empty());
        assert!(fragment_name_ok("Scotsman Fragment") && !fragment_name_ok("Scotsman"));
        if !frag.is_empty() {
            assert_eq!(parse_consist(&frag).unwrap().kind, ConsistKind::Fragment);
        }
    }

    #[test]
    fn validation_reports_problems() {
        let rex = consist_sample().unwrap_or_default().to_string();
        let mut s = spec();
        s.vehicles.clear();
        s.engine_type = "Hover".into();
        s.era_start = 2000;
        s.era_end = 1900;
        assert_eq!(validate_spec(&s).len(), 3);
        assert!(validate_spec(&spec()).is_empty());
        let broken = rex.replace("<DrivableConsist d:type=\"cDeltaString\">eTrue", "<DrivableConsist d:type=\"cDeltaString\">maybe");
        if !rex.is_empty() {
            assert!(check_qd(&broken).iter().any(|m| m.contains("must be either eTrue or eFalse")));
        }
    }

    #[test]
    fn edit_changes_header_keeps_rest() {
        let Some(rex) = consist_sample() else { return };
        let before = parse_consist(rex).unwrap();
        let e = QdEdit { display_name: Some("Neu \u{d6}BB".into()), drivable: Some(false), era_end: Some(2000), pantograph: Some(false), ..Default::default() };
        let out = edit_qd_xml(rex, &e).unwrap();
        let c = parse_consist(&out).unwrap();
        assert_eq!(c.name, "Neu \u{d6}BB");
        assert!(!c.drivable);
        assert_eq!(c.vehicles, before.vehicles);
        assert_eq!(c.loco_name, before.loco_name);
        assert!(out.contains("<EraEndYear d:type=\"sUInt32\">2000</EraEndYear>"));
        // Other language blocks of the display name stay untouched.
        let lang_blocks = |x: &str| {
            x.lines()
                .map(str::trim)
                .filter(|l| ["<French", "<Italian", "<German", "<Spanish", "<Dutch", "<Polish", "<Russian"].iter().any(|t| l.starts_with(t)))
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(lang_blocks(&out), lang_blocks(rex));
        if let Some(frag) = fragment_sample() {
            assert!(edit_qd_xml(frag, &e).is_none());
        }
    }

    #[test]
    fn add_routes_to_empty_and_filled_lists() {
        let Some(base) = consist_sample() else { return };
        let g = vec!["AAAAAAAA-0000-0000-0000-000000000001".to_string(), "bed6d539-8233-461a-b712-0d4d9f103e4f".to_string()];
        // Whatever the list holds: the new routes are appended, the originals retained.
        let orig = valid_routes(base);
        let (x, n) = add_routes_xml(base, &g).unwrap();
        let fresh: Vec<&String> = g.iter().filter(|r| !orig.contains(r)).collect();
        assert_eq!(n, fresh.len());
        let after = valid_routes(&x);
        assert_eq!(&after[..orig.len()], &orig[..]);
        assert_eq!(after.len(), orig.len() + n);
        assert!(g.iter().all(|r| after.contains(r)));
        assert!(parse_consist(&x).is_some() && check_qd(&x).is_empty());
        let (_, again) = add_routes_xml(&x, &g).unwrap();
        assert_eq!(again, 0);
        // Filled list (only when the install has a consist with several routes).
        if let Some(multi) = multi_sample() {
            let (x2, n2) = add_routes_xml(multi, &g).unwrap();
            assert_eq!(n2, g.iter().filter(|r| !valid_routes(multi).contains(r)).count());
            assert_eq!(valid_routes(&x2).len(), valid_routes(multi).len() + n2);
            assert!(valid_routes(multi).iter().all(|r| valid_routes(&x2).contains(r)));
            let ids: Vec<&str> = x2.split("d:id=\"").skip(1).map(|s| s.split('"').next().unwrap()).collect();
            let mut u = ids.clone();
            u.sort();
            u.dedup();
            assert_eq!(u.len(), ids.len(), "d:id values stay unique");
        }
        // Empty list: build one without routes.
        let mut s0 = spec();
        s0.routes.clear();
        let (x3, n3) = add_routes_xml(&build_consist_xml(&s0), &g).unwrap();
        assert_eq!((n3, valid_routes(&x3)), (2, g.clone()));
        if let Some(frag) = fragment_sample() {
            assert!(add_routes_xml(frag, &g).is_none());
        }
    }

    #[test]
    fn remove_routes_and_driving_index() {
        let g = vec!["AAAAAAAA-0000-0000-0000-000000000001".to_string(), "bed6d539-8233-461a-b712-0d4d9f103e4f".to_string(), "cccccccc-0000-0000-0000-000000000003".to_string()];
        let mut s = spec();
        s.routes = g.clone();
        let x = build_consist_xml(&s);
        assert_eq!(valid_routes(&x), g);
        let (y, n) = remove_routes_xml(&x, &[g[1].to_uppercase()]).unwrap();
        assert_eq!((n, valid_routes(&y)), (1, vec![g[0].clone(), g[2].clone()]));
        assert!(check_qd(&y).is_empty() && parse_consist(&y).is_some());
        let (z, n) = remove_routes_xml(&y, &[g[0].clone(), g[2].clone(), "x".into()]).unwrap();
        assert_eq!(n, 2);
        assert!(z.contains("<ValidBuildAndDriveRoutes/>") && valid_routes(&z).is_empty());
        assert_eq!(remove_routes_xml(&z, &g).unwrap().1, 0);
        assert_eq!(remove_routes_xml(&x, &["nope".to_string()]).unwrap(), (x.clone(), 0));
        // adding after emptying works again
        assert_eq!(valid_routes(&add_routes_xml(&z, &g[..1]).unwrap().0), vec![g[0].clone()]);
        assert_eq!(driving_engine_index(&x), Some(0));
        let w = edit_qd_xml(&x, &QdEdit { driving_engine_index: Some(1), ..Default::default() }).unwrap();
        assert_eq!(driving_engine_index(&w), Some(1));
        if let Some(frag) = fragment_sample() {
            assert!(remove_routes_xml(frag, &g).is_none());
        }
    }

    #[test]
    fn route_guid_reads_devstring() {
        let x = "<cRouteProperties><ID><cGUID><UUID><e>55</e></UUID><DevString d:type=\"cDeltaString\">00000037-0000-0000-0000-000000002018</DevString></cGUID></ID></cRouteProperties>";
        assert_eq!(route_guid(x).unwrap(), "00000037-0000-0000-0000-000000002018");
    }
}
