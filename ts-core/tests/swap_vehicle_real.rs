//! Swaps a vehicle in a copy of a real scenario and reads it back. Skipped without RailWorks.
use std::path::PathBuf;
use ts_core::route::BlueprintRef;
use ts_core::scenario_consists::read_scenario_consists;
use ts_core::vehicle_swap::{swap_vehicles_in, targets_using, NewVehicle, SwapOutcome};

#[test]
fn swaps_a_vehicle_in_a_real_scenario_copy() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = rw.join("serz64.exe");
    let routes = rw.join("Content").join("Routes");
    if !serz.is_file() || !routes.is_dir() {
        eprintln!("skipped");
        return;
    }
    let work = std::env::temp_dir().join("ts-tools-swap-scan");
    for r in std::fs::read_dir(&routes).unwrap().flatten() {
        let Ok(rd) = std::fs::read_dir(r.path().join("Scenarios")) else { continue };
        for s in rd.flatten().take(3) {
            let folder = s.file_name().to_string_lossy().into_owned();
            let Ok(list) = read_scenario_consists(&r.path(), &folder, &serz, &work) else { continue };
            let Some(v) = list.iter().flat_map(|c| c.vehicles.iter()).next() else { continue };
            let old = v.blueprint.clone();
            let new = BlueprintRef { provider: "TestProv".into(), product: "TestProd".into(), id: "RailVehicles\\Test\\x.xml".into() };
            let base = std::env::temp_dir().join("ts-tools-swap-test");
            let _ = std::fs::remove_dir_all(&base);
            let dst = base.join("route").join("Scenarios").join(&folder);
            std::fs::create_dir_all(&dst).unwrap();
            std::fs::copy(r.path().join("Scenarios").join(&folder).join("Scenario.bin"), dst.join("Scenario.bin")).unwrap();
            // a blueprint that is not installed: nothing can be read from it, so only the blueprint changes
            let nv = NewVehicle { blueprint: new.clone(), name: None, mass: None, info: None };
            let out = swap_vehicles_in(&base.join("route"), &folder, &serz, &base.join("w"), &[(targets_using(&list, &old), nv)], true);
            // written, with the one warning that the new blueprint could not be read
            let SwapOutcome::WrittenWithWarnings(rep) = out else { panic!("{out:?}") };
            let n = rep.swapped;
            assert!(n > 0 && rep.problems.len() == 1 && rep.problems[0].contains("nicht lesbar"), "{:?}", rep.problems);
            let after = read_scenario_consists(&base.join("route"), &folder, &serz, &base.join("w2")).unwrap();
            let count = after.iter().flat_map(|c| c.vehicles.iter()).filter(|x| x.blueprint == new).count();
            eprintln!("{folder}: {n} vehicles swapped, {count} vehicles now new");
            assert!(count > 0);
            assert!(dst.join("Scenario.bin.bak").is_file());
            let total = after.len();
            assert!(ts_core::scenario_props::delete_consist_in(&base.join("route"), &folder, &serz, &base.join("w"), 1).unwrap());
            let rest = read_scenario_consists(&base.join("route"), &folder, &serz, &base.join("w3")).unwrap();
            eprintln!("consists {total} -> {}", rest.len());
            assert_eq!(rest.len(), total - 1);
            let u = ts_core::scenario_props::unload_wagons_in(&base.join("route"), &folder, &serz, &base.join("w")).unwrap();
            eprintln!("unloaded {u} wagons");
            assert_eq!(ts_core::scenario_props::unload_wagons_in(&base.join("route"), &folder, &serz, &base.join("w")).unwrap(), 0);
            return;
        }
    }
    eprintln!("nothing found - skipped");
}
