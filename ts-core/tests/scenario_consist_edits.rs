//! Player consist, single vehicle delete, loading and saved consists, on synthetic scenario XML (and temp files).

use ts_core::route::BlueprintRef;
use ts_core::scenario_consists::*;

fn abs(p: &str, q: &str, id: &str) -> String {
    format!("<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">{p}</Provider><Product d:type=\"cDeltaString\">{q}</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>")
}

/// One vehicle: `comp` is `cEngine` or `cWagon`.
fn ent(id: u32, comp: &str, bp: &str, number: &str, reskin: &str) -> String {
    format!(
        "\t\t\t\t<cOwnedEntity d:id=\"{id}\">\n\t\t\t\t\t<Component><{comp} d:id=\"{}\"><Flipped d:type=\"bool\">0</Flipped><UniqueNumber d:type=\"cDeltaString\">{number}</UniqueNumber></{comp}><cCargoComponent d:id=\"{}\"><IsPreLoaded d:type=\"cDeltaString\">eFalse</IsPreLoaded><InitialLevel/></cCargoComponent></Component>\n\t\t\t\t\t<BlueprintID>{}</BlueprintID>\n\t\t\t\t\t<ReskinBlueprintID>{reskin}</ReskinBlueprintID>\n\t\t\t\t</cOwnedEntity>",
        id + 1,
        id + 2,
        abs("P", "Q", bp)
    )
}

fn driver(id: u32, player: u8, numbers: &[&str]) -> String {
    let rv: String = numbers.iter().map(|n| format!("<e d:type=\"cDeltaString\">{n}</e>")).collect();
    format!("<Driver><cDriver d:id=\"{id}\"><FinalDestination><x/></FinalDestination><PlayerDriver d:type=\"bool\">{player}</PlayerDriver><ServiceName><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\">S</English><Key d:type=\"cDeltaString\">k</Key></Localisation-cUserLocalisedString></ServiceName><InitialRV>{rv}</InitialRV><PlayerControlled d:type=\"bool\">{player}</PlayerControlled></cDriver></Driver>")
}

fn record(id: u32, vehicles: &[String], drv: &str) -> String {
    format!("\t<Record>\n\t\t<cConsist d:id=\"{id}\">\n\t\t\t<RailVehicles>\n{}\n\t\t\t</RailVehicles>\n\t\t\t{drv}\n\t\t</cConsist>\n\t</Record>", vehicles.join("\n"))
}

const NIL: &str = "<Driver><d:nil/></Driver>";

/// Consist 1: player (engine + wagon), 2: AI (engine + wagon), 3: AI without engine, 4: loose (two wagons).
fn scenario() -> String {
    let r1 = record(10, &[ent(11, "cEngine", "RV\\loco.xml", "1001", ""), ent(14, "cWagon", "RV\\w.xml", "1002", "")], &driver(19, 1, &["1001", "1002"]));
    let r2 = record(20, &[ent(21, "cEngine", "RV\\loco2.xml", "2001", ""), ent(24, "cWagon", "RV\\w.xml", "2002", "")], &driver(29, 0, &["2001", "2002"]));
    let r3 = record(30, &[ent(31, "cWagon", "RV\\w.xml", "3001", "")], &driver(39, 0, &["3001"]));
    let r4 = record(40, &[ent(41, "cWagon", "RV\\w.xml", "4001", ""), ent(44, "cWagon", "RV\\box.xml", "4002", &abs("R", "S", "RV\\skin.xml"))], NIL);
    format!("<?xml version=\"1.0\"?>\n<cRecordSet>\n{r1}\n{r2}\n{r3}\n{r4}\n</cRecordSet>\n")
}

fn players(xml: &str) -> Vec<usize> {
    parse_scenario_consists(xml).iter().filter(|c| c.is_player).map(|c| c.index).collect()
}

