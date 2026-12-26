//! Consists inside a scenario (`Scenarios\<guid>\Scenario.bin`), read only.
//!
//! The converted XML is a `cRecordSet`; every `Record` holds a `cConsist` with its vehicles
//! (`cOwnedEntity`, each with a blueprint and a `UniqueNumber` = wagon number) and a `Driver`
//! (`d:nil` for AI traffic). Writing is not supported: the `.MD5` files next to the scenario
//! are 16 raw bytes that are not the plain MD5 of the file, so edited scenarios could not be
//! kept consistent.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use crate::error::{Error, Result};
use crate::route::{extract_blueprints, fix_serz_text, BlueprintRef};
use crate::AssetIndex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioVehicle {
    pub blueprint: BlueprintRef,
    /// Wagon number shown in the game (`UniqueNumber`).
    pub number: String,
    /// Position of its `cOwnedEntity` in the consist, starting at 1: the vehicle number the editing
    /// functions ([`flip_vehicle`], [`duplicate_vehicle`], …) expect.
    pub pos: usize,
    /// `<Flipped>` is 1.
    pub flipped: bool,
    /// Engine, wagon or tender, from the component of the entity (`cEngine`, `cWagon`, `cTender`).
    pub kind: VehicleKind,
}

/// What kind of rail vehicle a blueprint or scenario entity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VehicleKind {
    Engine,
    Wagon,
    Tender,
    #[default]
    Unknown,
}

impl VehicleKind {
    /// Kind of a scenario entity from its component element.
    pub(crate) fn of_entity(entity: &str) -> Self {
        if element(entity, "cEngine", 0).is_some() {
            VehicleKind::Engine
        } else if element(entity, "cTender", 0).is_some() {
            VehicleKind::Tender
        } else if element(entity, "cWagon", 0).is_some() {
            VehicleKind::Wagon
        } else {
            VehicleKind::Unknown
        }
    }

    /// Kind of a blueprint from the start of its file (binary SERZ or XML): the root element names
    /// `cEngineBlueprint`, `cWagonBlueprint` or `cTenderBlueprint` appear in the first few hundred bytes.
    /// `None` when none of them is there (bogies, couplings, cab and other non-vehicle blueprints).
    pub fn of_blueprint_head(head: &[u8]) -> Option<Self> {
        let has = |n: &[u8]| head.windows(n.len()).any(|w| w == n);
        if has(b"cEngineBlueprint") {
            Some(VehicleKind::Engine)
        } else if has(b"cTenderBlueprint") {
            Some(VehicleKind::Tender)
        } else if has(b"cWagonBlueprint") {
            Some(VehicleKind::Wagon)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScenarioConsist {
    /// Position in the file, starting at 1.
    pub index: usize,
    pub vehicles: Vec<ScenarioVehicle>,
    /// Has a driver at all (AI trains have one too, so this does not tell player from AI).
    pub has_driver: bool,
    /// The driver is the player's (`<PlayerDriver>` is 1).
    pub is_player: bool,
    /// Position of the locomotive the driver drives (`<DriverEngineIndex>`); `None` when the file does not say.
    pub driven: Option<usize>,
    /// Timetable data of the driver, as the "Display details" shows it.
    pub service: Option<ServiceInfo>,
}

/// What the scenario details list per service. Class names are only known for the codes
/// seen in its output (0 = Special, 7 = Low-speed Freight); other codes stay numbers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ServiceInfo {
    pub name: String,
    pub class_code: i32,
    pub destination: String,
    pub picking_up: bool,
    /// Seconds after midnight.
    pub start_secs: f32,
    /// `DueTime` of the final destination: seconds after the start of the *scenario* (not of this train), 0 = no time.
    pub dest_due_secs: f32,
}

impl ServiceInfo {
    pub fn class_label(&self) -> String {
        match self.class_code {
            0 => "Special".to_string(),
            7 => "Low-speed Freight".to_string(),
            n => format!("Klasse {n}"),
        }
    }
}

/// `HHMM` prints times.
pub fn hhmm(secs: f32) -> String {
    let total = (secs / 60.0).round() as i64;
    format!("{:02}{:02}", (total / 60).rem_euclid(24), total.rem_euclid(60))
}

pub(crate) fn first_text(body: &str) -> String {
    // first non-empty leaf text, e.g. the first filled language of a localised string
    let mut rest = body;
    while let Some(i) = rest.find('>') {
        rest = &rest[i + 1..];
        let end = rest.find('<').unwrap_or(rest.len());
        let t = rest[..end].trim();
        if !t.is_empty() && !rest[..end].contains('>') {
            return fix_serz_text(t);
        }
    }
    String::new()
}

fn number(body: &str, tag: &str) -> f32 {
    element(body, tag, 0).and_then(|(t, _)| t.trim().parse().ok()).unwrap_or(0.0)
}

fn parse_service(driver: &str) -> ServiceInfo {
    let name = element(driver, "ServiceName", 0).map(|(b, _)| crate::scenario_fields::unescape(&first_text(b))).unwrap_or_default();
    let (dest_body, _) = element(driver, "FinalDestination", 0).unwrap_or(("", 0));
    let destination = element(dest_body, "DisplayName", 0).map(|(t, _)| fix_serz_text(t.trim())).unwrap_or_default();
    let picking_up = element(dest_body, "PickingUp", 0).map(|(t, _)| t.trim() == "1").unwrap_or(false);
    // the fields after FinalDestination belong to the driver itself
    let after = driver.find("</FinalDestination>").map(|i| &driver[i..]).unwrap_or(driver);
    let start_secs = number(after, "StartTime");
    ServiceInfo {
        name,
        class_code: number(after, "ServiceClass") as i32,
        destination,
        picking_up,
        start_secs,
        dest_due_secs: number(dest_body, "DueTime"),
    }
}

/// Body of the first `<tag ...>body</tag>` at or after `from`, and the position behind it.
pub(crate) fn element<'a>(xml: &'a str, tag: &str, from: usize) -> Option<(&'a str, usize)> {
    let mut at = from;
    loop {
        let open = xml[at..].find(&format!("<{tag}"))? + at;
        let after = open + tag.len() + 1;
        if !matches!(xml.as_bytes().get(after), Some(b' ' | b'>' | b'/')) {
            at = after;
            continue;
        }
        let gt = xml[open..].find('>')? + open;
        if xml.as_bytes()[gt - 1] == b'/' {
            return Some(("", gt + 1));
        }
        let end = xml[gt..].find(&format!("</{tag}>"))? + gt;
        return Some((&xml[gt + 1..end], end + tag.len() + 3));
    }
}

/// The vehicle's own blueprint: the first blueprint id of the entity in document order that is not empty (its
/// `<BlueprintID>`; a filled `<ReskinBlueprintID>` comes after it). The same one `swap_single` replaces.
pub(crate) fn entity_blueprint(entity: &str) -> Option<BlueprintRef> {
    const OPEN: &str = "<iBlueprintLibrary-cAbsoluteBlueprintID>";
    const CLOSE: &str = "</iBlueprintLibrary-cAbsoluteBlueprintID>";
    let mut at = 0;
    while let Some(i) = entity[at..].find(OPEN) {
        let a = at + i;
        let c = entity[a..].find(CLOSE).map(|c| a + c + CLOSE.len())?;
        if let Some(bp) = extract_blueprints(&entity[a..c]).ok().and_then(|v| v.into_iter().next()) {
            return Some(bp);
        }
        at = c;
    }
    None
}

/// Parses the converted XML of a `Scenario.bin`.
pub fn parse_scenario_consists(xml: &str) -> Vec<ScenarioConsist> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some((consist, next)) = element(xml, "cConsist", pos) {
        pos = next;
        let mut vehicles = Vec::new();
        if let Some((rv, _)) = element(consist, "RailVehicles", 0).filter(|(rv, _)| !rv.is_empty()) {
            // Count every `<cOwnedEntity` of the consist the same way the editing functions do, so `pos` matches them.
            let rv_start = rv.as_ptr() as usize - consist.as_ptr() as usize;
            let rv_range = rv_start..rv_start + rv.len();
            let (mut at, mut k) = (0, 0);
            while let Some(j) = consist[at..].find("<cOwnedEntity") {
                let es = at + j;
                let Some(ee) = consist[es..].find("</cOwnedEntity>").map(|e| es + e) else { break };
                k += 1;
                at = ee;
                if !rv_range.contains(&es) {
                    continue;
                }
                let entity = &consist[es..ee];
                if let Some(blueprint) = entity_blueprint(entity) {
                    let number = element(entity, "UniqueNumber", 0)
                        .map(|(t, _)| fix_serz_text(t.trim()))
                        .unwrap_or_default();
                    let flipped = element(entity, "Flipped", 0).map(|(t, _)| t.trim() == "1").unwrap_or(false);
                    vehicles.push(ScenarioVehicle { blueprint, number, pos: k, flipped, kind: VehicleKind::of_entity(entity) });
                }
            }
        }
        let has_driver = element(consist, "Driver", 0)
            // a loose consist holds `<d:nil/>` here; a driver can hold one too (no destination), so look for the driver
            .map(|(d, _)| d.contains("<cDriver"))
            .unwrap_or(false);
        let service = element(consist, "cDriver", 0).filter(|_| has_driver).map(|(d, _)| parse_service(d));
        let is_player = has_driver
            && element(consist, "PlayerDriver", 0).map(|(t, _)| t.trim() == "1").unwrap_or(false);
        // `<DriverEngineIndex>` counts locomotives only, from 0, front to back
        let driven = element(consist, "DriverEngineIndex", 0)
            .filter(|_| has_driver)
            .and_then(|(t, _)| t.trim().parse::<usize>().ok())
            .and_then(|k| vehicles.iter().filter(|v| v.kind == VehicleKind::Engine).nth(k).map(|v| v.pos));
        out.push(ScenarioConsist { index: out.len() + 1, vehicles, has_driver, is_player, driven, service });
    }
    out
}

impl ScenarioConsist {
    pub fn missing(&self, index: &AssetIndex) -> Vec<String> {
        let list: Vec<BlueprintRef> = self.vehicles.iter().map(|v| v.blueprint.clone()).collect();
        crate::missing_blueprints(&list, index)
    }
}

/// Reads the consists of scenario `folder` of a route, from the loose `Scenario.bin` or from the
/// route's `.ap` files. The conversion with `serz64` runs in `work`.
pub fn read_scenario_consists(route_dir: &Path, folder: &str, serz: &Path, work: &Path) -> Result<Vec<ScenarioConsist>> {
    let bytes = read_scenario_bin(route_dir, folder)?;
    fs::create_dir_all(work)?;
    let source = work.join("Scenario.bin");
    fs::write(&source, bytes)?;
    let xml_path = crate::editor::convert_to_xml(serz, &source, &work.join("scenario.xml"))?;
    let xml = String::from_utf8_lossy(&fs::read(xml_path)?).into_owned();
    Ok(parse_scenario_consists(&xml))
}

/// The raw `Scenario.bin` of scenario `folder`: the loose file, else the entry in one of the route's `.ap` files.
pub fn read_scenario_bin(route_dir: &Path, folder: &str) -> Result<Vec<u8>> {
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(Error::Io(std::io::Error::other("ungültiger Ordnername")));
    }
    let loose = route_dir.join("Scenarios").join(folder).join("Scenario.bin");
    if loose.is_file() {
        return Ok(fs::read(loose)?);
    }
    let want = format!("scenarios/{}/scenario.bin", folder.to_ascii_lowercase());
    for ap in crate::tools::list_ap_files(route_dir) {
        let Ok(file) = File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else { continue };
            let Ok(name) = entry.name().map(|n| n.replace('\\', "/").to_ascii_lowercase()) else { continue };
            if name == want {
                let mut buf = Vec::new();
                entry.read_to_end(&mut buf)?;
                return Ok(buf);
            }
        }
    }
    Err(Error::Io(std::io::Error::other("Scenario.bin nicht gefunden")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<cRecordSet><Record><cConsist><RailVehicles>
<cOwnedEntity><Component><cWagon><UniqueNumber>6437956</UniqueNumber></cWagon></Component>
<BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>Loco\a.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID>
<ReskinBlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintID></BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></ReskinBlueprintID></cOwnedEntity>
</RailVehicles><Driver><d:nil/></Driver></cConsist></Record>
<Record><cConsist><RailVehicles></RailVehicles><Driver><cDriver><x/></cDriver></Driver></cConsist></Record></cRecordSet>"#;

    #[test]
    fn reads_service_details_like_the_reference() {
        // Output for this scenario: 0Mytrain · Special · Mureck platform 2 · 0700 → 0728,
        // Service1 · Low-speed Freight · Mureck Portal 2 · 0720 → 0748.
        // The reference counts the second arrival from the train's start; the game counts from the scenario start (0700).
        let Some(xml) = crate::testenv::data_text("s6.xml") else { return };
        let list = parse_scenario_consists(&xml);
        let got: Vec<String> = list
            .iter()
            .filter_map(|c| c.service.as_ref())
            .map(|s| format!("{}|{}|{}|{}|{}", s.name, s.class_label(), s.destination, hhmm(s.start_secs), hhmm(25200.0 + s.dest_due_secs)))
            .collect();
        assert_eq!(got, vec!["0Mytrain|Special|Mureck platform 2|0700|0728", "Service1|Low-speed Freight|Mureck Portal 2|0720|0728"]);
    }

    #[test]
    fn reads_vehicles_numbers_and_driver() {
        let list = parse_scenario_consists(XML);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].vehicles.len(), 1);
        assert_eq!(list[0].vehicles[0].number, "6437956");
        assert_eq!(list[0].vehicles[0].blueprint.path(), "P\\Q\\Loco\\a.xml");
        assert!(!list[0].has_driver);
        assert!(list[1].vehicles.is_empty() && list[1].has_driver);
    }

    #[test]
    fn a_reskinned_vehicle_is_its_own_blueprint_not_the_reskin() {
        let abs = |id: &str| format!("<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>");
        let xml = format!("<r><cConsist><RailVehicles><cOwnedEntity><cEngine/><BlueprintID>{}</BlueprintID><ReskinBlueprintID>{}</ReskinBlueprintID></cOwnedEntity></RailVehicles></cConsist></r>", abs("RailVehicles\\W\\w.xml"), abs("RailVehicles\\A\\a.xml"));
        let v = &parse_scenario_consists(&xml)[0].vehicles[0];
        assert_eq!(v.blueprint.id, "RailVehicles\\W\\w.xml", "document order, although the reskin sorts first");
        assert_eq!(v.kind, VehicleKind::Engine);
    }

    #[test]
    fn vehicle_positions_match_the_editing_functions() {
        let bp = |id: &str| format!("<BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID>");
        let ent = |body: &str, f: &str| format!("<cOwnedEntity><cWagon><Flipped>{f}</Flipped></cWagon>{body}</cOwnedEntity>");
        // the 2nd entity has no blueprint, so the 3rd vehicle shown is vehicle 3 for the editing functions
        let xml = format!("<r><cConsist><RailVehicles>{}{}{}</RailVehicles></cConsist></r>", ent(&bp("a.xml"), "0"), ent("", "0"), ent(&bp("b.xml"), "1"));
        let v = &parse_scenario_consists(&xml)[0].vehicles;
        assert_eq!(v.iter().map(|v| (v.pos, v.flipped)).collect::<Vec<_>>(), vec![(1, false), (3, true)]);
        let flipped = flip_vehicle(&xml, 1, v[1].pos).unwrap();
        assert!(!parse_scenario_consists(&flipped)[0].vehicles[1].flipped);
    }
}

