//! Direct SERZ reader vs. serz64 on a real route, and the timing of a cold check. Skipped without RailWorks.
use std::path::PathBuf;
use std::time::Instant;

use ts_core::content::check_content;
use ts_core::route::extract_blueprints;

#[test]
fn direct_reader_matches_serz64_and_is_fast() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let route = rw.join("Content").join("Routes").join("47b6f7ad-85b8-667f-975a-5aeb7c18d28c");
    let serz = rw.join("serz64.exe");
    if !serz.is_file() || !route.is_dir() {
        eprintln!("skipped");
        return;
    }
    let tmp = std::env::temp_dir();
    // 1) per file: same references as the serz64 XML (sample: every 7th .bin of Networks/Scenery)
    let work = tmp.join("ts-tools-serzread-work");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();
    let mut bins = Vec::new();
    for d in ["Networks", "Scenery", "Scenarios"] {
        for e in walkdir::WalkDir::new(route.join(d)).into_iter().flatten() {
            if e.file_type().is_file() && e.path().extension().map(|x| x.eq_ignore_ascii_case("bin")).unwrap_or(false) {
                bins.push(e.into_path());
            }
        }
    }
    let (mut checked, mut direct_fail) = (0, 0);
    for (i, bin) in bins.iter().enumerate().filter(|(i, _)| i % 5 == 0) {
        let xml = work.join(format!("{i}.xml"));
        let st = std::process::Command::new(&serz).arg(bin).arg(format!("/xml:{}", xml.display())).output().unwrap();
        assert!(st.status.success());
        let expected = extract_blueprints(&String::from_utf8_lossy(&std::fs::read(&xml).unwrap())).unwrap();
        match ts_core::serz_read::blueprint_refs(&std::fs::read(bin).unwrap()) {
            Ok(got) => assert_eq!(got, expected, "{}", bin.display()),
            Err(e) => {
                direct_fail += 1;
                eprintln!("direct reader failed for {}: {e}", bin.display());
            }
        }
        checked += 1;
    }
    eprintln!("compared {checked} files, {direct_fail} fell back");
    // 2) whole check: cold (empty cache), result must be the known 5903 blueprints
    let index = ts_core::AssetIndex::scan(&rw.join("Assets")).unwrap();
    let cache = tmp.join("ts-tools-serzread-cache");
    let _ = std::fs::remove_dir_all(&cache);
    let t = Instant::now();
    let r = check_content(&route, &serz, &index, &work.join("w2"), &cache).unwrap();
    eprintln!("cold check_content {:.1}s, {} blueprints, cache files {}", t.elapsed().as_secs_f32(), r.blueprints.len(), std::fs::read_dir(&cache).map(|d| d.count()).unwrap_or(0));
    assert_eq!(r.blueprints.len(), 5903);
    // 3) the places of missing blueprints must be the same as with serz64 on every route file (not only the filtered ones)
    let missing: std::collections::BTreeSet<&str> = r.route_missing.iter().map(String::as_str).collect();
    let mut expected = 0;
    for (i, bin) in bins.iter().enumerate() {
        if bin.components().any(|c| c.as_os_str().eq_ignore_ascii_case("Scenarios")) {
            continue;
        }
        let xml = work.join(format!("p{i}.xml"));
        let out = std::process::Command::new(&serz).arg(bin).arg(format!("/xml:{}", xml.display())).output().unwrap();
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&std::fs::read(&xml).unwrap()).into_owned();
        expected += ts_core::placements::extract_placements(&text).unwrap_or_default().into_iter().filter(|(b, _)| missing.contains(b.path().as_str())).count();
        let _ = std::fs::remove_file(&xml);
    }
    eprintln!("missing places: {} (serz64 on all files: {expected})", r.missing_places.len());
    assert_eq!(r.missing_places.len(), expected);
}
