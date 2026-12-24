//! Finds a known object in a real route. Skipped when RailWorks is not installed.
use std::path::PathBuf;
use ts_core::content::find_objects;

#[test]
fn finds_the_coop_building_with_its_tile() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let route = rw.join("Content").join("Routes").join("47b6f7ad-85b8-667f-975a-5aeb7c18d28c");
    if !rw.join("serz64.exe").is_file() || !route.is_dir() {
        eprintln!("skipped");
        return;
    }
    let tmp = std::env::temp_dir();
    let hits = find_objects(&route, &rw.join("serz64.exe"), &tmp.join("ts-tools-find-work"), &tmp.join("ts-tools-cache"), "gsi_coop", 50).unwrap();
    eprintln!("{} hits", hits.len());
    assert!(!hits.is_empty());
    let h = hits.iter().find(|h| h.file == "-000047+000008.bin").expect("the missing COOP sits on this tile");
    let p = h.position.unwrap();
    assert_eq!((p.tile_x, p.tile_z), (-47, 8));
}