/// Result of [`compare_consists`]: consists (as ordered lists of vehicle paths) found in only one side.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConsistComparison {
    pub only_a: Vec<usize>,
    pub only_b: Vec<usize>,
    /// Pairs (index in A, index in B) with the same vehicles in the same order.
    pub same: Vec<(usize, usize)>,
}

fn signature(c: &ScenarioConsist) -> Vec<String> {
    c.vehicles.iter().map(|v| v.blueprint.path().to_lowercase()).collect()
}

/// Matches the consists of two scenarios by their vehicle list (blueprint paths in order,
/// case-insensitive; wagon numbers are ignored). Each consist matches at most one on the other side.
/// Indices are the consist indices (starting at 1) of [`ScenarioConsist`].
pub fn compare_consists(a: &[ScenarioConsist], b: &[ScenarioConsist]) -> ConsistComparison {
    let mut used = vec![false; b.len()];
    let mut out = ConsistComparison::default();
    for ca in a {
        let sig = signature(ca);
        match b.iter().enumerate().find(|(i, cb)| !used[*i] && signature(cb) == sig) {
            Some((i, cb)) => {
                used[i] = true;
                out.same.push((ca.index, cb.index));
            }
            None => out.only_a.push(ca.index),
        }
    }
    out.only_b = b.iter().enumerate().filter(|(i, _)| !used[*i]).map(|(_, c)| c.index).collect();
    out
}

#[cfg(test)]
mod compare_tests {
    use super::*;

    fn c(index: usize, ids: &[&str]) -> ScenarioConsist {
        ScenarioConsist {
            index,
            has_driver: false,
            is_player: false,
            driven: None,
            service: None,
            vehicles: ids
                .iter()
                .map(|i| ScenarioVehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: (*i).into() }, number: "1".into(), pos: 1, flipped: false, kind: VehicleKind::Wagon })
                .collect(),
        }
    }

    #[test]
    fn matches_by_vehicle_list_once() {
        let a = vec![c(1, &["a.xml", "b.xml"]), c(2, &["a.xml", "b.xml"]), c(3, &["x.xml"])];
        let b = vec![c(1, &["A.xml", "b.xml"]), c(2, &["y.xml"])];
        let r = compare_consists(&a, &b);
        assert_eq!(r.same, vec![(1, 1)]);
        assert_eq!(r.only_a, vec![2, 3]);
        assert_eq!(r.only_b, vec![2]);
    }
}

/// Removes every consist without vehicles (together with its `<Record>` wrapper) from the converted
/// XML of a `Scenario.bin`. Returns the new XML and the number removed.
/// Only the consist record is dropped; whether anything else in the scenario still refers to it is not checked.
pub fn delete_empty_consists(xml: &str) -> (String, usize) {
    delete_consists_where(xml, |_, body| element(body, "cOwnedEntity", 0).is_none())
}

/// Removes the consist with the 1-based position `index` (as in [`ScenarioConsist::index`]). Same caveat as
/// [`delete_empty_consists`]: references to it elsewhere (timetable, orders) are not touched.
pub fn delete_consist(xml: &str, index: usize) -> (String, usize) {
    delete_consists_where(xml, |n, _| n == index)
}

fn delete_consists_where(xml: &str, pick: impl Fn(usize, &str) -> bool) -> (String, usize) {
    let mut seen = 0;
    let mut out = String::with_capacity(xml.len());
    let (mut pos, mut n) = (0, 0);
    while let Some(i) = xml[pos..].find("<cConsist d:id") {
        let open = pos + i;
        let Some(close) = xml[open..].find("</cConsist>").map(|c| open + c + "</cConsist>".len()) else { break };
        let body = &xml[open..close];
        seen += 1;
        let empty = pick(seen, body);
        // Enclosing record: `<Record>` right before and `</Record>` right after (whitespace aside).
        let before = xml[pos..open].trim_end_matches([' ', '\t', '\r', '\n']);
        let after = xml[close..].trim_start_matches([' ', '\t', '\r', '\n']);
        if empty {
            // Wrapped in a `<Record>` (scenario layout A) or a plain list entry (layout B).
            let wrapped = before.ends_with("<Record>") && after.starts_with("</Record>");
            let (rec_start, rec_end) = if wrapped {
                (pos + before.len() - "<Record>".len(), close + (xml[close..].len() - after.len()) + "</Record>".len())
            } else {
                (open, close)
            };
            // Also drop the indentation and line break in front of it.
            let mut keep = &xml[pos..rec_start];
            keep = keep.trim_end_matches([' ', '\t']);
            keep = keep.strip_suffix('\n').map(|k| k.strip_suffix('\r').unwrap_or(k)).unwrap_or(keep);
            out.push_str(keep);
            pos = rec_end;
            n += 1;
        } else {
            out.push_str(&xml[pos..close]);
            pos = close;
        }
    }
    out.push_str(&xml[pos..]);
    (out, n)
}

#[cfg(test)]
mod delete_tests {
    use super::*;

