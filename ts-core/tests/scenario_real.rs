//! Reads the consists of a real scenario. Skipped when RailWorks or the route is missing.
use std::path::PathBuf;
use ts_core::scenario_consists::read_scenario_consists;

#[test]
fn reads_a_real_scenario() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let route = rw.join("Content").join("Routes").join("47b6f7ad-85b8-667f-975a-5aeb7c18d28c");
    let folder = "03619995-64a8-41fa-bf8f-f97e56385424";
    if !rw.join("serz64.exe").is_file() || !route.join("Scenarios").join(folder).is_dir() {
        eprintln!("skipped");
        return;
    }
    let work = std::env::temp_dir().join("ts-tools-scen-real");
    let list = read_scenario_consists(&route, folder, &rw.join("serz64.exe"), &work).unwrap();
    assert_eq!(list.len(), 12);
    assert!(list.iter().all(|c| !c.vehicles.is_empty()));
    let first = &list[0].vehicles[0];
    eprintln!("{} #{}", first.blueprint.path(), first.number);
    assert!(!first.blueprint.path().is_empty());
    assert_eq!(list[0].vehicles[0].number, "6437956");
}
