//! Replace / remove scenery objects in a copy of a real tile (opt-in, needs TS_RAILWORKS; writes only to temp).
use std::path::{Path, PathBuf};
use ts_core::route::BlueprintRef;
use ts_core::substitute::{count_objects, plan_route, substitute_in_route, substitute_xml_ex, Substitution};

/// A mid-sized loose scenery tile of any installed route.
fn pick_tile(rw: &Path) -> Option<PathBuf> {
    for r in std::fs::read_dir(rw.join("Content").join("Routes")).ok()?.flatten() {
        let Ok(rd) = std::fs::read_dir(r.path().join("Scenery")) else { continue };
        for t in rd.flatten() {
            let p = t.path();
            let len = t.metadata().map(|m| m.len()).unwrap_or(0);
            if p.extension().is_some_and(|e| e == "bin") && (30_000..400_000).contains(&len) {
                return Some(p);
            }
        }
    }
    None
}

#[test]
fn removes_exactly_the_matching_objects_of_a_real_tile() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = rw.join("serz64.exe");
    let Some(tile) = pick_tile(&rw).filter(|_| serz.is_file()) else { eprintln!("skipped"); return };
    let base = std::env::temp_dir().join("ts-tools-subst-test2");
    let _ = std::fs::remove_dir_all(&base);
    let route = base.join("route");
    std::fs::create_dir_all(route.join("Scenery")).unwrap();
    let copy = route.join("Scenery").join(tile.file_name().unwrap());
    std::fs::copy(&tile, &copy).unwrap();
    let (cache, work) = (base.join("cache"), base.join("work"));

    let before = ts_core::editor::open_document(&copy, &serz, &base.join("o1")).unwrap();
    let n_before = count_objects(&before);
    assert!(n_before >= 3, "tile with several objects expected, got {n_before}");
    // the own blueprint of the last object
    let refs = ts_core::route::extract_blueprints(&before).unwrap();
    let from: BlueprintRef = refs.last().cloned().unwrap();
    let expect = substitute_xml_ex(&before, &from, &Substitution::Remove);
    assert!(expect.changed + expect.kept_nested >= 1);

    let plan = plan_route(&route, &serz, &cache, &from, &Substitution::Remove).unwrap();
    assert_eq!(plan.tiles.len(), 1);
    assert_eq!(plan.total_items(), expect.changed);
    // the preview wrote nothing
    assert!(!route.join("Scenery").join(format!("{}.bak", tile.file_name().unwrap().to_string_lossy())).exists());

    let r = substitute_in_route(&route, &serz, &work, &cache, &from, &Substitution::Remove).unwrap();
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    let after = ts_core::editor::open_document(&copy, &serz, &base.join("o2")).unwrap();
    // exactly the matching objects are gone, all others are still there
    assert_eq!(count_objects(&after), n_before - expect.changed);
    assert_eq!(substitute_xml_ex(&after, &from, &Substitution::Remove).changed, 0);
    assert!(copy.with_file_name(format!("{}.bak", copy.file_name().unwrap().to_string_lossy())).is_file());

    // a second run takes the next numbered backup
    if expect.changed > 0 && expect.kept_nested > 0 {
        let to = BlueprintRef { provider: "X".into(), product: "Y".into(), id: "Z\\z.xml".into() };
        let r2 = substitute_in_route(&route, &serz, &work, &cache, &from, &Substitution::Replace(to.clone())).unwrap();
        assert!(r2.problems.is_empty());
        let again = ts_core::editor::open_document(&copy, &serz, &base.join("o3")).unwrap();
        assert_eq!(count_objects(&again), count_objects(&after));
        assert!(ts_core::route::extract_blueprints(&again).unwrap().contains(&to));
        assert!(copy.with_file_name(format!("{}.bak1", copy.file_name().unwrap().to_string_lossy())).is_file());
    }
}