    #[test]
    fn drops_plain_list_entries_too() {
        let full = "<cConsist d:id=\"1\">
			<RailVehicles>
<cOwnedEntity d:id=\"2\"><x/></cOwnedEntity>
</RailVehicles>
		</cConsist>";
        let empty = "<cConsist d:id=\"3\">
			<RailVehicles/>
		</cConsist>";
        let xml = format!("<l>
		{full}
		{empty}
		{full}
</l>");
        let (out, n) = delete_empty_consists(&xml);
        assert_eq!(n, 1);
        assert_eq!(out, format!("<l>
		{full}
		{full}
</l>"));
    }

    #[test]
    fn drops_only_empty_consist_records() {
        let full = "<Record>\n\t\t<cConsist d:id=\"1\">\n<RailVehicles>\n<cOwnedEntity d:id=\"2\"><x/></cOwnedEntity>\n</RailVehicles>\n</cConsist>\n\t</Record>";
        let empty = "<Record>\n\t\t<cConsist d:id=\"3\">\n<RailVehicles/>\n</cConsist>\n\t</Record>";
        let xml = format!("<cRecordSet>\n\t{full}\n\t{empty}\n\t{full}\n</cRecordSet>");
        let (out, n) = delete_empty_consists(&xml);
        assert_eq!(n, 1);
        assert_eq!(out, format!("<cRecordSet>\n\t{full}\n\t{full}\n</cRecordSet>"));
        assert_eq!(parse_scenario_consists(&out).len(), 2);
    }
}

/// Text range of `<tag ...>text</tag>` inside `block`.
pub(crate) fn tag_text(block: &str, tag: &str) -> Option<(usize, usize)> {
    let open = block.find(&format!("<{tag}"))?;
    let gt = block[open..].find('>')? + open + 1;
    let end = block[gt..].find(&format!("</{tag}>"))? + gt;
    Some((gt, end))
}

#[cfg(test)]
mod delete_one_tests {
    use super::*;

    #[test]
    fn deletes_the_nth_consist() {
        let c = |i: u32| format!("<Record>
<cConsist d:id=\"{i}\">
<RailVehicles>
<cOwnedEntity d:id=\"9{i}\"><x/></cOwnedEntity>
</RailVehicles>
</cConsist>
</Record>");
        let xml = format!("<cRecordSet>
{}
{}
{}
</cRecordSet>", c(1), c(2), c(3));
        let (out, n) = delete_consist(&xml, 2);
        assert_eq!(n, 1);
        assert_eq!(parse_scenario_consists(&out).len(), 2);
        assert!(!out.contains("d:id=\"2\""));
        assert_eq!(delete_consist(&xml, 7).1, 0);
    }
}

/// "Unload Selected Wagon(s)" for the whole scenario. Checked against a recorded run:
/// its unload only turns `IsPreLoaded` of the wagon's `cCargoComponent` from `eTrue` to `eFalse`; it leaves
/// `InitialLevel` alone (a locomotive's 2000 stayed 2000). Returns the new XML and the number of wagons changed.
pub fn unload_wagons(xml: &str) -> (String, usize) {
    set_preloaded(xml, false)
}

/// "Load Selected Wagon(s)" for the whole scenario: `IsPreLoaded` becomes `eTrue` (nothing else changes
/// else; the fill level comes from the blueprint in the game). Vehicles that are not loadable are refused
/// (locomotives: "... is not a loadable vehicle"); how it decides is not known, so this touches every cargo component.
pub fn load_wagons(xml: &str) -> (String, usize) {
    set_preloaded(xml, true)
}

/// Absolute text range of the `cOwnedEntity` of vehicle `vehicle` (1-based) in consist `consist` (1-based).
fn vehicle_span(xml: &str, consist: usize, vehicle: usize) -> Option<(usize, usize)> {
    let (a, b) = consist_span(xml, consist)?;
    let block = &xml[a..b];
    let mut at = 0;
    let mut v = 0;
    while let Some(j) = block[at..].find("<cOwnedEntity") {
        let es = at + j;
        let ee = block[es..].find("</cOwnedEntity>").map(|e| es + e + "</cOwnedEntity>".len())?;
        v += 1;
        if v == vehicle {
            return Some((a + es, a + ee));
        }
        at = ee;
    }
    None
}

/// Load or unload ONE vehicle: like [`load_wagons`] / [`unload_wagons`], but only for the cargo component(s) of
/// vehicle `vehicle` in consist `consist` (both 1-based). `None` if there is no such vehicle or nothing would change
/// (no cargo component, or it is already in that state).
pub fn set_vehicle_loaded(xml: &str, consist: usize, vehicle: usize, loaded: bool) -> Option<String> {
    let (a, b) = vehicle_span(xml, consist, vehicle)?;
    let (changed, n) = set_preloaded(&xml[a..b], loaded);
    (n > 0).then(|| format!("{}{}{}", &xml[..a], changed, &xml[b..]))
}

fn set_preloaded(xml: &str, loaded: bool) -> (String, usize) {
    let (from, to) = if loaded { ("eFalse", "eTrue") } else { ("eTrue", "eFalse") };
    let mut out = String::with_capacity(xml.len());
    let (mut pos, mut n) = (0, 0);
    while let Some(i) = xml[pos..].find("<cCargoComponent") {
        let a = pos + i;
        let Some(c) = xml[a..].find("</cCargoComponent>").map(|c| a + c) else { break };
        out.push_str(&xml[pos..a]);
        let block = &xml[a..c];
        match (block.find("<IsPreLoaded"), block.find("</IsPreLoaded>")) {
            (Some(s), Some(e)) if s < e => {
                let gt = block[s..].find('>').map(|g| s + g + 1).unwrap_or(s);
                if &block[gt..e] == from {
                    n += 1;
                    out.push_str(&block[..gt]);
                    out.push_str(to);
                    out.push_str(&block[e..]);
                } else {
                    out.push_str(block);
                }
            }
            _ => out.push_str(block),
        }
        pos = c;
    }
    out.push_str(&xml[pos..]);
    (out, n)
}

#[cfg(test)]
mod one_vehicle_load_tests {
    use super::*;

    #[test]
    fn loads_and_unloads_only_the_chosen_vehicle() {
        let e = |f: &str| format!("<cOwnedEntity><cWagon><cCargoComponent><IsPreLoaded d:type=\"bool\">{f}</IsPreLoaded></cCargoComponent></cWagon></cOwnedEntity>");
        let xml = format!("<r><cConsist>{}{}</cConsist><cConsist>{}</cConsist></r>", e("eFalse"), e("eFalse"), e("eFalse"));
        let one = set_vehicle_loaded(&xml, 1, 2, true).unwrap();
        assert_eq!(one, format!("<r><cConsist>{}{}</cConsist><cConsist>{}</cConsist></r>", e("eFalse"), e("eTrue"), e("eFalse")));
        // already loaded, no such vehicle, no such consist: nothing to write
        assert!(set_vehicle_loaded(&one, 1, 2, true).is_none());
        assert!(set_vehicle_loaded(&one, 1, 3, true).is_none() && set_vehicle_loaded(&one, 3, 1, true).is_none());
        let back = set_vehicle_loaded(&one, 1, 2, false).unwrap();
        assert_eq!(back, xml);
        // a vehicle without cargo component stays untouched
        let plain = "<r><cConsist><cOwnedEntity><cWagon/></cOwnedEntity></cConsist></r>";
        assert!(set_vehicle_loaded(plain, 1, 1, true).is_none());
    }
}

#[cfg(test)]
mod unload_tests {
    use super::*;

    #[test]
    fn load_and_unload_only_flip_the_flag() {
        let w = |flag: &str, lvl: &str| format!("<cCargoComponent d:id=\"1\"><IsPreLoaded d:type=\"cDeltaString\">{flag}</IsPreLoaded><InitialLevel><e d:type=\"sFloat32\">{lvl}</e></InitialLevel></cCargoComponent>");
        let xml = format!("<a>{}{}</a>", w("eFalse", "0"), w("eTrue", "2000"));
        let (loaded, n) = load_wagons(&xml);
        assert_eq!(n, 1);
        assert_eq!(loaded.matches("eTrue").count(), 2);
        let (un, n2) = unload_wagons(&loaded);
        assert_eq!(n2, 2);
        assert_eq!(un.matches("eFalse").count(), 2);
        assert!(un.contains("2000"), "levels stay as they are");
        assert_eq!(unload_wagons(&un).1, 0);
    }
}

/// "Flip Selected" (): toggles `<Flipped>` of one vehicle, addressed by consist and
/// vehicle number (both starting at 1). Returns the new XML or `None` if there is no such vehicle.
pub fn flip_vehicle(xml: &str, consist: usize, vehicle: usize) -> Option<String> {
    let mut pos = 0;
    let mut k = 0;
    while let Some(i) = xml[pos..].find("<cConsist") {
        let start = pos + i;
        if !matches!(xml.as_bytes().get(start + 9), Some(b' ' | b'>')) {
            pos = start + 9;
            continue;
        }
        let end = xml[start..].find("</cConsist>").map(|e| start + e)?;
        k += 1;
        if k == consist {
            let block = &xml[start..end];
            let mut at = 0;
            let mut v = 0;
            while let Some(j) = block[at..].find("<cOwnedEntity") {
                let es = at + j;
                let ee = block[es..].find("</cOwnedEntity>").map(|e| es + e)?;
                v += 1;
                if v == vehicle {
                    let ent = &block[es..ee];
                    let f = ent.find("<Flipped")?;
                    let gt = ent[f..].find('>')? + f + 1;
                    let close = ent[gt..].find('<')? + gt;
                    let flipped = match ent[gt..close].trim() {
                        "0" => "1",
                        "1" => "0",
                        _ => return None,
                    };
                    return Some(format!("{}{}{}{}", &xml[..start + es + gt], flipped, &ent[close..], &xml[start + ee..]).replacen("", "", 0));
                }
                at = ee;
            }
            return None;
        }
        pos = end;
    }
    None
}

#[cfg(test)]
mod flip_tests {
    use super::*;

    #[test]
    fn flips_one_vehicle() {
        let e = |f: &str| format!("<cOwnedEntity><cEngine><Flipped d:type=\"bool\">{f}</Flipped></cEngine></cOwnedEntity>");
        let xml = format!("<r><cConsist>{}{}</cConsist><cConsist>{}</cConsist></r>", e("0"), e("0"), e("1"));
        let out = flip_vehicle(&xml, 1, 2).unwrap();
        assert_eq!(out, format!("<r><cConsist>{}{}</cConsist><cConsist>{}</cConsist></r>", e("0"), e("1"), e("1")));
        assert_eq!(flip_vehicle(&out, 2, 1).unwrap().matches(">0</Flipped>").count(), 2);
        assert!(flip_vehicle(&xml, 3, 1).is_none() && flip_vehicle(&xml, 1, 3).is_none());
    }
}

/// "Rename consist" (): writes the new name into the `ServiceName` of consist number
/// `consist` (1-based) in English, French, Italian, German and Spanish; the other languages stay as they are.
pub fn rename_consist(xml: &str, consist: usize, name: &str) -> Option<String> {
    let mut pos = 0;
    let mut k = 0;
    while let Some(i) = xml[pos..].find("<cConsist") {
        let start = pos + i;
        if !matches!(xml.as_bytes().get(start + 9), Some(b' ' | b'>')) {
            pos = start + 9;
            continue;
        }
        let end = xml[start..].find("</cConsist>").map(|e| start + e)?;
        k += 1;
        if k == consist {
            let mut block = xml[start..end].to_string();
            let sn = block.find("<ServiceName>")?;
            let sn_end = block[sn..].find("</ServiceName>")? + sn;
            let mut part = block[sn..sn_end].to_string();
            let esc = name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            for lang in ["English", "French", "Italian", "German", "Spanish"] {
                let open = format!("<{lang} ");
                let a = part.find(&open)?;
                let gt = part[a..].find('>')? + a + 1;
                let close = part[gt..].find('<')? + gt;
                part.replace_range(gt..close, &esc);
            }
            block.replace_range(sn..sn_end, &part);
            return Some(format!("{}{}{}", &xml[..start], block, &xml[end..]));
        }
        pos = end;
    }
    None
}

#[cfg(test)]
mod rename_tests {
    use super::*;

    #[test]
    fn renames_five_languages() {
        let sn = "<ServiceName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">AI_4</English><French d:type=\"cDeltaString\"></French><Italian d:type=\"cDeltaString\"></Italian><German d:type=\"cDeltaString\"></German><Spanish d:type=\"cDeltaString\"></Spanish><Dutch d:type=\"cDeltaString\"></Dutch></Localisation-cUserLocalisedString></ServiceName>";
        let xml = format!("<r><cConsist d:id=\"1\">{sn}</cConsist><cConsist d:id=\"2\">{sn}</cConsist></r>");
        let out = rename_consist(&xml, 2, "A&B").unwrap();
        assert_eq!(out.matches(">A&amp;B<").count(), 5);
        assert_eq!(out.matches(">AI_4<").count(), 1);
        assert!(out.contains("<Dutch d:type=\"cDeltaString\"></Dutch>"));
        assert!(rename_consist(&xml, 3, "x").is_none());
    }
}

/// "Swap a SINGLE selected Item" (): in vehicle `vehicle` of consist `consist` (both
/// 1-based) the vehicle blueprint (provider, product, id), the vehicle `<Name>` and `<TotalMass>` are replaced.
/// `name` is the label shown in the stock list ("<Provider> - <name>"); `mass` the new vehicle's mass.
/// `None` leaves that field as it is. The vehicle number stays (option "Retain original numbers").
pub fn swap_single(xml: &str, consist: usize, vehicle: usize, new: &BlueprintRef, name: Option<&str>, mass: Option<f32>) -> Option<String> {
    let (es, ee) = entity_span(xml, consist, vehicle)?;
    let mut ent = xml[es..ee].to_string();
    let a = ent.find("<iBlueprintLibrary-cAbsoluteBlueprintID>")?;
    let b = ent[a..].find("</iBlueprintLibrary-cAbsoluteBlueprintID>")? + a;
    let mut bp = ent[a..b].to_string();
    let esc = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    // blueprint paths may hold '&' (e.g. `TGV_R1_B&S`): unescaped, serz64 would turn the file into a stub
    for (tag, val) in [("BlueprintID", &new.id), ("Product", &new.product), ("Provider", &new.provider)] {
        let (s, e) = tag_text(&bp, tag)?;
        bp.replace_range(s..e, &esc(val));
    }
    ent.replace_range(a..b, &bp);
    if let Some(n) = name {
        // the vehicle's own `<Name>` comes after the (empty) ReskinBlueprintID
        let from = ent.find("</ReskinBlueprintID>").unwrap_or(0);
        let (s, e) = tag_text(&ent[from..], "Name")?;
        ent.replace_range(from + s..from + e, &esc(n));
    }
    if let Some(m) = mass {
        let (s, e) = tag_text(&ent, "TotalMass")?;
        let text = if m.fract() == 0.0 { format!("{}", m as i64) } else { format!("{m}") };
        // keep alt_encoding in step if present
        let open = ent[..s].rfind("<TotalMass")?;
        let tag = encode_alt(&ent[open..s], m);
        ent.replace_range(open..e, &format!("{tag}{text}"));
    }
    Some(format!("{}{}{}", &xml[..es], ent, &xml[ee..]))
}

/// Absolute range of vehicle `vehicle` of consist `consist` (both 1-based, counted like [`swap_single`]): from
/// `<cOwnedEntity` up to (not including) its `</cOwnedEntity>`.
pub(crate) fn entity_span(xml: &str, consist: usize, vehicle: usize) -> Option<(usize, usize)> {
    let (start, end) = consist_span(xml, consist)?;
    let block = &xml[start..end];
    let mut at = 0;
    let mut v = 0;
    while let Some(j) = block[at..].find("<cOwnedEntity") {
        let es = at + j;
        let ee = block[es..].find("</cOwnedEntity>").map(|e| es + e)?;
        v += 1;
        if v == vehicle {
            return Some((start + es, start + ee));
        }
        at = ee;
    }
    None
}

/// The service key of consist `consist` (1-based) if its driver is the player's: the `Key` of the driver's
/// `ServiceName`, which `ScenarioProperties.xml` uses to find the consist's entry in its front-end driver list.
pub(crate) fn player_service_key(xml: &str, consist: usize) -> Option<String> {
    let (a, b) = consist_span(xml, consist)?;
    let (driver, _) = element(&xml[a..b], "cDriver", 0)?;
    element(driver, "PlayerDriver", 0).filter(|(t, _)| t.trim() == "1")?;
    service_key(xml, consist)
}

/// [`player_service_key`] of any train with a driver.
pub(crate) fn service_key(xml: &str, consist: usize) -> Option<String> {
    let (a, b) = consist_span(xml, consist)?;
    let (driver, _) = element(&xml[a..b], "cDriver", 0)?;
    let (service, _) = element(driver, "ServiceName", 0)?;
    let (key, _) = element(service, "Key", 0)?;
    Some(key.trim().to_string()).filter(|k| !k.is_empty())
}

/// `tag` (an opening tag without its `>`) with `alt_encoding` set to `value` (the f32 as little-endian f64 hex), if present.
pub(crate) fn encode_alt(tag: &str, value: f32) -> String {
    let enc: String = (value as f64).to_le_bytes().iter().map(|b| format!("{b:02X}")).collect();
    match tag.find("alt_encoding=\"") {
        Some(a) => {
            let from = a + "alt_encoding=\"".len();
            match tag[from..].find('"') {
                Some(q) => format!("{}{}{}", &tag[..from], enc, &tag[from + q..]),
                None => tag.to_string(),
            }
        }
        None => tag.to_string(),
    }
}

/// "Trigger distance of selected AI from Player consist in metres" (100 m was stored
/// as `10000`): sets `StartTriggerDistanceFromPlayerSquared` of consist number `consist` (1-based) to `metres²`.
pub fn set_trigger_distance(xml: &str, consist: usize, metres: f32) -> Option<String> {
    let mut pos = 0;
    let mut k = 0;
    while let Some(i) = xml[pos..].find("<cConsist") {
        let start = pos + i;
        if !matches!(xml.as_bytes().get(start + 9), Some(b' ' | b'>')) {
            pos = start + 9;
            continue;
        }
        let end = xml[start..].find("</cConsist>").map(|e| start + e)?;
        k += 1;
        if k == consist {
            let block = &xml[start..end];
            let t = block.find("<StartTriggerDistanceFromPlayerSquared")?;
            let gt = block[t..].find('>')? + t + 1;
            let close = block[gt..].find('<')? + gt;
            let sq = metres * metres;
            let tag = encode_alt(&block[t..gt], sq);
            let text = if sq.fract() == 0.0 { format!("{}", sq as i64) } else { format!("{sq}") };
            return Some(format!("{}{}{}{}{}", &xml[..start + t], tag, text, &block[close..], &xml[end..]));
        }
        pos = end;
    }
    None
}

/// "Change Service Class" (consist 2 `2`→`0`, consist 4 `3`→`0`, no input asked):
/// sets `<ServiceClass>` of consist number `consist` (1-based, player consist = 1) to 0.
pub fn reset_service_class(xml: &str, consist: usize) -> Option<String> {
    let mut pos = 0;
    let mut k = 0;
    while let Some(i) = xml[pos..].find("<cConsist") {
        let start = pos + i;
        if !matches!(xml.as_bytes().get(start + 9), Some(b' ' | b'>')) {
            pos = start + 9;
            continue;
        }
        let end = xml[start..].find("</cConsist>").map(|e| start + e)?;
        k += 1;
        if k == consist {
            let block = &xml[start..end];
            let t = block.find("<ServiceClass")?;
            let gt = block[t..].find('>')? + t + 1;
            let close = block[gt..].find('<')? + gt;
            return Some(format!("{}0{}{}", &xml[..start + gt], &block[close..], &xml[end..]));
        }
        pos = end;
    }
    None
}

/// Highest `ServiceClass` found in installed scenarios (values 0 to 10 occur; 0 = Special, 7 = Low-speed Freight).
pub const MAX_SERVICE_CLASS: i32 = 10;

/// "Service Class setzen": sets `<ServiceClass>` of consist number `consist` (1-based) to `class` (0 to
/// [`MAX_SERVICE_CLASS`]). `None` for another value, no such consist, no field, or a consist with a driver-less block.
pub fn set_service_class(xml: &str, consist: usize, class: i32) -> Option<String> {
    if !(0..=MAX_SERVICE_CLASS).contains(&class) {
        return None;
    }
    let (start, end) = consist_span(xml, consist)?;
    let block = &xml[start..end];
    if block.matches("<ServiceClass").count() != 1 {
        return None;
    }
    let t = block.find("<ServiceClass")?;
    let gt = block[t..].find('>')? + t + 1;
    let close = block[gt..].find('<')? + gt;
    let out = format!("{}{class}{}{}", &xml[..start + gt], &block[close..], &xml[end..]);
    // read back: the value is in place and the consists are the same
    let list = parse_scenario_consists(&out);
    let (a, b) = consist_span(&out, consist)?;
    let stored = element(&out[a..b], "ServiceClass", 0).map(|(t, _)| t.trim().to_string());
    (stored.as_deref() == Some(class.to_string().as_str()) && list.len() == parse_scenario_consists(xml).len()).then_some(out)
}

pub(crate) fn consist_span(xml: &str, n: usize) -> Option<(usize, usize)> {
    let mut pos = 0;
    let mut k = 0;
    while let Some(i) = xml[pos..].find("<cConsist") {
        let start = pos + i;
        if !matches!(xml.as_bytes().get(start + 9), Some(b' ' | b'>')) {
            pos = start + 9;
            continue;
        }
        let end = xml[start..].find("</cConsist>").map(|e| start + e + "</cConsist>".len())?;
        k += 1;
        if k == n {
            return Some((start, end));
        }
        pos = end;
    }
    None
}

/// The whole `<cConsist ...>...</cConsist>` of consist `n` (1-based): what [`transfer_consist`] takes over.
pub fn consist_block(xml: &str, n: usize) -> Option<String> {
    consist_span(xml, n).map(|(a, b)| xml[a..b].to_string())
}

/// The converted XML of the `Scenario.bin` of scenario `folder` (loose or in an `.ap`), converted in `work`.
pub fn read_scenario_xml(route_dir: &Path, folder: &str, serz: &Path, work: &Path) -> Result<String> {
    let bytes = read_scenario_bin(route_dir, folder)?;
    fs::create_dir_all(work)?;
    let source = work.join("Scenario.bin");
    fs::write(&source, bytes)?;
    crate::editor::open_document(&source, serz, work)
}

/// "Transfer Selected Consist": replaces consist
/// `n1` (1-based) of scenario text `xml1` by consist `n2` of `xml2` verbatim (`left1 + block2 + right1`). The second
/// scenario is not modified. d:ids are not renumbered .
pub fn transfer_consist(xml1: &str, n1: usize, xml2: &str, n2: usize) -> Option<String> {
    let (a, b) = consist_span(xml1, n1)?;
    let (c, d) = consist_span(xml2, n2)?;
    Some(format!("{}{}{}", &xml1[..a], &xml2[c..d], &xml1[b..]))
}

#[cfg(test)]
mod transfer_tests {
    use super::*;
    #[test]
    fn replaces_one_block() {
        let a = "<r><cConsist d:id=\"1\">A1</cConsist><cConsist d:id=\"2\">A2</cConsist></r>";
        let b = "<r><cConsist d:id=\"9\">B1</cConsist></r>";
        assert_eq!(transfer_consist(a, 2, b, 1).unwrap(), "<r><cConsist d:id=\"1\">A1</cConsist><cConsist d:id=\"9\">B1</cConsist></r>");
        assert!(transfer_consist(a, 3, b, 1).is_none());
    }
}

/// "Duplicate Item" (base_dup/after_dup, vehicle 3 of 4 selected): inserts a verbatim copy
/// of vehicle `vehicle` of consist `consist` (both 1-based) directly after it; only `<UniqueNumber>` differs (+3 in the
/// sample; here the next free number in steps of 3). d:ids, positions and `InitialRV` stay as they are.
/// The insert position "after the selected vehicle" vs "before the last" is not separable from the single sample.
pub fn duplicate_vehicle(xml: &str, consist: usize, vehicle: usize) -> Option<String> {
    let mut pos = 0;
    let mut k = 0;
    while let Some(i) = xml[pos..].find("<cConsist") {
        let start = pos + i;
        if !matches!(xml.as_bytes().get(start + 9), Some(b' ' | b'>')) {
            pos = start + 9;
            continue;
        }
        let end = xml[start..].find("</cConsist>").map(|e| start + e)?;
        k += 1;
        if k == consist {
            let block = &xml[start..end];
            let mut at = 0;
            let mut v = 0;
            while let Some(j) = block[at..].find("<cOwnedEntity") {
                let es = at + j;
                let ee = block[es..].find("</cOwnedEntity>").map(|e| es + e + "</cOwnedEntity>".len())?;
                v += 1;
                if v == vehicle {
                    let ent = &block[es..ee];
                    let sep_start = block[..es].rfind('>').map(|p| p + 1).unwrap_or(es);
                    let sep = &block[sep_start..es];
                    let u = ent.find("<UniqueNumber")?;
                    let gt = ent[u..].find('>')? + u + 1;
                    let close = ent[gt..].find('<')? + gt;
                    let text = ent[gt..close].trim();
                    let n = match text.parse::<u64>() {
                        Ok(old) => {
                            let mut n = old + 3;
                            while xml.contains(&format!(">{n}</UniqueNumber>")) {
                                n += 3;
                            }
                            n.to_string()
                        }
                        // a GUID or a text: a number of the same kind that is free
                        Err(_) => crate::vehicle_swap::fresh_number(xml, text, &mut crate::vehicle_swap::random_source()),
                    };
                    let copy = format!("{}{}{}", &ent[..gt], n, &ent[close..]);
                    let abs_end = start + ee;
                    let mut out = format!("{}{}{}{}", &xml[..abs_end], sep, copy, &xml[abs_end..]);
                    // a locomotive copied in front of the driven one: the driven one is now one further back
                    if let (Ok(Some(k)), Some((s, e))) = (engine_ordinal(block, vehicle), tag_text(block, "DriverEngineIndex")) {
                        if let Ok(driven) = block[s..e].trim().parse::<usize>() {
                            if k < driven {
                                let (a, b) = consist_span(&out, consist)?;
                                let (s, e) = tag_text(&out[a..b], "DriverEngineIndex")?;
                                out.replace_range(a + s..a + e, &(driven + 1).to_string());
                            }
                        }
                    }
                    return Some(out);
                }
                at = ee;
            }
            return None;
        }
        pos = end;
    }
    None
}

fn vb_val(s: &str) -> f64 {
    let t = s.trim();
    let end = t.char_indices().find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+')))).map(|(i, _)| i).unwrap_or(t.len());
    t[..end].parse().unwrap_or(0.0)
}

fn set_tag_text(s: &str, tag: &str, value: &str) -> Option<String> {
    let open = format!("<{tag}");
    let mut from = 0;
    loop {
        let at = from + s[from..].find(&open)?;
        let after = at + open.len();
        if !matches!(s.as_bytes().get(after), Some(b' ' | b'>')) {
            from = after;
            continue;
        }
        let gt = s[after..].find('>')? + after + 1;
        let end = s[gt..].find('<')? + gt;
        return Some(format!("{}{}{}", &s[..gt], value, &s[end..]));
    }
}

/// "Change Start Time": `hhmm` must have 4 characters
/// and `Val <= 2400`; the first `<StartTime>` after `</ServiceName>` of consist `consist` (1-based) becomes
/// `h*3600+m*60` written as an integer text with `d:alt_encoding` recomputed (reference st1b: 0615 -> `22500`; only this line changed). `None` for invalid input or a missing consist/tag.
pub fn set_consist_start_time(xml: &str, consist: usize, hhmm: &str) -> Option<String> {
    if hhmm.chars().count() != 4 || vb_val(hhmm) > 2400.0 {
        return None;
    }
    let chars: Vec<char> = hhmm.chars().collect();
    let h = vb_val(&chars[..2].iter().collect::<String>());
    let m = vb_val(&chars[2..].iter().collect::<String>());
    set_consist_start_secs(xml, consist, (h * 3600.0 + m * 60.0) as i64)
}

/// [`set_consist_start_time`] with the time in seconds after midnight (not negative; a train after midnight may
/// exceed 24 h).
pub fn set_consist_start_secs(xml: &str, consist: usize, secs: i64) -> Option<String> {
    if secs < 0 {
        return None;
    }
    let sec = secs as f32;
    let (a, b) = consist_span(xml, consist)?;
    let block = &xml[a..b];
    let sn = block.find("</ServiceName>")?;
    let tail = &block[sn..];
    let t = tail.find("<StartTime")?;
    let gt = tail[t..].find('>')? + t + 1;
    let close = tail[gt..].find('<')? + gt;
    let tag = encode_alt(&tail[t..gt], sec);
    let new_tail = format!("{}{}{}{}", &tail[..t], tag, sec as i64, &tail[close..]);
    Some(format!("{}{}{}{}", &xml[..a], &block[..sn], new_tail, &xml[b..]))
}

/// "Change number": for each vehicle in `vehicles` (1-based, in
/// list order) of consist `consist` the `<UniqueNumber>` text becomes the current text `t`; afterwards `t` keeps its
/// prefix (all but the last 3 chars) and gets a fresh 3-digit zero-padded `rnd()` suffix (the e.g. `CInt(Rnd*999+2)`).
/// Empty `t` or `t` shorter than 3 characters: `None` (a run-time error would occur otherwise).
pub fn change_unique_numbers(xml: &str, consist: usize, vehicles: &[usize], text: &str, mut rnd: impl FnMut() -> u32) -> Option<String> {
    if text.chars().count() < 3 {
        return None;
    }
    let mut out = xml.to_string();
    let mut t = text.to_string();
    for &v in vehicles {
        let (a, b) = consist_span(&out, consist)?;
        let block = &out[a..b];
        let mut at = 0;
        let mut k = 0;
        let mut found = None;
        while let Some(j) = block[at..].find("<cOwnedEntity") {
            let es = at + j;
            let ee = block[es..].find("</cOwnedEntity>").map(|e| es + e)?;
            k += 1;
            if k == v {
                found = Some((es, ee));
                break;
            }
            at = ee;
        }
        let (es, ee) = found?;
        let new_ent = set_tag_text(&block[es..ee], "UniqueNumber", &t)?;
        out = format!("{}{}{}{}", &out[..a + es], new_ent, &out[a + ee..], "");
        let keep: String = t.chars().take(t.chars().count() - 3).collect();
        t = format!("{keep}{:03}", rnd());
    }
    Some(out)
}

#[cfg(test)]
mod start_number_tests {
    use super::*;
    const X: &str = "<r><cConsist d:id=\"1\"><ServiceName>s</ServiceName><StartTime d:type=\"sFloat32\">0</StartTime><StartSpeed>0</StartSpeed><cOwnedEntity><UniqueNumber>1</UniqueNumber></cOwnedEntity><cOwnedEntity><UniqueNumber>2</UniqueNumber></cOwnedEntity></cConsist></r>";
    #[test]
    fn start_time() {
        let y = set_consist_start_time(X, 1, "0615").unwrap();
        assert!(y.contains(">22500</StartTime>"));
        assert!(set_consist_start_time(X, 1, "615").is_none() && set_consist_start_time(X, 1, "2401").is_none());
    }
    #[test]
    fn numbers() {
        let y = change_unique_numbers(X, 1, &[1, 2], "AB123", || 7).unwrap();
        assert!(y.contains(">AB123</UniqueNumber>") && y.contains(">AB007</UniqueNumber>"));
        assert!(change_unique_numbers(X, 1, &[1], "AB", || 7).is_none());
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Player consist, single vehicle delete, loading, saved consists.

/// Text range (inside the tags) of the first `<tag ...>text</tag>` in `block`, if the text is `0` or `1`.
pub(crate) fn bool_tag(block: &str, tag: &str) -> Option<(usize, usize)> {
    let (s, e) = tag_text(block, &tag.to_string())?;
    matches!(block[s..e].trim(), "0" | "1").then_some((s, e))
}

/// The `cDriver` body range of a consist block (absolute inside `block`), or `None` for a consist without driver.
pub(crate) fn driver_range(block: &str) -> Option<(usize, usize)> {
    let (d, _) = element(block, "Driver", 0)?;
    if !d.contains("<cDriver") {
        return None;
    }
    let (body, _) = element(block, "cDriver", 0)?;
    let s = body.as_ptr() as usize - block.as_ptr() as usize;
    Some((s, s + body.len()))
}

/// Why [`set_player_consist`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerRefusal {
    /// There is no such consist.
    NoConsist,
    /// The consist has no driver (a loose consist).
    NoDriver,
    /// Its driver has no `<PlayerDriver>` flag.
    NoFlag,
    /// The consist has no locomotive (no `cEngine` vehicle).
    NoEngine,
    /// It already is the player's consist (and the only one).
    AlreadyPlayer,
    /// A `<PlayerControlled>` field outside the driver: where it belongs is unclear, so nothing is changed.
    Unclear,
}

/// "Drive it": makes consist `consist` (1-based) the player's. In every consist with a driver the `<PlayerDriver>`
/// flag becomes 1 for the chosen consist and 0 for all others; a `<PlayerControlled>` flag in the same driver (the
/// original's routine names both fields) follows it. Nothing else changes (`FrontEndDriverList` of
/// `ScenarioProperties.xml`, `DriverEngineIndex`, timetables and orders stay as they are).
/// Returns the new XML and the consists that were the player's before.
pub fn set_player_consist(xml: &str, consist: usize) -> std::result::Result<(String, Vec<usize>), PlayerRefusal> {
    player_consist(xml, consist, true)
}

/// [`set_player_consist`]; without `need_engine` the caller checks for the locomotive once all changes are written.
pub(crate) fn player_consist(xml: &str, consist: usize, need_engine: bool) -> std::result::Result<(String, Vec<usize>), PlayerRefusal> {
    let list = parse_scenario_consists(xml);
    let target = list.iter().find(|c| c.index == consist).ok_or(PlayerRefusal::NoConsist)?;
    if !target.has_driver {
        return Err(PlayerRefusal::NoDriver);
    }
    if need_engine && !target.vehicles.iter().any(|v| v.kind == VehicleKind::Engine) {
        return Err(PlayerRefusal::NoEngine);
    }
    let previous: Vec<usize> = list.iter().filter(|c| c.is_player && c.index != consist).map(|c| c.index).collect();
    if target.is_player && previous.is_empty() {
        return Err(PlayerRefusal::AlreadyPlayer);
    }
    // (absolute range, new text), collected first and applied from the end
    let mut edits: Vec<(usize, usize, &str)> = Vec::new();
    let mut k = 1;
    while let Some((a, b)) = consist_span(xml, k) {
        let block = &xml[a..b];
        let inside = driver_range(block).map(|(ds, de)| block[ds..de].matches("<PlayerControlled").count()).unwrap_or(0);
        if block.matches("<PlayerControlled").count() != inside {
            return Err(PlayerRefusal::Unclear);
        }
        if let Some((ds, de)) = driver_range(block) {
            let driver = &block[ds..de];
            let want = if k == consist { "1" } else { "0" };
            match bool_tag(driver, "PlayerDriver") {
                Some((s, e)) => {
                    edits.push((a + ds + s, a + ds + e, want));
                    if let Some((s, e)) = bool_tag(driver, "PlayerControlled") {
                        edits.push((a + ds + s, a + ds + e, want));
                    }
                }
                None if k == consist => return Err(PlayerRefusal::NoFlag),
                None => {}
            }
        }
        k += 1;
    }
    edits.sort_by_key(|e| e.0);
    let mut out = xml.to_string();
    for (s, e, t) in edits.into_iter().rev() {
        out.replace_range(s..e, t);
    }
    // the result must have exactly the chosen consist as the player's, with the same vehicles everywhere
    let after = parse_scenario_consists(&out);
    let players: Vec<usize> = after.iter().filter(|c| c.is_player).map(|c| c.index).collect();
    if players != [consist] || after.len() != list.len() {
        return Err(PlayerRefusal::NoFlag);
    }
    Ok((out, previous))
}

fn invalid_folder(folder: &str) -> bool {
    folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".."
}

fn io_err(m: &str) -> crate::error::Error {
    crate::error::Error::Io(std::io::Error::other(m.to_string()))
}

/// [`set_player_consist`] on the loose `Scenario.bin` of `folder` (one-time `.bak`, read back, `.MD5` deleted; see
/// `scenario_props::edit_scenario_in`). The outer error is a failed read or write; the inner one a refusal (nothing
/// written). `Ok(Ok(previous))` lists the consists that were the player's before.
pub fn set_player_consist_in(route_dir: &Path, folder: &str, consist: usize, serz: &Path, work: &Path) -> Result<std::result::Result<Vec<usize>, PlayerRefusal>> {
    let outcome = std::cell::Cell::new(Err(PlayerRefusal::NoConsist));
    crate::scenario_props::edit_scenario_in(route_dir, folder, serz, work, |x| match set_player_consist(x, consist) {
        Ok((out, prev)) => {
            outcome.set(Ok(prev));
            Some(out)
        }
        Err(r) => {
            outcome.set(Err(r));
            None
        }
    })?;
    Ok(outcome.into_inner())
}

/// Why [`delete_vehicle`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VehicleDeleteRefusal {
    /// No such consist or vehicle.
    NotFound,
    /// The vehicle at that place has another blueprint than expected (the scenario changed in the meantime).
    Mismatch,
    /// The locomotive the player drives (`<DriverEngineIndex>` names it): another one has to be the driven one first.
    DrivenEngine,
    /// The only locomotive of a train the computer drives: delete the whole consist instead.
    OnlyEngine,
    /// The last vehicle of a consist with a driver: delete the whole consist instead.
    LastOfDriven,
    /// A locomotive of the player's consist whose `<DriverEngineIndex>` is missing, there more than once, no number
    /// or out of range: which locomotive is driven is not known, so none is removed.
    UnclearIndex,
}

/// "Delete item": removes vehicle `vehicle` (1-based, as [`ScenarioVehicle::pos`]) from consist `consist`, with the
/// indentation and line break in front of it. `expect` is the blueprint the vehicle must have (checked
/// case-insensitively).
///
/// The consist's `<DriverEngineIndex>` counts locomotives only (`cEngine`, from 0, front to back; see
/// [`set_driven_engine`]), so a wagon or tender never moves it. In the player's consist the driven locomotive is
/// refused. In a computer-driven consist any locomotive but the only one goes; the index then stays on a remaining one.
/// In both, removing a locomotive in front of the driven one lowers the index by 1 in the same write. Nothing else is adjusted: the numbers in the driver's `InitialRV`, orders
/// naming the vehicle number (`RailVehicleNumber`), positions and d:ids stay as they are.
/// Returns the new XML and whether the consist is now empty (only possible for a consist without driver).
pub fn delete_vehicle(xml: &str, consist: usize, vehicle: usize, expect: Option<&BlueprintRef>) -> std::result::Result<(String, bool), VehicleDeleteRefusal> {
    let list = parse_scenario_consists(xml);
    let c = list.iter().find(|c| c.index == consist).ok_or(VehicleDeleteRefusal::NotFound)?;
    let v = c.vehicles.iter().find(|v| v.pos == vehicle).ok_or(VehicleDeleteRefusal::NotFound)?;
    if let Some(e) = expect {
        if crate::assets::normalize(&e.path()) != crate::assets::normalize(&v.blueprint.path()) {
            return Err(VehicleDeleteRefusal::Mismatch);
        }
    }
    if c.has_driver && c.vehicles.len() <= 1 {
        return Err(VehicleDeleteRefusal::LastOfDriven);
    }
    let (ca, cb) = consist_span(xml, consist).ok_or(VehicleDeleteRefusal::NotFound)?;
    // the new DriverEngineIndex (absolute range, value), if a locomotive in front of the driven one goes
    let mut index_edit: Option<(usize, usize, usize)> = None;
    if c.has_driver && !c.is_player && v.kind == VehicleKind::Engine {
        let engines = c.vehicles.iter().filter(|x| x.kind == VehicleKind::Engine).count();
        if engines <= 1 {
            return Err(VehicleDeleteRefusal::OnlyEngine);
        }
        let k = c.vehicles.iter().filter(|x| x.kind == VehicleKind::Engine && x.pos < vehicle).count();
        let block = &xml[ca..cb];
        if let Some((s, e)) = tag_text(block, "DriverEngineIndex") {
            if let Ok(n) = block[s..e].trim().parse::<usize>() {
                let new = if k < n { n - 1 } else { n }.min(engines - 2);
                if new != n {
                    index_edit = Some((ca + s, ca + e, new));
                }
            }
        }
    }
    if c.is_player && v.kind == VehicleKind::Engine {
        let block = &xml[ca..cb];
        let unclear = VehicleDeleteRefusal::UnclearIndex;
        let k = engine_ordinal(block, vehicle).map_err(|_| VehicleDeleteRefusal::NotFound)?.ok_or(unclear)?;
        let engines = c.vehicles.iter().filter(|x| x.kind == VehicleKind::Engine).count();
        if k != c.vehicles.iter().filter(|x| x.kind == VehicleKind::Engine && x.pos < vehicle).count() || block.matches("<DriverEngineIndex").count() != 1 {
            return Err(unclear);
        }
        let (s, e) = tag_text(block, "DriverEngineIndex").ok_or(unclear)?;
        let n = block[s..e].trim().parse::<usize>().map_err(|_| unclear)?;
        if n >= engines {
            return Err(unclear);
        }
        match k.cmp(&n) {
            std::cmp::Ordering::Equal => return Err(VehicleDeleteRefusal::DrivenEngine),
            std::cmp::Ordering::Less => index_edit = Some((ca + s, ca + e, n - 1)),
            std::cmp::Ordering::Greater => {}
        }
    }
    let (es, ee) = entity_span(xml, consist, vehicle).ok_or(VehicleDeleteRefusal::NotFound)?;
    let end = ee + "</cOwnedEntity>".len();
    let mut keep = xml[..es].trim_end_matches([' ', '\t']);
    keep = keep.strip_suffix('\n').map(|k| k.strip_suffix('\r').unwrap_or(k)).unwrap_or(keep);
    let cut = keep.len();
    let mut out = xml.to_string();
    match index_edit {
        // the two ranges must not touch; the later one is replaced first so the earlier one stays where it was
        Some((s, e, _)) if s < end && cut < e => return Err(VehicleDeleteRefusal::UnclearIndex),
        Some((s, e, m)) if s >= end => {
            out.replace_range(s..e, &m.to_string());
            out.replace_range(cut..end, "");
        }
        Some((s, e, m)) => {
            out.replace_range(cut..end, "");
            out.replace_range(s..e, &m.to_string());
        }
        None => out.replace_range(cut..end, ""),
    }
    // check: one vehicle less in this consist, every other vehicle where it was, the lowered index in place
    let after = parse_scenario_consists(&out);
    let table = |l: &[ScenarioConsist]| l.iter().map(|c| c.vehicles.iter().map(|v| crate::assets::normalize(&v.blueprint.path())).collect::<Vec<_>>()).collect::<Vec<_>>();
    let mut want = table(&list);
    let slot = list.iter().position(|x| x.index == consist).ok_or(VehicleDeleteRefusal::NotFound)?;
    let vi = c.vehicles.iter().position(|x| x.pos == vehicle).ok_or(VehicleDeleteRefusal::NotFound)?;
    want[slot].remove(vi);
    if table(&after) != want {
        return Err(VehicleDeleteRefusal::NotFound);
    }
    if let Some((_, _, m)) = index_edit {
        let (na, nb) = consist_span(&out, consist).ok_or(VehicleDeleteRefusal::NotFound)?;
        let stored = tag_text(&out[na..nb], "DriverEngineIndex").map(|(s, e)| out[na + s..na + e].trim().to_string());
        if stored != Some(m.to_string()) {
            return Err(VehicleDeleteRefusal::NotFound);
        }
    }
    Ok((out, want[slot].is_empty()))
}

/// Removes several vehicles (consist, position, expected blueprint), given last vehicle first. All or none: the first
/// refusal is returned with its consist and position.
pub fn delete_vehicles(xml: &str, vehicles: &[(usize, usize, BlueprintRef)]) -> std::result::Result<String, (VehicleDeleteRefusal, usize, usize)> {
    let mut out = xml.to_string();
    for (consist, pos, bp) in vehicles {
        out = delete_vehicle(&out, *consist, *pos, Some(bp)).map_err(|why| (why, *consist, *pos))?.0;
    }
    Ok(out)
}

/// Brings the vehicles of consist `consist` into a new order: `order[k]` is the present position (from 1) of the
/// vehicle that is to be at k + 1. The places on the track (`<Followers>`, `<cPosOri>`) stay with the positions, so the
/// train stands where it stood; the driver's `InitialRV` numbers move with their vehicles and the driven locomotive
/// stays the driven one. `None`: `order` does not name every vehicle once.
pub fn reorder_vehicles(xml: &str, consist: usize, order: &[usize]) -> Option<String> {
    let spans: Vec<(usize, usize)> = (1..).map_while(|p| entity_span(xml, consist, p)).collect();
    let mut all: Vec<usize> = order.to_vec();
    all.sort_unstable();
    if all != (1..=spans.len()).collect::<Vec<_>>() {
        return None;
    }
    const PLACE: [&str; 2] = ["Followers", "cPosOri"];
    let place = |ent: &str, tag: &str| {
        let a = ent.find(&format!("<{tag}>")).or_else(|| ent.find(&format!("<{tag} ")))?;
        let close = format!("</{tag}>");
        Some((a, a + ent[a..].find(&close)? + close.len()))
    };
    let mut out = xml.to_string();
    for (slot, &from) in order.iter().enumerate().rev() {
        let (a, b) = spans[slot];
        let (c, d) = spans[from - 1];
        let mut ent = xml[c..d].to_string();
        for tag in PLACE {
            if let (Some((s, e)), Some((x, y))) = (place(&ent, tag), place(&xml[a..b], tag)) {
                ent.replace_range(s..e, &xml[a + x..a + y]);
            }
        }
        out.replace_range(a..b, &ent);
    }
    let (ca, cb) = consist_span(&out, consist)?;
    // the numbers of the driver's list, when it names each vehicle
    if let Some((s, e)) = place(&out[ca..cb], "InitialRV") {
        let list = out[ca + s..ca + e].to_string();
        let mut items = Vec::new();
        let mut at = 0;
        while let Some(i) = list[at..].find("<e ").or_else(|| list[at..].find("<e>")) {
            let es = at + i;
            let ee = es + list[es..].find("</e>")? + 4;
            items.push((es, ee));
            at = ee;
        }
        if items.len() == order.len() {
            let mut new = list.clone();
            for (slot, &from) in order.iter().enumerate().rev() {
                new.replace_range(items[slot].0..items[slot].1, &list[items[from - 1].0..items[from - 1].1]);
            }
            out.replace_range(ca + s..ca + e, &new);
        }
    }
    // `<DriverEngineIndex>` counts locomotives from the front: find the driven one at its new place
    let engine = |x: &str, p: usize| entity_span(x, consist, p).is_some_and(|(a, b)| VehicleKind::of_entity(&x[a..b]) == VehicleKind::Engine);
    let (ca, cb) = consist_span(&out, consist)?;
    if let Some((s, e)) = tag_text(&out[ca..cb], "DriverEngineIndex") {
        if let Some(old) = out[ca + s..ca + e].trim().parse::<usize>().ok().and_then(|k| (1..=spans.len()).filter(|p| engine(xml, *p)).nth(k)) {
            let now = order.iter().position(|p| *p == old)? + 1;
            let index = (1..now).filter(|p| engine(&out, *p)).count();
            out.replace_range(ca + s..ca + e, &index.to_string());
        }
    }
    Some(out)
}

/// Writes the marks of one scenario into its XML: first everything that keeps the vehicles in place (flip, number,
/// load, driven loco), then copies and deletions from the last vehicle to the first, so that the positions of the
/// others stay valid. All or none: the first vehicle that cannot be changed is returned. A state the vehicle already
/// has is no error.
pub fn apply_marks(xml: &str, edits: &[(usize, usize, crate::swap_plan::Edit)], deletes: &[(usize, usize, BlueprintRef)]) -> std::result::Result<String, MarkRefusal> {
    apply_marks_with(xml, edits, deletes, &[])
}

/// [`apply_marks`] with what was read of the blueprints in [`crate::swap_plan::Edit::add`]. Without an entry a vehicle
/// is inserted with its blueprint only (enough for a dry run).
pub fn apply_marks_with(xml: &str, edits: &[(usize, usize, crate::swap_plan::Edit)], deletes: &[(usize, usize, BlueprintRef)], added: &[crate::vehicle_swap::NewVehicle]) -> std::result::Result<String, MarkRefusal> {
    let mut out = xml.to_string();
    let list = parse_scenario_consists(xml);
    for (consist, pos, e) in edits {
        let (c, p) = (*consist, *pos);
        let refused = |why| MarkRefusal { consist: c, pos: p, why };
        let v = list.iter().find(|x| x.index == c).and_then(|x| x.vehicles.iter().find(|v| v.pos == p)).ok_or(refused(None))?;
        if crate::assets::normalize(&v.blueprint.path()) != crate::assets::normalize(&e.old.path()) {
            return Err(refused(Some(VehicleDeleteRefusal::Mismatch)));
        }
        if e.flip {
            out = flip_vehicle(&out, c, p).ok_or(refused(None))?;
        }
        if let Some(n) = &e.number {
            out = change_unique_numbers(&out, c, &[p], n, || 0).ok_or(refused(None))?;
        }
        if let Some(on) = e.loaded {
            if let Some(x) = set_vehicle_loaded(&out, c, p, on) {
                out = x;
            }
        }
        if e.drive {
            match set_driven_engine(&out, c, p) {
                Ok(x) => out = x,
                Err(DrivenRefusal::AlreadyDriven) => {}
                Err(_) => return Err(refused(None)),
            }
        }
    }
    // inserts first, deletions after them: a train may get its new driven (or only) locomotive before the old one goes
    let inserts: Vec<(usize, usize, &crate::swap_plan::Edit)> = edits.iter().filter(|x| x.2.copies > 0 || !x.2.add.is_empty()).map(|x| (x.0, x.1, &x.2)).collect();
    let touched: std::collections::BTreeSet<usize> = inserts.iter().map(|x| x.0).chain(deletes.iter().map(|x| x.0)).collect();
    // the trains whose driver lists the number of every vehicle: the list is written anew at the end
    let listed: Vec<usize> = touched.into_iter().filter(|c| driver_numbers(xml, *c).is_some()).collect();
    // trains that get their only locomotive by an insert, without one of the new ones being chosen to drive
    let first_engine: std::collections::BTreeSet<usize> = inserts
        .iter()
        .map(|x| x.0)
        .filter(|c| crate::vehicle_swap::engine_positions(&out, *c).is_empty() && !inserts.iter().any(|x| x.0 == *c && x.2.drive_new.is_some()))
        .collect();
    let mut rnd = crate::vehicle_swap::random_source();
    let mut order = inserts.clone();
    order.sort_by_key(|x| std::cmp::Reverse((x.0, x.1)));
    for (c, p, edit) in order {
        let refused = MarkRefusal { consist: c, pos: p, why: None };
        // every insert goes directly behind `p`: the last one first, the copies (in front of them) at the end
        for (j, bp) in edit.add.iter().enumerate().rev() {
            let new = added.iter().find(|n| crate::assets::normalize(&n.blueprint.path()) == crate::assets::normalize(&bp.path())).cloned().unwrap_or_else(|| crate::vehicle_swap::NewVehicle { blueprint: bp.clone(), name: None, mass: None, info: None });
            out = crate::vehicle_swap::insert_vehicle(&out, c, p, &new, &mut rnd).ok_or(refused)?;
            // what is inserted in front of it later keeps the index on it
            if edit.flip_new.contains(&j) {
                out = flip_vehicle(&out, c, p + 1).ok_or(refused)?;
            }
            // nothing to change (already so, or no cargo) is no error
            if let Some(x) = edit.load_new.get(&j).and_then(|&on| set_vehicle_loaded(&out, c, p + 1, on)) {
                out = x;
            }
            if edit.drive_new == Some(j) {
                match set_driven_engine(&out, c, p + 1) {
                    Ok(x) => out = x,
                    Err(DrivenRefusal::AlreadyDriven) => {}
                    Err(_) => return Err(refused),
                }
            }
        }
        for _ in 0..edit.copies {
            out = duplicate_vehicle(&out, c, p).ok_or(refused)?;
        }
    }
    let mut gone = deletes.to_vec();
    gone.sort_by_key(|x| std::cmp::Reverse((x.0, x.1)));
    for (c, p, bp) in &gone {
        // what was inserted in front of the vehicle has moved it back
        let now = p + inserts.iter().filter(|x| x.0 == *c && x.1 < *p).map(|x| x.2.copies + x.2.add.len()).sum::<usize>();
        out = delete_vehicle(&out, *c, now, Some(bp)).map_err(|why| MarkRefusal { consist: *c, pos: *p, why: Some(why) })?.0;
    }
    for c in first_engine {
        let (a, b) = consist_span(&out, c).ok_or(MarkRefusal { consist: c, pos: 1, why: None })?;
        if let Some((s, e)) = tag_text(&out[a..b], "DriverEngineIndex") {
            if !crate::vehicle_swap::engine_positions(&out, c).is_empty() {
                out.replace_range(a + s..a + e, "0");
            }
        }
    }
    for c in listed {
        out = write_driver_numbers(&out, c).ok_or(MarkRefusal { consist: c, pos: 1, why: None })?;
    }
    Ok(out)
}

/// The `InitialRV` element of the driver of consist `consist` (its range in `xml`) with the ranges of its entries
/// (relative to the element), if it lists the number of every vehicle in order.
type DriverNumbers = (usize, usize, Vec<(usize, usize)>);

fn driver_numbers(xml: &str, consist: usize) -> Option<DriverNumbers> {
    let (ca, cb) = consist_span(xml, consist)?;
    let s = ca + xml[ca..cb].find("<InitialRV")?;
    let e = s + xml[s..cb].find("</InitialRV>")?;
    let list = &xml[s..e];
    let mut items = Vec::new();
    let mut at = 1;
    while let Some(i) = list[at..].find("<e ").or_else(|| list[at..].find("<e>")) {
        let es = at + i;
        let ee = es + list[es..].find("</e>")? + 4;
        items.push((es, ee));
        at = ee;
    }
    let numbers = parse_scenario_consists(xml).into_iter().find(|c| c.index == consist)?.vehicles.into_iter().map(|v| v.number);
    let entries = items.iter().map(|(a, b)| {
        let item = &list[*a..*b - 4];
        crate::scenario_fields::unescape(item.find('>').map_or("", |i| &item[i + 1..]))
    });
    (!items.is_empty() && entries.eq(numbers)).then_some((s, e, items))
}

/// Writes the numbers of the vehicles as they are now into the driver's list, laid out like its first entry. The list
/// is the one [`driver_numbers`] accepted before the vehicles changed.
fn write_driver_numbers(xml: &str, consist: usize) -> Option<String> {
    let (ca, cb) = consist_span(xml, consist)?;
    let s = ca + xml[ca..cb].find("<InitialRV")?;
    let e = s + xml[s..cb].find("</InitialRV>")?;
    let list = &xml[s..e];
    let first = list.find("<e ").or_else(|| list.find("<e>"))?;
    let open = &list[first..first + list[first..].find('>')? + 1];
    let body = list.find('>')? + 1;
    let indent = &list[body..first];
    let tail = &list[list.rfind("</e>")? + 4..];
    let numbers = parse_scenario_consists(xml).into_iter().find(|c| c.index == consist)?.vehicles;
    let entries: Vec<String> = numbers.iter().map(|v| format!("{open}{}</e>", crate::scenario_fields::escape(&v.number))).collect();
    Some(format!("{}{}{}{tail}{}", &xml[..s + body], indent, entries.join(indent), &xml[e..]))
}

/// The vehicle [`apply_marks`] could not change; `why` where a reason is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkRefusal {
    pub consist: usize,
    pub pos: usize,
    pub why: Option<VehicleDeleteRefusal>,
}

/// [`apply_marks`] on the loose `Scenario.bin` of `folder`, written once (numbered backup).
pub fn apply_marks_in(route_dir: &Path, folder: &str, edits: &[(usize, usize, crate::swap_plan::Edit)], deletes: &[(usize, usize, BlueprintRef)], serz: &Path, work: &Path) -> Result<std::result::Result<(), MarkRefusal>> {
    let outcome = std::cell::Cell::new(Ok(()));
    crate::scenario_props::edit_scenario_in(route_dir, folder, serz, work, |x| match apply_marks(x, edits, deletes) {
        Ok(out) => Some(out),
        Err(why) => {
            outcome.set(Err(why));
            None
        }
    })?;
    Ok(outcome.get())
}

/// [`delete_vehicles`] on the loose `Scenario.bin` of `folder`, written once (numbered backup).
pub fn delete_vehicles_in(route_dir: &Path, folder: &str, vehicles: &[(usize, usize, BlueprintRef)], serz: &Path, work: &Path) -> Result<std::result::Result<usize, (VehicleDeleteRefusal, usize, usize)>> {
    let outcome = std::cell::Cell::new(Ok(vehicles.len()));
    crate::scenario_props::edit_scenario_in(route_dir, folder, serz, work, |x| match delete_vehicles(x, vehicles) {
        Ok(out) => Some(out),
        Err(why) => {
            outcome.set(Err(why));
            None
        }
    })?;
    Ok(outcome.get())
}

/// [`delete_vehicle`] on the loose `Scenario.bin` of `folder` (`.bak`, read back, `.MD5` deleted). The inner result
/// is the refusal or whether the consist is now empty.
pub fn delete_vehicle_in(route_dir: &Path, folder: &str, consist: usize, vehicle: usize, expect: Option<&BlueprintRef>, serz: &Path, work: &Path) -> Result<std::result::Result<bool, VehicleDeleteRefusal>> {
    let outcome = std::cell::Cell::new(Err(VehicleDeleteRefusal::NotFound));
    crate::scenario_props::edit_scenario_in(route_dir, folder, serz, work, |x| match delete_vehicle(x, consist, vehicle, expect) {
        Ok((out, empty)) => {
            outcome.set(Ok(empty));
            Some(out)
        }
        Err(r) => {
            outcome.set(Err(r));
            None
        }
    })?;
    Ok(outcome.into_inner())
}

/// Why [`set_driven_engine`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrivenRefusal {
    /// No such consist or vehicle.
    NotFound,
    /// The consist is not the player's.
    NotPlayer,
    /// The vehicle is no locomotive (`cEngine`).
    NotEngine,
    /// The consist has no `<DriverEngineIndex>`, or more than one.
    NoIndex,
    /// This locomotive is already the driven one.
    AlreadyDriven,
}

/// The 0-based number of `cEngine` vehicles in front of vehicle `vehicle` (1-based, counted like [`entity_span`]) of
/// a consist block, if that vehicle is itself a `cEngine` inside `<RailVehicles>`. `Err(())` for no such vehicle,
/// `Ok(None)` for a vehicle that is no engine.
fn engine_ordinal(block: &str, vehicle: usize) -> std::result::Result<Option<usize>, ()> {
    let (rv, _) = element(block, "RailVehicles", 0).ok_or(())?;
    let rs = rv.as_ptr() as usize - block.as_ptr() as usize;
    let range = rs..rs + rv.len();
    let (mut at, mut k, mut engines) = (0, 0, 0);
    while let Some(j) = block[at..].find("<cOwnedEntity") {
        let es = at + j;
        let ee = block[es..].find("</cOwnedEntity>").map(|e| es + e).ok_or(())?;
        k += 1;
        at = ee;
        let engine = range.contains(&es) && VehicleKind::of_entity(&block[es..ee]) == VehicleKind::Engine;
        if k == vehicle {
            if !range.contains(&es) {
                return Err(());
            }
            return Ok(engine.then_some(engines));
        }
        if engine {
            engines += 1;
        }
    }
    Err(())
}

/// "Drive this loco": makes vehicle `vehicle` (1-based, as [`ScenarioVehicle::pos`]) of the player's consist
/// `consist` the locomotive the player drives. Stored is the consist's `<DriverEngineIndex>` (a sibling of `<Driver>`
/// in `cConsist`): checked over 1459 installed scenarios (20228 drivers), it is the 0-based number among the
/// consist's `cEngine` vehicles in consist order, wagons and tenders not counted (e.g. 1 in loco–wagon–loco for the
/// rear loco). Counted from the front: in double-headed trains the driven loco is the outer one, and the stored value
/// was 0 for locos in front of the wagons (player 14 of 14, AI 251 of 255) and engines−1 for locos behind them (player
/// 10 of 10, AI 294 of 300). 9 drivers in 5 scenarios held a value out of range. Only that number changes; the value
/// it had before is overwritten even if it was out of range.
pub fn set_driven_engine(xml: &str, consist: usize, vehicle: usize) -> std::result::Result<String, DrivenRefusal> {
    let list = parse_scenario_consists(xml);
    let c = list.iter().find(|c| c.index == consist).ok_or(DrivenRefusal::NotFound)?;
    if !c.is_player {
        return Err(DrivenRefusal::NotPlayer);
    }
    let (ca, cb) = consist_span(xml, consist).ok_or(DrivenRefusal::NotFound)?;
    let block = &xml[ca..cb];
    let n = engine_ordinal(block, vehicle).map_err(|_| DrivenRefusal::NotFound)?.ok_or(DrivenRefusal::NotEngine)?;
    if block.matches("<DriverEngineIndex").count() != 1 {
        return Err(DrivenRefusal::NoIndex);
    }
    let (s, e) = tag_text(block, "DriverEngineIndex").ok_or(DrivenRefusal::NoIndex)?;
    let old = block[s..e].trim().parse::<i64>().map_err(|_| DrivenRefusal::NoIndex)?;
    if old == n as i64 {
        return Err(DrivenRefusal::AlreadyDriven);
    }
    let out = format!("{}{n}{}", &xml[..ca + s], &xml[ca + e..]);
    // check: same consists and vehicles, the new number in place
    let after = parse_scenario_consists(&out);
    let table = |l: &[ScenarioConsist]| l.iter().map(|c| (c.is_player, c.vehicles.iter().map(|v| (crate::assets::normalize(&v.blueprint.path()), v.kind)).collect::<Vec<_>>())).collect::<Vec<_>>();
    let (na, nb) = consist_span(&out, consist).ok_or(DrivenRefusal::NotFound)?;
    let stored = tag_text(&out[na..nb], "DriverEngineIndex").map(|(s, e)| out[na + s..na + e].to_string());
    if table(&after) != table(&list) || stored.as_deref() != Some(n.to_string().as_str()) {
        return Err(DrivenRefusal::NotFound);
    }
    Ok(out)
}

/// [`set_driven_engine`] on the loose `Scenario.bin` of `folder` (one-time `.bak`, read back, `.MD5` deleted). The
/// inner error is a refusal (nothing written).
pub fn set_driven_engine_in(route_dir: &Path, folder: &str, consist: usize, vehicle: usize, serz: &Path, work: &Path) -> Result<std::result::Result<(), DrivenRefusal>> {
    let outcome = std::cell::Cell::new(Err(DrivenRefusal::NotFound));
    crate::scenario_props::edit_scenario_in(route_dir, folder, serz, work, |x| match set_driven_engine(x, consist, vehicle) {
        Ok(out) => {
            outcome.set(Ok(()));
            Some(out)
        }
        Err(r) => {
            outcome.set(Err(r));
            None
        }
    })?;
    Ok(outcome.into_inner())
}

/// [`load_wagons`] on the loose `Scenario.bin` of `folder` (one-time `.bak`, read back, `.MD5` deleted). Returns the
/// number of cargo components set to loaded (0: nothing written).
pub fn load_wagons_in(route_dir: &Path, folder: &str, serz: &Path, work: &Path) -> Result<usize> {
    let count = std::cell::Cell::new(0);
    crate::scenario_props::edit_scenario_in(route_dir, folder, serz, work, |x| {
        let (out, n) = load_wagons(x);
        count.set(n);
        (n > 0).then_some(out)
    })?;
    Ok(count.get())
}

/// [`set_vehicle_loaded`] on the loose `Scenario.bin` of `folder` (one-time `.bak`, read back, `.MD5` deleted).
/// `Ok(false)`: nothing written (no such vehicle, no cargo, or already in that state).
pub fn set_vehicle_loaded_in(route_dir: &Path, folder: &str, consist: usize, vehicle: usize, loaded: bool, serz: &Path, work: &Path) -> Result<bool> {
    crate::scenario_props::edit_scenario_in(route_dir, folder, serz, work, |x| set_vehicle_loaded(x, consist, vehicle, loaded))
}

/// First line of a saved consist file.
pub const SAVED_CONSIST_HEADER: &str = "# saved consist v1";

/// A consist saved to a text file: a header line (`SAVED_CONSIST_HEADER`, then tab-separated `route=`, `name=`,
/// `vehicles=`) followed by the consist's `<cConsist ...>...</cConsist>` text, verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedConsist {
    pub name: String,
    /// Folder name (id) of the route the consist comes from: its position belongs to that route's track.
    pub route: String,
    pub vehicles: usize,
    pub fragment: String,
}

/// Why a consist cannot be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveRefusal {
    NoConsist,
    /// Only consists without driver are saved: the driver carries timetable and orders of its own scenario.
    HasDriver,
    Empty,
}

fn header_value(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

/// The text of a saved consist file for consist `consist` (1-based) of `xml`. Only consists without driver (loose
/// consists) are saved, like the original "Save Selected Loose Consist".
pub fn saved_consist_text(xml: &str, consist: usize, name: &str, route: &str) -> std::result::Result<String, SaveRefusal> {
    let c = parse_scenario_consists(xml).into_iter().find(|c| c.index == consist).ok_or(SaveRefusal::NoConsist)?;
    if c.has_driver {
        return Err(SaveRefusal::HasDriver);
    }
    if c.vehicles.is_empty() {
        return Err(SaveRefusal::Empty);
    }
    let (a, b) = consist_span(xml, consist).ok_or(SaveRefusal::NoConsist)?;
    Ok(format!("{SAVED_CONSIST_HEADER}\troute={}\tname={}\tvehicles={}\n{}\n", header_value(route), header_value(name), c.vehicles.len(), &xml[a..b]))
}

/// Reads a saved consist file; `None` unless it has the header and exactly one loose consist with vehicles.
pub fn parse_saved_consist(text: &str) -> Option<SavedConsist> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (head, rest) = text.split_once('\n')?;
    let mut fields = head.trim_end_matches('\r').split('\t');
    if fields.next()? != SAVED_CONSIST_HEADER {
        return None;
    }
    let (mut route, mut name) = (String::new(), String::new());
    for f in fields {
        match f.split_once('=') {
            Some(("route", v)) => route = v.to_string(),
            Some(("name", v)) => name = v.to_string(),
            _ => {}
        }
    }
    let fragment = rest.trim().to_string();
    if !fragment.starts_with("<cConsist") || !fragment.ends_with("</cConsist>") {
        return None;
    }
    let list = parse_scenario_consists(&fragment);
    match list.as_slice() {
        [c] if !c.has_driver && !c.vehicles.is_empty() => Some(SavedConsist { name, route, vehicles: c.vehicles.len(), fragment }),
        _ => None,
    }
}

/// File name for a saved consist called `name`: characters not allowed in Windows file names become `_`, plus
/// `.txt`. `None` for an empty name.
pub fn saved_consist_file_name(name: &str) -> Option<String> {
    let clean: String = name.trim().chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim_matches(['.', ' ']).to_string();
    (!clean.is_empty()).then(|| format!("{clean}.txt"))
}

/// Writes a saved consist file `text` named after `name` into `dir` (created if needed). An existing file is only
/// replaced with `overwrite`. Returns the path.
pub fn write_saved_consist(dir: &Path, name: &str, text: &str, overwrite: bool) -> Result<std::path::PathBuf> {
    let file = dir.join(saved_consist_file_name(name).ok_or_else(|| io_err("leerer Name"))?);
    if file.exists() && !overwrite {
        return Err(io_err("Datei gibt es schon"));
    }
    fs::create_dir_all(dir)?;
    fs::write(&file, text)?;
    if fs::read_to_string(&file)? != text {
        return Err(io_err("Datei liest sich anders zurück"));
    }
    Ok(file)
}

/// The saved consists in `dir` (files that do not parse are left out), sorted by name.
pub fn list_saved_consists(dir: &Path) -> Vec<(std::path::PathBuf, SavedConsist)> {
    let mut out: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("txt")))
        .filter_map(|p| Some((p.clone(), parse_saved_consist(&fs::read_to_string(&p).ok()?)?)))
        .collect();
    out.sort_by_key(|(_, s)| s.name.to_lowercase());
    out
}

