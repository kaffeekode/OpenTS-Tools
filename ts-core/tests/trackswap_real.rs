//! Swap track type on a copy of a real Tracks.bin (opt-in, needs TS_RAILWORKS; writes only to temp).
use std::path::Path;
use ts_core::route::BlueprintRef;
use ts_core::trackswap::{scan_route, swap_route};

fn find_tracks(rw: &Path) -> Option<std::path::PathBuf> {
    for r in std::fs::read_dir(rw.join("Content").join("Routes")).ok()?.flatten() {
        let p = r.path().join("Networks").join("Tracks.bin");
        if p.is_file() && std::fs::metadata(&p).map(|m| m.len() < 6_000_000).unwrap_or(false) {
            return Some(p);
        }
    }
    None
}

#[test]
fn swaps_a_track_type_in_a_real_tracks_file() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = rw.join("serz64.exe");
    let Some(src) = find_tracks(&rw).filter(|_| serz.is_file()) else { eprintln!("skipped"); return };
    let base = std::env::temp_dir().join("ts-tools-trackswap-test");
    let _ = std::fs::remove_dir_all(&base);
    let route = base.join("route");
    std::fs::create_dir_all(route.join("Networks")).unwrap();
    std::fs::copy(&src, route.join("Networks").join("Tracks.bin")).unwrap();
    let work = base.join("work");

    let types = scan_route(&route, &serz, &work).unwrap();
    assert!(!types.is_empty(), "a route has track types");
    let first = types[0].clone();
    let to = BlueprintRef { provider: "Test".into(), product: "Prod".into(), id: "RailNetwork\\Track\\Swapped_Track.xml".into() };
    let done = swap_route(&route, &serz, &work, &first.blueprint, &to, first.count).unwrap();
    assert_eq!(done.replaced, first.count);
    assert!(done.backup.is_file());
    let after = scan_route(&route, &serz, &work).unwrap();
    assert!(!after.iter().any(|t| t.blueprint.id.eq_ignore_ascii_case(&first.blueprint.id) && t.blueprint.provider.eq_ignore_ascii_case(&first.blueprint.provider)));
    assert_eq!(after.iter().find(|t| t.blueprint == to).map(|t| t.count), Some(first.count));
    // the sum of all entries stays the same
    assert_eq!(types.iter().map(|t| t.count).sum::<usize>(), after.iter().map(|t| t.count).sum::<usize>());
    // a stale preview count is refused and nothing changes
    assert!(swap_route(&route, &serz, &work, &to, &first.blueprint, first.count + 1).is_err());
}