#[test]
fn player_flag_moves_to_the_chosen_consist() {
    let x = scenario();
    let (out, prev) = set_player_consist(&x, 2).unwrap();
    assert_eq!(prev, vec![1]);
    assert_eq!(players(&out), vec![2]);
    assert_eq!(out.matches(">1</PlayerControlled>").count(), 1);
    assert!(out.find(">1</PlayerControlled>").unwrap() > out.find("cConsist d:id=\"20\"").unwrap());
    // only the flags changed
    assert_eq!(out.len(), x.len());
    assert_eq!(out.replace(">1</Player", ">0</Player"), x.replace(">1</Player", ">0</Player"));
    // refusals
    assert_eq!(set_player_consist(&x, 4).unwrap_err(), PlayerRefusal::NoDriver);
    assert_eq!(set_player_consist(&x, 3).unwrap_err(), PlayerRefusal::NoEngine);
    assert_eq!(set_player_consist(&x, 1).unwrap_err(), PlayerRefusal::AlreadyPlayer);
    assert_eq!(set_player_consist(&x, 9).unwrap_err(), PlayerRefusal::NoConsist);
    let no_flag = x.replace("<PlayerDriver d:type=\"bool\">0</PlayerDriver>", "");
    assert_eq!(set_player_consist(&no_flag, 2).unwrap_err(), PlayerRefusal::NoFlag);
    let outside = x.replacen("</RailVehicles>", "</RailVehicles><PlayerControlled d:type=\"bool\">1</PlayerControlled>", 1);
    assert_eq!(set_player_consist(&outside, 2).unwrap_err(), PlayerRefusal::Unclear);
}

/// `DriverEngineIndex` as in the real files: in `cConsist`, behind the driver.
fn with_index(drv: &str, n: &str) -> String {
    format!("{drv}\n\t\t\t<InPortalName d:type=\"cDeltaString\"></InPortalName>\n\t\t\t<DriverEngineIndex d:type=\"sInt32\">{n}</DriverEngineIndex>")
}

/// One consist wagon, wagon, loco, wagon, wagon, loco (player or AI) with `DriverEngineIndex` `n`.
fn wwlwwl(player: u8, n: &str) -> String {
    let kinds = ["cWagon", "cWagon", "cEngine", "cWagon", "cWagon", "cEngine"];
    let v: Vec<String> = kinds.iter().enumerate().map(|(i, k)| ent(51 + 3 * i as u32, k, if *k == "cEngine" { "RV\\loco.xml" } else { "RV\\w.xml" }, &format!("50{i}"), "")).collect();
    let r = record(50, &v, &with_index(&driver(80, player, &["500", "501", "502", "503", "504", "505"]), n));
    format!("<cRecordSet>\n{r}\n</cRecordSet>\n")
}

fn driven_index(xml: &str) -> &str {
    let a = xml.find("<DriverEngineIndex d:type=\"sInt32\">").unwrap() + "<DriverEngineIndex d:type=\"sInt32\">".len();
    &xml[a..a + xml[a..].find('<').unwrap()]
}