/// Deletes saved consist file `file`, which must lie directly in `dir`.
pub fn delete_saved_consist(dir: &Path, file: &Path) -> Result<()> {
    let inside = file.parent().zip(fs::canonicalize(dir).ok()).is_some_and(|(p, d)| fs::canonicalize(p).ok() == Some(d));
    if !inside || !file.extension().is_some_and(|x| x.eq_ignore_ascii_case("txt")) {
        return Err(io_err("Datei liegt nicht im Ordner der gespeicherten Consists"));
    }
    Ok(fs::remove_file(file)?)
}

/// Provider/product of every blueprint id (vehicle and reskin) in `xml`, distinct.
pub fn blueprint_sets(xml: &str) -> Vec<(String, String)> {
    const OPEN: &str = "<iBlueprintLibrary-cAbsoluteBlueprintID>";
    const CLOSE: &str = "</iBlueprintLibrary-cAbsoluteBlueprintID>";
    let mut out: Vec<(String, String)> = Vec::new();
    let mut at = 0;
    while let Some(i) = xml[at..].find(OPEN) {
        let a = at + i;
        let Some(c) = xml[a..].find(CLOSE).map(|c| a + c + CLOSE.len()) else { break };
        for bp in extract_blueprints(&xml[a..c]).unwrap_or_default() {
            let key = (bp.provider.clone(), bp.product.clone());
            if !bp.provider.is_empty() && !out.iter().any(|(p, q)| p.eq_ignore_ascii_case(&key.0) && q.eq_ignore_ascii_case(&key.1)) {
                out.push(key);
            }
        }
        at = c;
    }
    out
}

