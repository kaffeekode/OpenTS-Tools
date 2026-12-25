//! Read-only extras of a scenario's trains for the details window of a vehicle and the work order window.
//!
//! Everything here is read from the converted `Scenario.bin` XML next to what `scenario_consists` already parses
//! and only shows what real scenarios contain (checked on installed ones):
//!
//! * a vehicle's `cCargoComponent` holds `IsPreLoaded` (`eTrue`/`eFalse`) and `InitialLevel` (four floats). Locomotives
//!   have one too, so "has a cargo component" does not mean "is a freight wagon";
//! * the vehicle's `TotalMass`, its own `<Name>` (after the reskin blueprint) and a filled `ReskinBlueprintID`;
//! * the work order: every `cDriverInstructionTarget` of a driver whose `RailVehicleNumber` list is filled. Its
//!   `Operation` is `AddToBack` / `AddToFront` (pick up wagons at the back / front of the train) or `DropOffRailVehicle`.
//!   `DisplayName` is the place and `DueTime` the time after the scenario's start. Other targets (stations, waypoints)
//!   have an empty list and are not orders.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::error::Result;
use crate::route::{extract_blueprints, fix_serz_text, BlueprintRef};
use crate::scenario_consists::{element, parse_scenario_consists, ScenarioConsist};

/// What the scenario file says about one vehicle besides its blueprint, number and direction.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VehicleDetails {
    /// `Some(true)` loaded, `Some(false)` not loaded, `None` when the vehicle has no cargo component.
    pub loaded: Option<bool>,
    /// The `InitialLevel` values of the cargo component.
    pub levels: Vec<f32>,
    /// `TotalMass`.
    pub mass: Option<f32>,
    /// The entity's own `<Name>`.
    pub name: String,
    /// A filled `ReskinBlueprintID`.
    pub reskin: Option<BlueprintRef>,
}

/// What an order asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderKind {
    /// `AddToBack` (`front` false) or `AddToFront` (true): couple the wagons to the train.
    PickUp { front: bool },
    /// `DropOffRailVehicle`.
    DropOff,
    /// Any other `Operation` text of a target that lists wagons.
    Other(String),
}

/// One line of the work order: wagons to pick up or drop off at a place.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkOrder {
    /// The train (`ScenarioConsist::index`) it belongs to.
    pub consist: usize,
    pub kind: OrderKind,
    /// `DisplayName` of the target.
    pub place: String,
    /// `DueTime`: seconds after the start of the scenario.
    pub due_secs: f32,
    /// `RailVehicleNumber`: the wagon numbers, in file order.
    pub numbers: Vec<String>,
}

/// The extras of a whole scenario.
#[derive(Debug, Clone, Default)]
pub struct ScenarioExtras {
    /// The converted text of `Scenario.bin`, for dry runs of marked changes.
    pub xml: std::sync::Arc<String>,
    /// Per vehicle, keyed by (`ScenarioConsist::index`, `ScenarioVehicle::pos`).
    pub vehicles: HashMap<(usize, usize), VehicleDetails>,
    pub orders: Vec<WorkOrder>,
}

fn text_of(body: &str, tag: &str) -> Option<String> {
    element(body, tag, 0).map(|(t, _)| fix_serz_text(t.trim()))
}

fn parse_vehicle(entity: &str) -> VehicleDetails {
    let mut d = VehicleDetails::default();
    if let Some((cargo, _)) = element(entity, "cCargoComponent", 0) {
        d.loaded = match text_of(cargo, "IsPreLoaded").as_deref() {
            Some("eTrue") => Some(true),
            Some("eFalse") => Some(false),
            _ => None,
        };
        if let Some((levels, _)) = element(cargo, "InitialLevel", 0) {
            let mut at = 0;
            while let Some((v, next)) = element(levels, "e", at) {
                if let Ok(x) = v.trim().parse::<f32>() {
                    d.levels.push(x);
                }
                at = next;
            }
        }
    }
    d.mass = element(entity, "TotalMass", 0).and_then(|(t, _)| t.trim().parse().ok());
    // the entity's own `<Name>` comes after the blueprint ids; components have other fields of that name
    let after = entity.rfind("</ReskinBlueprintID>").map(|i| &entity[i..]).unwrap_or(entity);
    d.name = text_of(after, "Name").unwrap_or_default();
    d.reskin = element(entity, "ReskinBlueprintID", 0).and_then(|(r, _)| extract_blueprints(r).ok()).and_then(|v| v.into_iter().next());
    d
}

