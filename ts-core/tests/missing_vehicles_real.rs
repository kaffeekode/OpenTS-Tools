//! Missing-vehicle detection against a real install (read only). Skipped without `TS_RAILWORKS`.
//!
//! * the direct read of `Scenario.bin` finds the same vehicles, in the same order, as the `serz64` conversion;
//! * the missing groups from the direct read have the same blueprints and counts as those over the parsed consists;
//! * every vehicle of the vehicle cache (read for the base content provider) counts as installed.
use ts_core::scenario_consists::{read_scenario_bin, read_scenario_consists};
use ts_core::vehicle_cache::{refresh, Paths, Progress, VehicleCache};
use ts_core::swap_plan::scenario_missing_groups;
use ts_core::vehicle_swap::{is_installed, missing_groups, missing_totals};
use ts_core::AssetIndex;

#[test]
fn missing_vehicles_agree_with_the_converted_scenarios() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let (serz, routes) = (rw.join("serz64.exe"), rw.join("Content").join("Routes"));
    if !serz.is_file() || !routes.is_dir() {
        eprintln!("skipped");
        return;
    }
    let index = AssetIndex::scan(&rw.join("Assets")).unwrap();
    let work = std::env::temp_dir().join("ts-tools-missing-real");
    let assets = rw.join("Assets");
    let paths = Paths { assets: &assets, serz: &serz, work: &work.join("cache") };
    let (cache, _) = refresh(&index, &paths, &VehicleCache::default(), vec!["Kuju".into()], false, &Progress::default());
    eprintln!("{} cached vehicles ({} only in .ap)", cache.len(), cache.vehicles().filter(|v| v.in_archive).count());
    assert!(cache.vehicles().all(|v| is_installed(&v.blueprint, &index)), "every cached vehicle is installed");

    let mut checked = 0;
    for r in ts_core::list_routes(&rw) {
        let dir = routes.join(&r.folder);
        for sc in ts_core::tools::list_scenarios(&dir, "English").into_iter().take(4) {
            let Ok(list) = read_scenario_consists(&dir, &sc.folder, &serz, &work.join("a")) else { continue };
            let bytes = read_scenario_bin(&dir, &sc.folder).unwrap();
            let direct = ts_core::serz_read::consist_vehicle_refs(&bytes).unwrap();
            let parsed: Vec<(usize, String)> = list.iter().flat_map(|c| c.vehicles.iter().map(move |v| (c.index, v.blueprint.path()))).collect();
            assert_eq!(direct.iter().map(|(c, b)| (*c, b.path())).collect::<Vec<_>>(), parsed, "{}/{}", r.folder, sc.folder);
            let groups = missing_groups(&list, |b| !is_installed(b, &index));
            let direct_groups = scenario_missing_groups(&dir, &sc.folder, &serz, &work.join("b"), &index).unwrap();
            let key = |g: &[ts_core::vehicle_swap::MissingGroup]| g.iter().map(|g| (g.blueprint.path(), g.vehicles, g.consists.clone())).collect::<Vec<_>>();
            assert_eq!(key(&direct_groups), key(&groups), "{}/{}", r.folder, sc.folder);
            let n = missing_totals(&groups).0;
            eprintln!("{}/{}: {} vehicles, {} missing in {} blueprints", r.folder, sc.folder, parsed.len(), n, groups.len());
            checked += 1;
        }
        if checked >= 12 {
            break;
        }
    }
    eprintln!("{checked} scenarios checked");
}
