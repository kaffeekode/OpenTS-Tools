//! Opt-in (`TS_RAILWORKS`): puts vehicles of a scenario as a set into one of its trains and writes it, on a copy of
//! the scenario in the temp folder. Nothing in the install is written.

use std::path::{Path, PathBuf};

use ts_core::scenario_consists::{parse_scenario_consists, read_scenario_xml, ScenarioConsist, VehicleKind};
use ts_core::scenario_marks::{save_marks_in, SaveInput};
use ts_core::set_replace::{replace, Part, Place};
use ts_core::swap_plan::PendingSwaps;
use ts_core::vehicle_swap::{NewVehicle, Target};

fn dirs(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    v.sort();
    v
}

#[test]
fn a_set_in_a_copy_of_a_real_scenario_is_written_and_read_back() {
    let Some(rw) = ts_core::testenv::railworks() else { return };
    let (assets, serz) = (rw.join("Assets"), rw.join("serz64.exe"));
    let base = std::env::temp_dir().join(format!("ts_set_replace_{}", std::process::id()));
    let work = base.join("work");
    let (mut done, mut tried) = (0, 0);
    'routes: for route in dirs(&rw.join("Content").join("Routes")) {
        for scenario in dirs(&route.join("Scenarios")) {
            if done >= 3 || tried >= 60 {
                break 'routes;
            }
            if !scenario.join("Scenario.bin").is_file() || !scenario.join("ScenarioProperties.xml").is_file() {
                continue;
            }
            tried += 1;
            let folder = scenario.file_name().unwrap().to_string_lossy().into_owned();
            let copy_route = base.join("route");
            let copy = copy_route.join("Scenarios").join(&folder);
            std::fs::create_dir_all(&copy).unwrap();
            for f in ["Scenario.bin", "ScenarioProperties.xml"] {
                std::fs::copy(scenario.join(f), copy.join(f)).unwrap();
            }
            let Ok(xml) = read_scenario_xml(&copy_route, &folder, &serz, &work) else { continue };
            let list = parse_scenario_consists(&xml);
            let has = |c: &ScenarioConsist, k| c.vehicles.iter().any(|v| v.kind == k);
            let Some(train) = list.iter().find(|c| c.is_player && c.driven.is_some() && c.vehicles.len() >= 3 && has(c, VehicleKind::Engine)) else { continue };
            // the set: a locomotive and two wagons the scenario already uses, one of them turned
            let all = || list.iter().flat_map(|c| &c.vehicles);
            let Some(engine) = train.vehicles.iter().find(|v| v.kind == VehicleKind::Engine) else { continue };
            let Some(wagon) = all().find(|v| v.kind == VehicleKind::Wagon) else { continue };
            let picked = [(wagon, false), (engine, false), (wagon, true), (wagon, false)];
            let read: Vec<NewVehicle> = picked.iter().map(|(v, _)| NewVehicle::read(&v.blueprint, false, None, &assets, &serz, &work.join("bp"))).collect();
            if read.iter().any(|n| n.info.as_ref().is_none_or(|i| i.kind.is_none() || i.reskin_of.is_some())) {
                continue;
            }
            let parts: Vec<Part> = picked
                .iter()
                .zip(&read)
                .map(|((v, flipped), n)| Part { blueprint: v.blueprint.clone(), flipped: *flipped, loaded: None, kind: n.info.as_ref().and_then(|i| i.kind).unwrap(), reskin: false })
                .collect();
            let place = Place { consist: train.index, ranges: vec![(train.vehicles.iter().map(|v| v.pos).collect(), false)] };
            let (marks, out): (PendingSwaps, _) = replace(&PendingSwaps::default(), &xml, ts_core::scenario_fields::scenario_start(&copy_route, &folder), &list, &[place], &parts);
            if let Some(why) = &out[0].skip {
                println!("left out: {why:?}");
                continue;
            }
            // the same way the app writes the marks
            let jobs: Vec<(Vec<Target>, NewVehicle)> = marks.jobs().into_iter().map(|(t, b)| (t, NewVehicle::read(&b, true, None, &assets, &serz, &work.join("bp")))).collect();
            let edits = marks.edit_list();
            let added: Vec<NewVehicle> = edits.iter().flat_map(|e| &e.2.add).map(|b| NewVehicle::read(b, true, None, &assets, &serz, &work.join("bp"))).collect();
            let deletes = marks.deletions();
            let input = SaveInput { jobs: &jobs, renew_numbers: false, edits: &edits, deletes: &deletes, marks: marks.scenario(), added: &added };
            save_marks_in(&copy_route, &folder, &input, &serz, &work.join("save")).unwrap_or_else(|e| panic!("{e:?}"));
            let after = parse_scenario_consists(&read_scenario_xml(&copy_route, &folder, &serz, &work).unwrap());
            let new = &after[train.index - 1];
            let got: Vec<(String, bool)> = new.vehicles.iter().map(|v| (v.blueprint.path().to_lowercase(), v.flipped)).collect();
            let want: Vec<(String, bool)> = out[0].after.iter().map(|s| (s.blueprint.path().to_lowercase(), s.flipped)).collect();
            assert_eq!(got, want);
            assert!(new.driven.is_some(), "the player still drives a locomotive");
            assert_eq!(after.len(), list.len());
            done += 1;
        }
    }
    println!("written and read back: {done} (of {tried} scenarios looked at)");
    let _ = std::fs::remove_dir_all(&base);
}