#[test]
fn deleting_vehicles_keeps_the_driven_loco() {
    for player in [1] {
        // index 1: the rear loco (vehicle 6) is driven
        let x = wwlwwl(player, "1");
        for pos in [1, 2, 4, 5] {
            let (out, _) = delete_vehicle(&x, 1, pos, None).unwrap();
            assert_eq!(driven_index(&out), "1", "a wagon never moves the index (vehicle {pos})");
        }
        let (out, _) = delete_vehicle(&x, 1, 3, None).unwrap();
        assert_eq!(driven_index(&out), "0", "loco in front of the driven one: index lowered");
        let list = parse_scenario_consists(&out);
        assert_eq!(list[0].vehicles.iter().filter(|v| v.kind == VehicleKind::Engine).count(), 1);
        assert_eq!(out.len(), x.len() - (ent(57, "cEngine", "RV\\loco.xml", "502", "").len() + 1), "only the vehicle and one digit changed");
        assert_eq!(delete_vehicle(&x, 1, 6, None).unwrap_err(), VehicleDeleteRefusal::DrivenEngine);
        // index 0: the front loco (vehicle 3) is driven; the rear one may go and the index stays
        let front = wwlwwl(player, "0");
        assert_eq!(delete_vehicle(&front, 1, 3, None).unwrap_err(), VehicleDeleteRefusal::DrivenEngine);
        let (out, _) = delete_vehicle(&front, 1, 6, None).unwrap();
        assert_eq!(driven_index(&out), "0");
        // unclear index: locos refused, wagons free
        for bad in ["2", "-1", "x"] {
            let b = wwlwwl(player, bad);
            assert_eq!(delete_vehicle(&b, 1, 3, None).unwrap_err(), VehicleDeleteRefusal::UnclearIndex, "index {bad}");
            assert_eq!(delete_vehicle(&b, 1, 6, None).unwrap_err(), VehicleDeleteRefusal::UnclearIndex, "index {bad}");
            assert!(delete_vehicle(&b, 1, 1, None).is_ok());
        }
        let none = x.replacen("<DriverEngineIndex d:type=\"sInt32\">1</DriverEngineIndex>", "", 1);
        assert_eq!(delete_vehicle(&none, 1, 6, None).unwrap_err(), VehicleDeleteRefusal::UnclearIndex);
        assert!(delete_vehicle(&none, 1, 4, None).is_ok());
        let twice = x.replacen("<InPortalName", "<DriverEngineIndex d:type=\"sInt32\">1</DriverEngineIndex><InPortalName", 1);
        assert_eq!(delete_vehicle(&twice, 1, 3, None).unwrap_err(), VehicleDeleteRefusal::UnclearIndex);
    }
}

#[test]
fn deleting_a_tender_or_a_loose_loco_is_free() {
    // loco + tender, wagon, loco + tender; the rear loco (engine 1) is driven: the front tender does not count
    let r = record(10, &[ent(11, "cEngine", "RV\\s.xml", "1", ""), ent(14, "cTender", "RV\\t.xml", "2", ""), ent(17, "cWagon", "RV\\w.xml", "3", ""), ent(20, "cEngine", "RV\\s.xml", "4", ""), ent(23, "cTender", "RV\\t.xml", "5", "")], &with_index(&driver(29, 1, &["1", "2", "3", "4", "5"]), "1"));
    let x = format!("<cRecordSet>\n{r}\n</cRecordSet>\n");
    assert_eq!(driven_index(&delete_vehicle(&x, 1, 2, None).unwrap().0), "1");
    assert_eq!(driven_index(&delete_vehicle(&x, 1, 5, None).unwrap().0), "1");
    assert_eq!(driven_index(&delete_vehicle(&x, 1, 1, None).unwrap().0), "0");
    assert_eq!(delete_vehicle(&x, 1, 4, None).unwrap_err(), VehicleDeleteRefusal::DrivenEngine);
    // a consist without driver: its locos go freely, a stray index is left alone
    let loose = record(10, &[ent(11, "cEngine", "RV\\a.xml", "1", ""), ent(14, "cEngine", "RV\\b.xml", "2", "")], &with_index(NIL, "1"));
    let x = format!("<cRecordSet>\n{loose}\n</cRecordSet>\n");
    assert_eq!(driven_index(&delete_vehicle(&x, 1, 1, None).unwrap().0), "1");
    assert_eq!(driven_index(&delete_vehicle(&x, 1, 2, None).unwrap().0), "1");
}

