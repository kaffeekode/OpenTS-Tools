//! Swaps vehicles of a copy of a real scenario to their own (loose) blueprint with new wagon numbers and reads the
//! result back. Skipped without RailWorks; the install is only read, everything is written below the temp folder.
use ts_core::scenario_consists::read_scenario_consists;
use ts_core::vehicle_swap::{swap_vehicles_in_numbered, targets_using, NewVehicle, SwapOutcome};

#[test]
fn renews_numbers_in_a_real_scenario_copy() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let (serz, assets, routes) = (rw.join("serz64.exe"), rw.join("Assets"), rw.join("Content").join("Routes"));
    if !serz.is_file() || !routes.is_dir() {
        eprintln!("skipped");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("ts-tools-renumber-real-{}", std::process::id()));
    let work = tmp.join("w");
    for r in std::fs::read_dir(&routes).unwrap().flatten() {
        let Ok(rd) = std::fs::read_dir(r.path().join("Scenarios")) else { continue };
        for s in rd.flatten().take(3) {
            let folder = s.file_name().to_string_lossy().into_owned();
            if !s.path().join("Scenario.bin").is_file() {
                continue;
            }
            let Ok(list) = read_scenario_consists(&r.path(), &folder, &serz, &work) else { continue };
            // a vehicle whose blueprint is loose and has a numbering list with numbers
            let found = list.iter().flat_map(|c| c.vehicles.iter()).find_map(|v| {
                let nv = NewVehicle::read(&v.blueprint, false, None, &assets, &serz, &work);
                nv.info.as_ref().is_some_and(|i| i.numbers.len() > 1).then_some((v.blueprint.clone(), nv))
            });
            let Some((old, nv)) = found else { continue };
            let route = tmp.join("route");
            let dst = route.join("Scenarios").join(&folder);
            let _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&dst).unwrap();
            std::fs::copy(s.path().join("Scenario.bin"), dst.join("Scenario.bin")).unwrap();
            let targets = targets_using(&list, &old);
            let before: Vec<String> = list.iter().flat_map(|c| c.vehicles.iter().map(|v| v.number.clone())).collect();
            let out = swap_vehicles_in_numbered(&route, &folder, &serz, &work, &[(targets.clone(), nv.clone())], true, true);
            let rep = out.report().unwrap_or_else(|| panic!("{out:?}")).clone();
            eprintln!("{folder}: {} swapped, {} renumbered, notes {:?}", rep.swapped, rep.renumbered, rep.problems);
            assert_eq!(rep.swapped, targets.len());
            assert!(matches!(out, SwapOutcome::WrittenOk(_) | SwapOutcome::WrittenWithWarnings(_)));
            let after = read_scenario_consists(&route, &folder, &serz, &tmp.join("w2")).unwrap();
            let numbers: Vec<String> = after.iter().flat_map(|c| c.vehicles.iter().map(|v| v.number.clone())).collect();
            assert_eq!(numbers.len(), before.len());
            let list_numbers = &nv.info.as_ref().unwrap().numbers;
            let changed = numbers.iter().zip(&before).filter(|(a, b)| a != b).count();
            assert_eq!(changed, rep.renumbered, "only the renumbered vehicles changed");
            for t in &targets {
                let v = after.iter().find(|c| c.index == t.consist).unwrap().vehicles.iter().find(|v| v.pos == t.pos).unwrap();
                let was = &list.iter().find(|c| c.index == t.consist).unwrap().vehicles.iter().find(|v| v.pos == t.pos).unwrap().number;
                assert!(&v.number == was || list_numbers.contains(&v.number) || v.number.len() == 36 || v.number.len() == was.len(), "{} -> {}", was, v.number);
            }
            let _ = std::fs::remove_dir_all(&tmp);
            return;
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    eprintln!("nothing found - skipped");
}
