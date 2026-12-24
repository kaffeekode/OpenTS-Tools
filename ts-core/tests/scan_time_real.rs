//! Prints how long an index scan of the real Assets folder takes. Skipped without RailWorks.
use std::path::PathBuf;
use std::time::Instant;

#[test]
fn scan_time() {
    let Some(assets) = ts_core::testenv::railworks().map(|p| p.join("Assets")) else { eprintln!("skipped: set TS_RAILWORKS"); return };
    if !assets.is_dir() {
        eprintln!("skipped");
        return;
    }
    let t = Instant::now();
    let idx = ts_core::AssetIndex::scan(&assets).unwrap();
    eprintln!("scan: {:.1}s, {} entries, {} archives", t.elapsed().as_secs_f32(), idx.len(), idx.archive_count());
}

#[test]
fn check_time() {
    use ts_core::content::check_content;
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let route = rw.join("Content").join("Routes").join("47b6f7ad-85b8-667f-975a-5aeb7c18d28c");
    if !rw.join("serz64.exe").is_file() || !route.is_dir() {
        eprintln!("skipped");
        return;
    }
    let tmp = std::env::temp_dir();
    let t = Instant::now();
    let index = ts_core::AssetIndex::scan(&rw.join("Assets")).unwrap();
    let t_index = t.elapsed().as_secs_f32();
    let t = Instant::now();
    let r = check_content(&route, &rw.join("serz64.exe"), &index, &tmp.join("ts-tools-time-work"), &tmp.join("ts-tools-time-cache")).unwrap();
    eprintln!("index {t_index:.1}s, check_content {:.1}s, {} blueprints", t.elapsed().as_secs_f32(), r.blueprints.len());
}