#[test]
fn driven_engine_counts_engines_only() {
    // player: engine, wagon, wagon, engine (the rear one is engine 1, not vehicle 3); AI: engine + wagon
    let r1 = record(10, &[ent(11, "cEngine", "RV\\a.xml", "1", ""), ent(14, "cWagon", "RV\\w.xml", "2", ""), ent(17, "cWagon", "RV\\w.xml", "3", ""), ent(20, "cEngine", "RV\\b.xml", "4", "")], &with_index(&driver(29, 1, &["1", "2", "3", "4"]), "0"));
    let r2 = record(30, &[ent(31, "cEngine", "RV\\c.xml", "5", ""), ent(34, "cWagon", "RV\\w.xml", "6", "")], &with_index(&driver(39, 0, &["5", "6"]), "0"));
    let x = format!("<cRecordSet>\n{r1}\n{r2}\n</cRecordSet>\n");
    let out = set_driven_engine(&x, 1, 4).unwrap();
    assert_eq!(out, x.replacen(">0</DriverEngineIndex>", ">1</DriverEngineIndex>", 1), "only the first consist's number changes");
    assert_eq!(set_driven_engine(&out, 1, 1).unwrap(), x, "and back");
    // refusals
    assert_eq!(set_driven_engine(&x, 1, 1).unwrap_err(), DrivenRefusal::AlreadyDriven);
    assert_eq!(set_driven_engine(&x, 1, 2).unwrap_err(), DrivenRefusal::NotEngine);
    assert_eq!(set_driven_engine(&x, 1, 9).unwrap_err(), DrivenRefusal::NotFound);
    assert_eq!(set_driven_engine(&x, 3, 1).unwrap_err(), DrivenRefusal::NotFound);
    assert_eq!(set_driven_engine(&x, 2, 1).unwrap_err(), DrivenRefusal::NotPlayer);
    let none = x.replacen("<DriverEngineIndex d:type=\"sInt32\">0</DriverEngineIndex>", "", 1);
    assert_eq!(set_driven_engine(&none, 1, 4).unwrap_err(), DrivenRefusal::NoIndex);
    let twice = x.replacen("<InPortalName", "<DriverEngineIndex d:type=\"sInt32\">0</DriverEngineIndex><InPortalName", 1);
    assert_eq!(set_driven_engine(&twice, 1, 4).unwrap_err(), DrivenRefusal::NoIndex);
    // a value out of range is overwritten
    assert!(set_driven_engine(&x.replacen(">0</DriverEngineIndex>", ">15</DriverEngineIndex>", 1), 1, 1).unwrap().contains(">0</DriverEngineIndex>"));
}

#[test]
fn driven_engine_skips_tenders() {
    // steam loco + tender, wagon, second steam loco + tender: the second loco is engine 1
    let r = record(10, &[ent(11, "cEngine", "RV\\s.xml", "1", ""), ent(14, "cTender", "RV\\t.xml", "2", ""), ent(17, "cWagon", "RV\\w.xml", "3", ""), ent(20, "cEngine", "RV\\s.xml", "4", ""), ent(23, "cTender", "RV\\t.xml", "5", "")], &with_index(&driver(29, 1, &["1", "2", "3", "4", "5"]), "0"));
    let x = format!("<cRecordSet>\n{r}\n</cRecordSet>\n");
    assert!(set_driven_engine(&x, 1, 4).unwrap().contains(">1</DriverEngineIndex>"));
    assert_eq!(set_driven_engine(&x, 1, 2).unwrap_err(), DrivenRefusal::NotEngine);
}