/// Result of [`insert_consist`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inserted {
    pub xml: String,
    /// d:ids of the fragment that were already used in the scenario and got a fresh number.
    pub renumbered: usize,
}

/// Inserts a saved loose consist (`fragment`, a whole `<cConsist ...>...</cConsist>`) as a new consist after the last
/// one, in the same layout (inside its own `<Record>` when the last consist has one). The fragment is copied
/// verbatim, except that d:ids already used in the scenario get fresh numbers. Its position on the track, wagon
/// numbers and everything else stay as saved. `None` if the fragment is no loose consist with vehicles or the scenario
/// has no consist to put it after.
pub fn insert_consist(xml: &str, fragment: &str) -> Option<Inserted> {
    let frag_list = parse_scenario_consists(fragment);
    let [fc] = frag_list.as_slice() else { return None };
    if fc.has_driver || fc.vehicles.is_empty() || !fragment.trim_start().starts_with("<cConsist") {
        return None;
    }
    let before = parse_scenario_consists(xml);
    let (a, b) = consist_span(xml, before.len().max(1))?;
    // fresh numbers for d:ids the scenario already uses
    let mut used = crate::swap_fixup::used_ids(xml);
    used.extend(crate::swap_fixup::used_ids(fragment));
    let taken = crate::swap_fixup::used_ids(xml);
    let mut frag = String::with_capacity(fragment.len());
    let (mut at, mut renumbered) = (0, 0);
    let mut next = 100_000_000u64;
    while let Some(i) = fragment[at..].find("d:id=\"") {
        let s = at + i + 6;
        let e = fragment[s..].find('"').map(|q| s + q)?;
        frag.push_str(&fragment[at..s]);
        match fragment[s..e].parse::<u64>() {
            Ok(id) if taken.contains(&id) => {
                while used.contains(&next) {
                    next += 1;
                }
                used.insert(next);
                frag.push_str(&next.to_string());
                renumbered += 1;
            }
            _ => frag.push_str(&fragment[s..e]),
        }
        at = e;
    }
    frag.push_str(&fragment[at..]);
    let frag = frag.trim();
    // layout of the last consist: own record or a plain list entry
    let lead = xml[..a].trim_end_matches([' ', '\t', '\r', '\n']);
    let tail = xml[b..].trim_start_matches([' ', '\t', '\r', '\n']);
    let (start, end, text) = if lead.ends_with("<Record>") && tail.starts_with("</Record>") {
        let rs = lead.len() - "<Record>".len();
        let re = b + (xml[b..].len() - tail.len()) + "</Record>".len();
        (rs, re, format!("{}{}{}", &xml[rs..a], frag, &xml[b..re]))
    } else {
        (a, b, frag.to_string())
    };
    let sep_from = xml[..start].rfind('>').map(|p| p + 1).unwrap_or(start);
    let sep = &xml[sep_from..start];
    let out = format!("{}{}{}{}", &xml[..end], sep, text, &xml[end..]);
    // check: every consist as before, plus the new one at the end with the saved vehicles
    let after = parse_scenario_consists(&out);
    let sig = |c: &ScenarioConsist| signature(c);
    let ok = after.len() == before.len() + 1
        && before.iter().zip(&after).all(|(x, y)| sig(x) == sig(y))
        && after.last().is_some_and(|l| sig(l) == sig(fc) && !l.has_driver);
    ok.then(|| Inserted { xml: out, renumbered })
}

