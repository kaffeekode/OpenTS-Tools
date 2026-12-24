//! Reads real PreLoad consists. Skipped when RailWorks is not installed.
use std::path::PathBuf;
use ts_core::consists::{check_consists_in, ConsistKind};
use ts_core::AssetIndex;

/// Source `.bin` of a discovered real consist (Assets\\<Provider>\\<Product>\\PreLoad).
fn sample_bin(rw: &std::path::Path) -> Option<PathBuf> {
    rw.join("serz64.exe").is_file().then_some(())?;
    ts_core::testenv::qd_samples().consist_bin.clone()
}

#[test]
fn reads_a_real_preload_folder() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let Some(bin) = sample_bin(&rw) else { eprintln!("skipped: no suitable consist"); return };
    let empty = std::env::temp_dir().join("ts-tools-empty-assets");
    std::fs::create_dir_all(&empty).unwrap();
    let index = AssetIndex::scan(&empty).unwrap();
    let cache = std::env::temp_dir().join("ts-tools-cache-consists-real");
    let list = check_consists_in(bin.parent().unwrap(), &rw.join("serz64.exe"), &index, &cache).unwrap();
    let me = list.iter().find(|c| c.path.file_name() == bin.file_name()).unwrap_or_else(|| panic!("{} not listed among {}", bin.display(), list.len()));
    assert_eq!(me.consist.kind, ConsistKind::Consist);
    assert!(!me.consist.vehicles.is_empty());
    for c in &list {
        // Empty index: every distinct vehicle counts as missing.
        let distinct: std::collections::HashSet<_> = c.consist.vehicles.iter().map(|v| (&v.blueprint.provider, &v.blueprint.product, &v.blueprint.id)).collect();
        assert_eq!(c.missing.len(), distinct.len(), "{}", c.path.display());
    }
}

#[test]
fn edits_and_saves_a_real_consist() {
    use ts_core::consists::save_consist;
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let Some(src) = sample_bin(&rw) else { eprintln!("skipped: no suitable consist"); return };
    if ts_core::testenv::qd_samples().consist.as_deref().and_then(ts_core::consists::parse_consist).map_or(0, |c| c.vehicles.len()) < 2 {
        eprintln!("skipped: consist has fewer than two vehicles");
        return;
    }
    let dir = std::env::temp_dir().join("ts-tools-consist-edit");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let copy = dir.join("T.bin");
    std::fs::copy(&src, &copy).unwrap();
    let serz = rw.join("serz64.exe");
    let cache = dir.join("cache");
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let index = AssetIndex::scan(&empty).unwrap();

    let mut c = check_consists_in(&dir, &serz, &index, &cache).unwrap().remove(0).consist;
    let (engine, ctype) = (c.engine_type.clone(), c.consist_type.clone());
    c.vehicles.pop();
    let last = c.vehicles.len() - 1;
    c.vehicles[last].flipped = !c.vehicles[last].flipped;
    save_consist(&copy, &serz, &dir.join("w"), "Mein Zug Ä", &c.vehicles).unwrap();
    assert!(dir.join("T.bin.bak").is_file());

    let after = check_consists_in(&dir, &serz, &index, &dir.join("cache2")).unwrap().remove(0).consist;
    assert_eq!(after.name, "Mein Zug Ä");
    assert_eq!(after.vehicles, c.vehicles);
    assert_eq!((after.engine_type, after.consist_type), (engine, ctype));
}