/// The wagon orders of one consist block (document order).
fn parse_orders(consist_index: usize, block: &str, out: &mut Vec<WorkOrder>) {
    let mut at = 0;
    while let Some((target, next)) = element(block, "cDriverInstructionTarget", at) {
        at = next;
        let Some((list, _)) = element(target, "RailVehicleNumber", 0) else { continue };
        let mut numbers = Vec::new();
        let mut p = 0;
        while let Some((n, np)) = element(list, "e", p) {
            let n = fix_serz_text(n.trim());
            if !n.is_empty() {
                numbers.push(n);
            }
            p = np;
        }
        if numbers.is_empty() {
            continue;
        }
        let kind = match text_of(target, "Operation").unwrap_or_default().as_str() {
            "AddToBack" => OrderKind::PickUp { front: false },
            "AddToFront" => OrderKind::PickUp { front: true },
            "DropOffRailVehicle" => OrderKind::DropOff,
            other => OrderKind::Other(other.to_string()),
        };
        let place = text_of(target, "DisplayName").unwrap_or_default();
        let due_secs = element(target, "DueTime", 0).and_then(|(t, _)| t.trim().parse().ok()).unwrap_or(0.0);
        out.push(WorkOrder { consist: consist_index, kind, place, due_secs, numbers });
    }
}

/// Reads the extras of the converted XML of a `Scenario.bin`. Consist and vehicle numbers are those of
/// [`parse_scenario_consists`].
pub fn parse_extras(xml: &str) -> ScenarioExtras {
    let mut out = ScenarioExtras::default();
    let (mut pos, mut index) = (0, 0);
    while let Some((consist, next)) = element(xml, "cConsist", pos) {
        pos = next;
        index += 1;
        if let Some((rv, _)) = element(consist, "RailVehicles", 0).filter(|(rv, _)| !rv.is_empty()) {
            let rv_start = rv.as_ptr() as usize - consist.as_ptr() as usize;
            let rv_range = rv_start..rv_start + rv.len();
            let (mut at, mut k) = (0, 0);
            while let Some(j) = consist[at..].find("<cOwnedEntity") {
                let es = at + j;
                let Some(ee) = consist[es..].find("</cOwnedEntity>").map(|e| es + e) else { break };
                k += 1;
                at = ee;
                if rv_range.contains(&es) {
                    out.vehicles.insert((index, k), parse_vehicle(&consist[es..ee]));
                }
            }
        }
        // only a train with a real driver has instructions
        if let Some((driver, _)) = element(consist, "cDriver", 0) {
            parse_orders(index, driver, &mut out.orders);
        }
    }
    out
}

/// Reads the consists and their extras of scenario `folder` (loose `Scenario.bin` or from the route's `.ap` files);
/// the conversion with `serz64` runs in `work`.
pub fn read_scenario_with_extras(route_dir: &Path, folder: &str, serz: &Path, work: &Path) -> Result<(Vec<ScenarioConsist>, ScenarioExtras)> {
    let bytes = crate::scenario_consists::read_scenario_bin(route_dir, folder)?;
    fs::create_dir_all(work)?;
    let source = work.join("Scenario.bin");
    fs::write(&source, bytes)?;
    let xml_path = crate::editor::convert_to_xml(serz, &source, &work.join("scenario.xml"))?;
    let xml = String::from_utf8_lossy(&fs::read(xml_path)?).into_owned();
    let (consists, mut extras) = (parse_scenario_consists(&xml), parse_extras(&xml));
    extras.xml = std::sync::Arc::new(xml);
    Ok((consists, extras))
}