/// What [`insert_saved_consist_in`] wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InsertReport {
    /// Number of the new consist.
    pub index: usize,
    /// d:ids renumbered (see [`Inserted::renumbered`]).
    pub renumbered: usize,
    /// Entries added to `RBlueprintSetPreLoad` of `ScenarioProperties.xml`.
    pub preloads: usize,
    /// `ScenarioProperties.xml` is not loose, so its preload list could not be completed.
    pub no_props: bool,
}

/// Inserts saved consist `saved` into the loose `Scenario.bin` of scenario `folder` of `route_dir` (see
/// [`insert_consist`]) and adds every product it uses to `RBlueprintSetPreLoad` of the loose `ScenarioProperties.xml`
/// (as a vehicle swap does). Refused when the consist was saved on another route. Before anything is written the new
/// `Scenario.bin` is compiled in `work`, read back and checked; both files are then written as one change (one-time
/// `.bak` each, read back, `.MD5` deleted, both restored if a write fails).
pub fn insert_saved_consist_in(route_dir: &Path, folder: &str, saved: &SavedConsist, serz: &Path, work: &Path) -> Result<InsertReport> {
    if invalid_folder(folder) {
        return Err(io_err("ungültiger Ordnername"));
    }
    let route = route_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !route.eq_ignore_ascii_case(&saved.route) {
        return Err(io_err("der Consist wurde auf einer anderen Strecke gespeichert"));
    }
    let dir = route_dir.join("Scenarios").join(folder);
    let bin = dir.join("Scenario.bin");
    if !bin.is_file() {
        return Err(io_err("Scenario.bin liegt nicht lose im Ordner (nur in .ap)"));
    }
    let xml = crate::editor::open_document(&bin, serz, work)?;
    let ins = insert_consist(&xml, &saved.fragment).ok_or_else(|| io_err("der gespeicherte Consist passt nicht in dieses Szenario"))?;
    let (bytes, back) = crate::editor::compile_checked(&ins.xml, serz, work)?;
    let (want, got) = (parse_scenario_consists(&ins.xml), parse_scenario_consists(&back));
    if want.len() != got.len() || want.iter().zip(&got).any(|(a, b)| signature(a) != signature(b)) {
        return Err(io_err("Prüfung der umgewandelten Datei fehlgeschlagen – nichts geschrieben"));
    }
    let mut report = InsertReport { index: got.len(), renumbered: ins.renumbered, ..Default::default() };
    let mut writes = vec![(bin, bytes)];
    let props_file = dir.join("ScenarioProperties.xml");
    match fs::read(&props_file) {
        Ok(p) => {
            let (x, c) = crate::swap_fixup::update_props(&String::from_utf8_lossy(&p), &blueprint_sets(&saved.fragment), &[]);
            if c.preloads > 0 {
                writes.push((props_file, x.into_bytes()));
                report.preloads = c.preloads;
            }
        }
        Err(_) => report.no_props = true,
    }
    crate::editor::commit_files(&writes).map_err(|e| io_err(&e.to_string()))?;
    Ok(report)
}

