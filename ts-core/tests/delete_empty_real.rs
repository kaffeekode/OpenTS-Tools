//! Deletes empty consists in a copy of a real scenario that has some. Skipped without RailWorks or such a scenario.
use std::path::PathBuf;
use ts_core::scenario_consists::{parse_scenario_consists, read_scenario_consists};
use ts_core::scenario_props::delete_empty_consists_in;

#[test]
fn removes_empty_consists_from_a_real_scenario_copy() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = rw.join("serz64.exe");
    let routes = rw.join("Content").join("Routes");
    if !serz.is_file() || !routes.is_dir() {
        eprintln!("skipped");
        return;
    }
    let work = std::env::temp_dir().join("ts-tools-delempty-scan");
    let mut found = None;
    'outer: for r in std::fs::read_dir(&routes).unwrap().flatten() {
        let sd = r.path().join("Scenarios");
        let Ok(rd) = std::fs::read_dir(&sd) else { continue };
        for s in rd.flatten() {
            if !s.path().join("Scenario.bin").is_file() {
                continue;
            }
            let folder = s.file_name().to_string_lossy().into_owned();
            if let Ok(list) = read_scenario_consists(&r.path(), &folder, &serz, &work) {
                if list.iter().any(|c| c.vehicles.is_empty()) {
                    found = Some((r.path(), folder, list.len(), list.iter().filter(|c| c.vehicles.is_empty()).count()));
                    break 'outer;
                }
            }
        }
    }
    let Some((route, folder, total, empty)) = found else {
        eprintln!("no scenario with empty consists found - skipped");
        return;
    };
    eprintln!("using {} / {folder}: {total} consists, {empty} empty", route.display());
    let base = std::env::temp_dir().join("ts-tools-delempty-test");
    let _ = std::fs::remove_dir_all(&base);
    let dst = base.join("route").join("Scenarios").join(&folder);
    std::fs::create_dir_all(&dst).unwrap();
    std::fs::copy(route.join("Scenarios").join(&folder).join("Scenario.bin"), dst.join("Scenario.bin")).unwrap();
    let n = delete_empty_consists_in(&base.join("route"), &folder, &serz, &base.join("work")).unwrap();
    assert_eq!(n, empty);
    assert!(dst.join("Scenario.bin.bak").is_file());
    let list = read_scenario_consists(&base.join("route"), &folder, &serz, &base.join("w2")).unwrap();
    assert_eq!(list.len(), total - empty);
    assert!(list.iter().all(|c| !c.vehicles.is_empty()));
    let _ = parse_scenario_consists("");
}