/// `HH:MM` of a time `secs` seconds after midnight (no wrap: a train running past midnight shows 24:xx).
pub fn clock_hm(secs: f32) -> String {
    let total = (secs.max(0.0) / 60.0).round() as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

impl ScenarioExtras {
    /// The orders of train `consist`.
    pub fn orders_of(&self, consist: usize) -> impl Iterator<Item = &WorkOrder> {
        self.orders.iter().filter(move |o| o.consist == consist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(id: &str) -> String {
        format!("<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>")
    }

    fn entity(loaded: &str, reskin: &str) -> String {
        format!(
            "<cOwnedEntity><Component><cWagon><UniqueNumber>123</UniqueNumber><TotalMass>44.48</TotalMass></cWagon><cCargoComponent><IsPreLoaded>{loaded}</IsPreLoaded><InitialLevel><e>0</e><e>12.5</e></InitialLevel></cCargoComponent></Component><BlueprintID>{}</BlueprintID><ReskinBlueprintID>{}</ReskinBlueprintID><Name>Wagen A</Name></cOwnedEntity>",
            abs("W\\a.xml"),
            abs(reskin)
        )
    }

    fn target(op: &str, place: &str, numbers: &[&str]) -> String {
        let list = if numbers.is_empty() { "<RailVehicleNumber/>".to_string() } else { format!("<RailVehicleNumber>{}</RailVehicleNumber>", numbers.iter().map(|n| format!("<e>{n}</e>")).collect::<String>()) };
        format!("<cDriverInstructionTarget><DisplayName>{place}</DisplayName><Operation>{op}</Operation><DueTime>600</DueTime>{list}</cDriverInstructionTarget>")
    }

    fn scenario() -> String {
        format!(
            "<r><cConsist><RailVehicles>{}{}</RailVehicles><Driver><d:nil/></Driver></cConsist><cConsist><RailVehicles>{}</RailVehicles><Driver><cDriver><FinalDestination>{}</FinalDestination>{}{}{}</cDriver></Driver></cConsist></r>",
            entity("eTrue", "R\\r.xml"),
            entity("eFalse", ""),
            entity("eFalse", ""),
            target("Default", "End", &[]),
            target("AddToBack", "Yard 1", &["A1", "A2"]),
            target("DropOffRailVehicle", "Siding", &["B1"]),
            target("AddToFront", "Yard 2", &["C1"]),
        )
    }

    #[test]
    fn reads_load_state_levels_mass_name_and_reskin() {
        let x = parse_extras(&scenario());
        let a = &x.vehicles[&(1, 1)];
        assert_eq!(a.loaded, Some(true));
        assert_eq!(a.levels, vec![0.0, 12.5]);
        assert_eq!(a.mass, Some(44.48));
        assert_eq!(a.name, "Wagen A");
        assert_eq!(a.reskin.as_ref().map(|b| b.path()), Some("P\\Q\\R\\r.xml".to_string()));
        let b = &x.vehicles[&(1, 2)];
        assert_eq!(b.loaded, Some(false));
        assert!(b.reskin.is_none(), "an empty reskin id is no reskin");
        assert_eq!(x.vehicles.len(), 3);
    }

    #[test]
    fn a_vehicle_without_cargo_component_has_no_load_state() {
        let e = format!("<r><cConsist><RailVehicles><cOwnedEntity><cWagon/><BlueprintID>{}</BlueprintID></cOwnedEntity></RailVehicles></cConsist></r>", abs("W\\a.xml"));
        let d = &parse_extras(&e).vehicles[&(1, 1)];
        assert_eq!((d.loaded, d.levels.len(), d.mass, d.name.as_str()), (None, 0, None, ""));
    }

    #[test]
    fn keys_match_the_consist_parser() {
        let xml = scenario();
        let consists = parse_scenario_consists(&xml);
        let x = parse_extras(&xml);
        for c in &consists {
            for v in &c.vehicles {
                assert!(x.vehicles.contains_key(&(c.index, v.pos)), "{} {}", c.index, v.pos);
            }
        }
    }

    #[test]
    fn orders_are_the_targets_that_list_wagons() {
        let x = parse_extras(&scenario());
        assert_eq!(x.orders.len(), 3, "the final destination has an empty list");
        assert_eq!(x.orders[0], WorkOrder { consist: 2, kind: OrderKind::PickUp { front: false }, place: "Yard 1".into(), due_secs: 600.0, numbers: vec!["A1".into(), "A2".into()] });
        assert_eq!(x.orders[1].kind, OrderKind::DropOff);
        assert_eq!(x.orders[2].kind, OrderKind::PickUp { front: true });
        assert_eq!(x.orders_of(2).count(), 3);
        assert_eq!(x.orders_of(1).count(), 0);
    }

    #[test]
    fn other_operations_are_kept_as_text() {
        let xml = format!("<r><cConsist><Driver><cDriver>{}</cDriver></Driver></cConsist></r>", target("Couple", "X", &["1"]));
        assert_eq!(parse_extras(&xml).orders[0].kind, OrderKind::Other("Couple".into()));
    }

    #[test]
    fn clock_has_no_wrap() {
        assert_eq!(clock_hm(0.0), "00:00");
        assert_eq!(clock_hm(28800.0 + 600.0), "08:10");
        assert_eq!(clock_hm(86400.0 + 1800.0), "24:30");
    }

    /// Opt-in: real scenarios of the installation (`TS_RAILWORKS`): the work order of one with a drop-off and one with
    /// a pick-up, and the extras of every vehicle of a scenario with cargo.
    #[test]
    fn real_scenarios() {
        let Some(rw) = crate::testenv::railworks() else { return };
        let serz = rw.join("serz64.exe");
        let routes = rw.join("Content").join("Routes");
        let work = std::env::temp_dir().join("ts-tools-details-test");
        let mut checked = 0;
        for (route, folder, kind) in [
            ("00000039-0000-0000-0000-000000002017", "13edfa63-5ee0-4727-b6d2-f8c902b5d239", OrderKind::DropOff),
            ("00000005-0000-0000-0000-000000000000", "6f411ee8-f6bf-43ad-a9e0-41efafe789ba", OrderKind::PickUp { front: true }),
        ] {
            let dir = routes.join(route);
            if !dir.join("Scenarios").join(folder).join("Scenario.bin").is_file() {
                continue;
            }
            let (consists, x) = read_scenario_with_extras(&dir, folder, &serz, &work).unwrap();
            assert!(x.orders.iter().any(|o| o.kind == kind && !o.numbers.is_empty() && !o.place.is_empty()), "{folder}: {:?}", x.orders);
            for c in &consists {
                for v in &c.vehicles {
                    assert!(x.vehicles.contains_key(&(c.index, v.pos)));
                }
            }
            checked += 1;
        }
        eprintln!("real work orders checked: {checked}");
    }
}