#[cfg(test)]
mod service_class_tests {
    use super::*;

    #[test]
    fn sets_the_class_of_one_consist_only() {
        let c = |n: i32| format!("<cConsist d:id=\"1\"><Driver><cDriver><ServiceClass d:type=\"sInt32\">{n}</ServiceClass></cDriver></Driver></cConsist>");
        let xml = format!("<r>{}{}</r>", c(3), c(7));
        let out = set_service_class(&xml, 1, 10).unwrap();
        assert_eq!(out, format!("<r>{}{}</r>", c(10), c(7)));
        assert_eq!(set_service_class(&out, 2, 0).unwrap(), format!("<r>{}{}</r>", c(10), c(0)));
        assert!(set_service_class(&xml, 1, 11).is_none() && set_service_class(&xml, 1, -1).is_none());
        assert!(set_service_class(&xml, 3, 1).is_none());
        assert!(set_service_class("<r><cConsist><x/></cConsist></r>", 1, 1).is_none());
        // two fields in one consist: unclear which one, nothing changes
        let two = "<r><cConsist><ServiceClass>1</ServiceClass><ServiceClass>2</ServiceClass></cConsist></r>";
        assert!(set_service_class(two, 1, 4).is_none());
    }

    /// Opt-in: on a real scenario the new value reads back and everything else stays.
    #[test]
    fn real_scenario_keeps_everything_else() {
        let Some(xml) = crate::testenv::data_text("s6.xml") else { return };
        let before = parse_scenario_consists(&xml);
        let Some(i) = before.iter().position(|c| c.service.is_some()) else { return };
        let out = set_service_class(&xml, i + 1, 4).unwrap();
        let after = parse_scenario_consists(&out);
        assert_eq!(after[i].service.as_ref().map(|s| s.class_code), Some(4));
        assert_eq!(after.len(), before.len());
    }
}

