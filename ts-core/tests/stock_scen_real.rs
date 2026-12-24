//! Stock per scenario on one real route. Skipped when RailWorks is not installed.
use std::path::PathBuf;
use ts_core::tools::stock_of_route_scenarios;
use ts_core::AssetIndex;

#[test]
fn rows_per_scenario() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let route = rw.join("Content").join("Routes").join("47b6f7ad-85b8-667f-975a-5aeb7c18d28c");
    if !rw.join("serz64.exe").is_file() || !route.is_dir() {
        eprintln!("skipped");
        return;
    }
    let index = AssetIndex::scan(&rw.join("Assets")).unwrap();
    let t = std::time::Instant::now();
    let rows = stock_of_route_scenarios(&route, &index, &rw.join("serz64.exe"), &std::env::temp_dir().join("ts-tools-scenstock-work"));
    let errors = rows.iter().filter(|r| r.contains(",ERROR ")).count();
    let missing = rows.iter().filter(|r| r.ends_with(",missing")).count();
    eprintln!("{} rows, {errors} errors, {missing} missing, {:?}; first: {:?}", rows.len(), t.elapsed(), rows.first());
    for r in rows.iter().filter(|r| r.contains(",ERROR ")).take(3) { eprintln!("{r}"); }
    assert!(rows.len() > 50);
}