/// [`set_driven_engine_in`] on a copy of a real scenario whose player consist has two or more locomotives (needs
/// `TS_RAILWORKS`; skipped otherwise). Only temp copies are written.
#[test]
fn driven_engine_on_a_copied_real_scenario() {
    let Some(rw) = ts_core::testenv::railworks() else { return };
    let serz = rw.join("serz64.exe");
    let Ok(routes) = std::fs::read_dir(rw.join("Content").join("Routes")) else { return };
    let base = std::env::temp_dir().join(format!("ts-driven-engine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let work = base.join("work");
    let mut tried = 0;
    let loose = routes.flatten().flat_map(|r| {
        let rid = r.file_name();
        std::fs::read_dir(r.path().join("Scenarios")).into_iter().flatten().flatten().map(move |s| (rid.clone(), s.path()))
    });
    for (route_id, scen) in loose {
        let bin = scen.join("Scenario.bin");
        if !bin.is_file() {
            continue;
        }
        tried += 1;
        if tried > 80 {
            break;
        }
        let Ok(xml) = ts_core::editor::open_document(&bin, &serz, &work) else { continue };
        let list = parse_scenario_consists(&xml);
        let Some(c) = list.iter().find(|c| c.is_player && c.vehicles.iter().filter(|v| v.kind == VehicleKind::Engine).count() >= 2) else { continue };
        let engines: Vec<usize> = c.vehicles.iter().filter(|v| v.kind == VehicleKind::Engine).map(|v| v.pos).collect();
        let route = base.join(&route_id);
        let dir = route.join("Scenarios").join("copy");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(&bin, dir.join("Scenario.bin")).unwrap();
        // drive the last engine, unless it already is the driven one: then the first
        let last = *engines.last().unwrap();
        let target = match set_driven_engine(&xml, c.index, last) {
            Err(DrivenRefusal::AlreadyDriven) => engines[0],
            _ => last,
        };
        assert_eq!(set_driven_engine_in(&route, "copy", c.index, target, &serz, &work).unwrap(), Ok(()));
        let now = ts_core::editor::open_document(&dir.join("Scenario.bin"), &serz, &work).unwrap();
        assert_eq!(set_driven_engine(&now, c.index, target).unwrap_err(), DrivenRefusal::AlreadyDriven, "read back: {}", scen.display());
        let after = parse_scenario_consists(&now);
        assert_eq!(after.iter().map(|c| c.vehicles.len()).collect::<Vec<_>>(), list.iter().map(|c| c.vehicles.len()).collect::<Vec<_>>());
        assert!(dir.join("Scenario.bin.bak").is_file());
        let _ = std::fs::remove_dir_all(&base);
        return;
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn deletes_one_vehicle_and_nothing_else() {
    let x = scenario();
    let (out, empty) = delete_vehicle(&x, 2, 2, Some(&BlueprintRef { provider: "p".into(), product: "q".into(), id: "rv/W.xml".into() })).unwrap();
    assert!(!empty);
    let after = parse_scenario_consists(&out);
    assert_eq!(after[1].vehicles.len(), 1);
    assert!(!out.contains("2002</UniqueNumber>"));
    assert!(out.contains("<e d:type=\"cDeltaString\">2002</e>"), "InitialRV is not adjusted");
    assert_eq!(out.len(), x.len() - (ent(24, "cWagon", "RV\\w.xml", "2002", "").len() + 1), "with its line break");
    // refusals
    assert_eq!(delete_vehicle(&x, 1, 1, None).unwrap_err(), VehicleDeleteRefusal::UnclearIndex, "no DriverEngineIndex");
    assert_eq!(delete_vehicle(&x, 3, 1, None).unwrap_err(), VehicleDeleteRefusal::LastOfDriven);
    assert_eq!(delete_vehicle(&x, 2, 7, None).unwrap_err(), VehicleDeleteRefusal::NotFound);
    let other = BlueprintRef { provider: "P".into(), product: "Q".into(), id: "RV\\other.xml".into() };
    assert_eq!(delete_vehicle(&x, 2, 2, Some(&other)).unwrap_err(), VehicleDeleteRefusal::Mismatch);
    // the player's wagon may go; a loose consist may become empty
    assert!(delete_vehicle(&x, 1, 2, None).is_ok());
    let (one, e1) = delete_vehicle(&x, 4, 1, None).unwrap();
    assert!(!e1);
    let (none, e2) = delete_vehicle(&one, 4, 1, None).unwrap();
    assert!(e2);
    assert_eq!(parse_scenario_consists(&none).len(), 4);
    assert_eq!(delete_empty_consists(&none).1, 1);
}

#[test]
fn loading_flips_every_unloaded_cargo_component() {
    let (out, n) = load_wagons(&scenario());
    assert_eq!(n, 7);
    assert!(!out.contains("eFalse"));
    assert_eq!(unload_wagons(&out).1, 7);
}

#[test]
fn saved_consist_round_trip() {
    let x = scenario();
    assert_eq!(saved_consist_text(&x, 2, "AI", "route-1").unwrap_err(), SaveRefusal::HasDriver);
    assert_eq!(saved_consist_text(&x, 9, "x", "route-1").unwrap_err(), SaveRefusal::NoConsist);
    let text = saved_consist_text(&x, 4, "Güter\tzug", "route-1").unwrap();
    assert!(text.starts_with(&format!("{SAVED_CONSIST_HEADER}\troute=route-1\tname=Güter zug\tvehicles=2\n")));
    let saved = parse_saved_consist(&text).unwrap();
    assert_eq!((saved.name.as_str(), saved.route.as_str(), saved.vehicles), ("Güter zug", "route-1", 2));
    assert!(parse_saved_consist("<cConsist/>").is_none());
    assert!(parse_saved_consist(&text.replace("<d:nil/>", "<cDriver>x</cDriver>")).is_none(), "no driver in a saved consist");

    // insert into the same scenario: verbatim copy at the end, colliding d:ids renumbered
    let ins = insert_consist(&x, &saved.fragment).unwrap();
    let list = parse_scenario_consists(&ins.xml);
    assert_eq!(list.len(), 5);
    assert!(!list[4].has_driver && !list[4].is_player);
    let sig = |c: &ScenarioConsist| c.vehicles.iter().map(|v| (v.blueprint.path(), v.number.clone(), v.flipped)).collect::<Vec<_>>();
    assert_eq!(sig(&list[4]), sig(&list[3]));
    assert_eq!(ins.renumbered, 7, "consist, 2 entities with 2 parts each");
    let ids = ts_core::swap_fixup::used_ids(&ins.xml);
    assert_eq!(ins.xml.matches("d:id=\"").count(), ids.len(), "no d:id twice");
    assert!(ins.xml.contains("</Record>\n\t<Record>\n\t\t<cConsist d:id=\"100000000\">"), "own record, same layout");
    assert!(ins.xml.ends_with("</Record>\n</cRecordSet>\n"));
    // the products it needs: the vehicles' and the reskin's
    assert_eq!(blueprint_sets(&saved.fragment), vec![("P".to_string(), "Q".to_string()), ("R".to_string(), "S".to_string())]);
    // a scenario without consists, or a fragment with a driver, is refused
    assert!(insert_consist("<cRecordSet></cRecordSet>", &saved.fragment).is_none());
    let (a, b) = (x.find("<cConsist d:id=\"20\"").unwrap(), x.find("</cConsist>\n\t</Record>\n\t<Record>\n\t\t<cConsist d:id=\"30\"").unwrap());
    assert!(insert_consist(&x, &x[a..b + "</cConsist>".len()]).is_none());
}

#[test]
fn saved_consist_files_in_a_folder() {
    let dir = std::env::temp_dir().join(format!("ts-saved-consists-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let x = scenario();
    let text = saved_consist_text(&x, 4, "Kies: 2/3", "route-1").unwrap();
    assert_eq!(saved_consist_file_name("Kies: 2/3").as_deref(), Some("Kies_ 2_3.txt"));
    assert!(saved_consist_file_name(" .. ").is_none());
    let file = write_saved_consist(&dir, "Kies: 2/3", &text, false).unwrap();
    assert!(write_saved_consist(&dir, "Kies: 2/3", &text, false).is_err(), "no silent overwrite");
    write_saved_consist(&dir, "Kies: 2/3", &text, true).unwrap();
    std::fs::write(dir.join("junk.txt"), "not a consist").unwrap();
    let list = list_saved_consists(&dir);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].1.name, "Kies: 2/3");
    let outside = std::env::temp_dir().join(format!("ts-saved-outside-{}.txt", std::process::id()));
    std::fs::write(&outside, "x").unwrap();
    assert!(delete_saved_consist(&dir, &outside).is_err());
    let _ = std::fs::remove_file(&outside);
    delete_saved_consist(&dir, &file).unwrap();
    assert!(list_saved_consists(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The file wrappers on a copy of a real scenario (needs `TS_RAILWORKS`; skipped otherwise). Nothing of the
/// installation is written: the scenario is copied into a temp route first.
#[test]
fn wrappers_on_a_copied_real_scenario() {
    let Some(rw) = ts_core::testenv::railworks() else { return };
    let serz = rw.join("serz64.exe");
    let Ok(routes) = std::fs::read_dir(rw.join("Content").join("Routes")) else { return };
    // the first scenario with a loose Scenario.bin and ScenarioProperties.xml; each step runs only if it has a fitting consist
    let found = routes.flatten().find_map(|r| {
        std::fs::read_dir(r.path().join("Scenarios")).ok()?.flatten().find_map(|s| {
            let bin = s.path().join("Scenario.bin");
            let props = s.path().join("ScenarioProperties.xml");
            (bin.is_file() && props.is_file()).then_some((r.file_name(), bin, props))
        })
    });
    let Some((route_id, bin, props)) = found else { return };
    let base = std::env::temp_dir().join(format!("ts-consist-edits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let route = base.join(&route_id);
    let dir = route.join("Scenarios").join("copy");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&bin, dir.join("Scenario.bin")).unwrap();
    std::fs::copy(&props, dir.join("ScenarioProperties.xml")).unwrap();
    let work = base.join("work");
    let xml = ts_core::editor::open_document(&dir.join("Scenario.bin"), &serz, &work).unwrap();
    let list = parse_scenario_consists(&xml);
    load_wagons_in(&route, "copy", &serz, &work).unwrap();
    if let Some(c) = list.iter().find(|c| c.has_driver && !c.is_player && c.vehicles.iter().any(|v| v.kind == VehicleKind::Engine)) {
        assert_eq!(set_player_consist_in(&route, "copy", c.index, &serz, &work).unwrap().is_ok(), true);
        let now = parse_scenario_consists(&ts_core::editor::open_document(&dir.join("Scenario.bin"), &serz, &work).unwrap());
        assert_eq!(now.iter().filter(|x| x.is_player).map(|x| x.index).collect::<Vec<_>>(), vec![c.index]);
    }
    if let Some(c) = list.iter().find(|c| !c.has_driver && !c.vehicles.is_empty()) {
        let text = saved_consist_text(&xml, c.index, "t", &route_id.to_string_lossy()).unwrap();
        let saved = parse_saved_consist(&text).unwrap();
        let r = insert_saved_consist_in(&route, "copy", &saved, &serz, &work).unwrap();
        let now = parse_scenario_consists(&ts_core::editor::open_document(&dir.join("Scenario.bin"), &serz, &work).unwrap());
        assert_eq!((now.len(), r.index), (list.len() + 1, list.len() + 1));
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// The computer's trains are not protected like the player's: any locomotive but the only one can go.
#[test]
fn an_ai_train_may_lose_its_driven_loco() {
    // the rear loco (engine 1) is the driven one: removing it leaves the front one as the driven one
    let x = wwlwwl(0, "1");
    let (out, _) = delete_vehicle(&x, 1, 6, None).unwrap();
    assert_eq!(driven_index(&out), "0");
    let front = wwlwwl(0, "0");
    assert_eq!(driven_index(&delete_vehicle(&front, 1, 3, None).unwrap().0), "0");
    assert_eq!(delete_vehicle(&out, 1, 3, None).unwrap_err(), VehicleDeleteRefusal::OnlyEngine);
    // an index out of range is left as it is instead of blocking the delete
    assert_eq!(driven_index(&delete_vehicle(&wwlwwl(0, "7"), 1, 6, None).unwrap().0), "0");
}