#[cfg(test)]
mod apply_marks_tests {
    use super::*;
    use crate::swap_plan::Edit;

    fn veh(id: &str, n: &str) -> String {
        format!("<cOwnedEntity><Component><cEngine><Flipped d:type=\"bool\">0</Flipped><UniqueNumber>{n}</UniqueNumber></cEngine></Component><BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID></cOwnedEntity>")
    }

    fn scenario() -> String {
        format!("<r><cConsist><RailVehicles>{}{}{}</RailVehicles><Driver><cDriver><PlayerDriver>1</PlayerDriver></cDriver></Driver><DriverEngineIndex d:type=\"sInt32\">1</DriverEngineIndex></cConsist></r>", veh("a.xml", "100"), veh("b.xml", "200"), veh("c.xml", "300"))
    }

    fn numbers(xml: &str) -> Vec<String> {
        parse_scenario_consists(xml)[0].vehicles.iter().map(|v| v.number.clone()).collect()
    }

    fn driven(xml: &str) -> String {
        let (s, e) = tag_text(xml, "DriverEngineIndex").unwrap();
        xml[s..e].to_string()
    }

    fn edit(id: &str) -> Edit {
        Edit { old: BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() }, ..Edit::default() }
    }

    #[test]
    fn the_driven_loco_is_known_by_its_position() {
        assert_eq!(parse_scenario_consists(&scenario())[0].driven, Some(2));
        assert_eq!(parse_scenario_consists(&scenario().replace(">1</DriverEngineIndex>", ">7</DriverEngineIndex>"))[0].driven, None);
    }

    #[test]
    fn copy_in_front_of_the_driven_loco_moves_the_index() {
        let x = scenario();
        assert_eq!(driven(&duplicate_vehicle(&x, 1, 1).unwrap()), "2");
        // the driven one itself and one behind it: the copy is behind, the index stays
        assert_eq!(driven(&duplicate_vehicle(&x, 1, 2).unwrap()), "1");
        assert_eq!(driven(&duplicate_vehicle(&x, 1, 3).unwrap()), "1");
    }

    fn new_vehicle(id: &str, kind: &str) -> crate::vehicle_swap::NewVehicle {
        let info = crate::swap_fixup::parse_blueprint_info(&format!("<c{kind}Blueprint></c{kind}Blueprint>"));
        crate::vehicle_swap::NewVehicle { blueprint: edit(id).old, name: None, mass: None, info: Some(info) }
    }

    fn ids(xml: &str) -> Vec<String> {
        parse_scenario_consists(xml)[0].vehicles.iter().map(|v| v.blueprint.id.clone()).collect()
    }

    #[test]
    fn inserted_vehicles_keep_order_kind_and_the_driven_loco() {
        let x = scenario();
        let add = |v: &[&str]| v.iter().map(|id| edit(id).old).collect::<Vec<_>>();
        let news = [new_vehicle("w.xml", "Wagon"), new_vehicle("e.xml", "Engine")];
        // two wagons behind the first loco, which stands in front of the driven one
        let out = apply_marks_with(&x, &[(1, 1, Edit { add: add(&["w.xml", "w.xml"]), ..edit("a.xml") })], &[], &news).unwrap();
        assert_eq!(ids(&out), ["a.xml", "w.xml", "w.xml", "b.xml", "c.xml"]);
        assert_eq!(driven(&out), "1", "wagons do not count as locomotives");
        let n = numbers(&out);
        assert_eq!(n.iter().collect::<std::collections::BTreeSet<_>>().len(), n.len(), "every number once: {n:?}");
        // a loco in front of the driven one moves the index, one behind it does not
        let out = apply_marks_with(&x, &[(1, 1, Edit { add: add(&["e.xml"]), ..edit("a.xml") })], &[], &news).unwrap();
        assert_eq!(driven(&out), "2");
        let out = apply_marks_with(&x, &[(1, 2, Edit { add: add(&["e.xml"]), ..edit("b.xml") })], &[], &news).unwrap();
        assert_eq!(driven(&out), "1");
        // together with a deletion elsewhere in the train and a copy
        let out = apply_marks_with(&x, &[(1, 2, Edit { add: add(&["w.xml"]), copies: 1, ..edit("b.xml") })], &[(1, 3, edit("c.xml").old)], &news).unwrap();
        assert_eq!(ids(&out), ["a.xml", "b.xml", "b.xml", "w.xml"]);
    }

    #[test]
    fn an_inserted_loco_can_be_the_driven_one() {
        let news = [new_vehicle("w.xml", "Wagon"), new_vehicle("e.xml", "Engine")];
        let add = vec![edit("w.xml").old, edit("e.xml").old];
        let out = apply_marks_with(&scenario(), &[(1, 1, Edit { add, drive_new: Some(1), flip_new: [0].into(), ..edit("a.xml") })], &[], &news).unwrap();
        assert_eq!(parse_scenario_consists(&out)[0].vehicles.iter().map(|v| v.flipped).collect::<Vec<_>>(), [false, true, false, false, false]);
        assert_eq!(ids(&out), ["a.xml", "w.xml", "e.xml", "b.xml", "c.xml"]);
        assert_eq!(parse_scenario_consists(&out)[0].driven, Some(3));
    }

    #[test]
    fn a_new_order_moves_vehicles_but_not_their_places() {
        use crate::scenario_marks::{apply_scenario_xml_with, arrange, ScenarioMarks};
        let x = scenario();
        let out = reorder_vehicles(&x, 1, &[2, 1, 3]).unwrap();
        assert_eq!(ids(&out), ["b.xml", "a.xml", "c.xml"]);
        assert_eq!((driven(&out).as_str(), parse_scenario_consists(&out)[0].driven), ("0", Some(1)), "still b");
        assert!(reorder_vehicles(&x, 1, &[1, 1, 3]).is_none());
        // with an insertion, a deletion and a copy in one go: the new wagon goes to the front
        assert_eq!(arrange(&[(1, 0), (1, 1), (2, 0)], &[(2, 0), (1, 0)]), [(2, 0), (1, 0), (1, 1)]);
        let news = [new_vehicle("w.xml", "Wagon")];
        let mut marks = ScenarioMarks::default();
        marks.order.insert(1, vec![(2, 1), (2, 0), (1, 0)]);
        let edits = [(1, 2, Edit { add: vec![edit("w.xml").old], copies: 1, ..edit("b.xml") })];
        let out = apply_scenario_xml_with(&x, &marks, &edits, &[(1, 3, edit("c.xml").old)], &news, None).unwrap();
        assert_eq!(ids(&out), ["w.xml", "b.xml", "b.xml", "a.xml"]);
    }

    #[test]
    fn vehicles_with_a_guid_as_number_can_be_copied_and_inserted() {
        let guid = "0c5f3a10-1111-4222-8333-123456789abc";
        let x = scenario().replace(">100<", &format!(">{guid}<"));
        for out in [duplicate_vehicle(&x, 1, 1).unwrap(), apply_marks_with(&x, &[(1, 1, Edit { add: vec![edit("w.xml").old], ..edit("a.xml") })], &[], &[new_vehicle("w.xml", "Wagon")]).unwrap()] {
            let n = numbers(&out);
            assert!(n.len() == 4 && n[0] == guid && n[1] != guid && !n[1].is_empty(), "{n:?}");
        }
    }

    #[test]
    fn a_swap_that_changes_the_kind_keeps_the_driven_vehicle() {
        use crate::vehicle_swap::{swap_vehicles, Target};
        let x = scenario();
        let to_wagon = |pos: usize, id: &str| swap_vehicles(&x, &[Target { consist: 1, pos, flipped: false, old: edit(id).old }], &new_vehicle("w.xml", "Wagon"), true).xml;
        // the loco in front of the driven one becomes a wagon: the driven one is now the first loco
        assert_eq!(driven(&to_wagon(1, "a.xml")), "0");
        assert_eq!(parse_scenario_consists(&to_wagon(1, "a.xml"))[0].driven, Some(2));
        // the driven one itself becomes a wagon: the next loco takes over
        assert_eq!(parse_scenario_consists(&to_wagon(2, "b.xml"))[0].driven, Some(3));
        // behind the driven one nothing changes
        assert_eq!(driven(&to_wagon(3, "c.xml")), "1");
    }

    #[test]
    fn the_driven_loco_can_be_exchanged_by_inserting_and_deleting() {
        let news = [new_vehicle("e.xml", "Engine")];
        // the new loco behind the old driven one (b), and in front of it (behind a)
        for (at, id) in [(2, "b.xml"), (1, "a.xml")] {
            let e = Edit { add: vec![edit("e.xml").old], drive_new: Some(0), ..edit(id) };
            let out = apply_marks_with(&scenario(), &[(1, at, e)], &[(1, 2, edit("b.xml").old)], &news).unwrap();
            assert_eq!(ids(&out), ["a.xml", "e.xml", "c.xml"]);
            assert_eq!(parse_scenario_consists(&out)[0].driven, Some(2), "behind {id}");
        }
    }

    #[test]
    fn the_only_loco_of_a_computer_train_can_be_exchanged() {
        let x = scenario().replace("<PlayerDriver>1<", "<PlayerDriver>0<").replace(">1</DriverEngineIndex>", ">0</DriverEngineIndex>");
        let x = x.replace(&veh("b.xml", "200"), "").replace(&veh("c.xml", "300"), "");
        let e = Edit { add: vec![edit("e.xml").old], ..edit("a.xml") };
        let out = apply_marks_with(&x, &[(1, 1, e)], &[(1, 1, edit("a.xml").old)], &[new_vehicle("e.xml", "Engine")]).unwrap();
        assert_eq!(ids(&out), ["e.xml"]);
    }

    #[test]
    fn the_drivers_number_list_follows_inserted_and_deleted_vehicles() {
        let list = |n: &[String]| format!("<InitialRV>{}</InitialRV>", n.iter().map(|n| format!("<e d:type=\"cDeltaString\">{n}</e>")).collect::<String>());
        let before = list(&["100".into(), "200".into(), "300".into()]);
        let x = scenario().replace("<PlayerDriver>", &format!("{before}<PlayerDriver>"));
        let e = Edit { add: vec![edit("e.xml").old], drive_new: Some(0), ..edit("b.xml") };
        let out = apply_marks_with(&x, &[(1, 2, e)], &[(1, 2, edit("b.xml").old)], &[new_vehicle("e.xml", "Engine")]).unwrap();
        assert!(out.contains(&list(&numbers(&out))), "{out}");
    }

    #[test]
    fn the_dry_run_agrees_about_a_new_driven_loco() {
        use crate::scenario_marks::{apply_scenario_xml_with, ScenarioMarks};
        use crate::swap_plan::{Origin, PendingSwaps};
        use crate::vehicle_swap::Target;
        let x = scenario();
        let b = edit("b.xml").old;
        // a new loco behind the driven one, which goes
        let mut p = PendingSwaps::default();
        p.edit(1, 2, &b, |e| {
            e.add.push(edit("e.xml").old);
            e.drive_new = Some(0);
        });
        p.delete(&[(1, 2, b.clone())]);
        p.know(&edit("e.xml").old, VehicleKind::Engine);
        assert_eq!(p.check(&x, None), Ok(()));
        // without the new loco the old one may not go any more
        let mut q = p.clone();
        q.edit(1, 2, &b, |e| {
            e.add.clear();
            e.drive_new = None;
        });
        assert!(q.check(&x, None).is_err());
        // the last vehicle but one goes and a new order puts what came in behind it to the front
        let mut marks = ScenarioMarks::default();
        marks.order.insert(1, vec![(2, 1), (1, 0), (3, 0)]);
        let out = apply_scenario_xml_with(&x, &marks, &p.edit_list(), &p.deletions(), &[new_vehicle("e.xml", "Engine")], None).unwrap();
        assert_eq!(ids(&out), ["e.xml", "a.xml", "c.xml"]);
        assert_eq!(parse_scenario_consists(&out)[0].driven, Some(1));
        // a wagon becomes a loco, is driven, and the old driven one goes
        let x = format!("<r><cConsist><RailVehicles>{}{}</RailVehicles><Driver><cDriver><PlayerDriver>1</PlayerDriver></cDriver></Driver><DriverEngineIndex d:type=\"sInt32\">0</DriverEngineIndex></cConsist></r>", veh("a.xml", "100"), veh("w.xml", "200").replace("cEngine", "cWagon"));
        let mut p = PendingSwaps::default();
        p.assign(&[Target { consist: 1, pos: 2, flipped: false, old: edit("w.xml").old }], &edit("e.xml").old, Origin::Manual);
        p.know(&edit("e.xml").old, VehicleKind::Engine);
        p.edit(1, 2, &edit("w.xml").old, |e| e.drive = true);
        p.delete(&[(1, 1, edit("a.xml").old)]);
        assert_eq!(p.check(&x, None), Ok(()));
    }

    #[test]
    fn marks_are_written_in_one_go_or_not_at_all() {
        let x = scenario();
        let edits = vec![(1, 1, Edit { copies: 1, flip: true, ..edit("a.xml") }), (1, 3, Edit { number: Some("999".into()), drive: true, ..edit("c.xml") })];
        let del = vec![(1, 2, edit("b.xml").old)];
        let out = apply_marks(&x, &edits, &del).unwrap();
        // the copy gets a new number; b is gone; c has its new number and is driven: third engine of a, a', c
        assert_eq!(numbers(&out), vec!["100", "103", "999"]);
        assert_eq!(driven(&out), "2");
        assert_eq!(parse_scenario_consists(&out)[0].vehicles.iter().filter(|v| v.flipped).count(), 2);
        // the driven loco cannot be deleted: nothing comes back
        let why = apply_marks(&x, &[], &[(1, 2, edit("b.xml").old)]).unwrap_err();
        assert_eq!((why.pos, why.why), (2, Some(VehicleDeleteRefusal::DrivenEngine)));
        // another blueprint than marked
        assert!(apply_marks(&x, &[(1, 1, Edit { flip: true, ..edit("z.xml") })], &[]).is_err());
    }
}
