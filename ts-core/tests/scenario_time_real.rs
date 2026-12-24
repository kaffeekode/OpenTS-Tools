//! Shifts the time of a copy of a real scenario (Timetable class, loose files). Skipped without TS_RAILWORKS.
//! Two copies sit side by side; only the shifted one may change.
use std::path::Path;
use ts_core::scenario_time::{preview_scenario_time_shift, shift_scenario_time_in, ShiftOptions};

fn values(xml: &str, tag: &str) -> Vec<String> {
    xml.split(&format!("<{tag} ")).skip(1).filter_map(|p| Some(p.split('>').nth(1)?.split('<').next()?.trim().to_string())).collect()
}

fn driver_starts(xml: &str) -> Vec<f32> {
    xml.split("<StartTime ")
        .skip(1)
        .filter(|p| p.split("</StartTime>").nth(1).is_some_and(|r| r.trim_start().starts_with("<StartSpeed")))
        .filter_map(|p| p.split('>').nth(1)?.split('<').next()?.trim().parse().ok())
        .collect()
}

fn snapshot(d: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = std::fs::read_dir(d).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap())).collect();
    v.sort();
    v
}

#[test]
fn shifts_one_real_scenario_consistently() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = rw.join("serz64.exe");
    let folder = "8c9dd4ea-cc9e-482e-8a84-f9030ea067c1";
    let src = rw.join("Content").join("Routes").join("00000037-0000-0000-0000-000000002013").join("Scenarios").join(folder);
    if !serz.is_file() || !src.join("Scenario.bin").is_file() || !src.join("ScenarioProperties.xml").is_file() {
        eprintln!("skipped");
        return;
    }
    let base = std::env::temp_dir().join(format!("ts-tools-scentime-real-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let route = base.join("route");
    for name in [folder, "sibling"] {
        let d = route.join("Scenarios").join(name);
        std::fs::create_dir_all(&d).unwrap();
        for f in ["Scenario.bin", "ScenarioProperties.xml"] {
            std::fs::copy(src.join(f), d.join(f)).unwrap();
        }
    }
    let sibling = snapshot(&route.join("Scenarios").join("sibling"));
    let dst = route.join("Scenarios").join(folder);
    let before = ts_core::editor::open_document(&dst.join("Scenario.bin"), &serz, &base.join("w0")).unwrap();
    let props_before = std::fs::read_to_string(dst.join("ScenarioProperties.xml")).unwrap();

    let opts = ShiftOptions::default();
    let preview = preview_scenario_time_shift(&route, folder, 600, opts, &serz, &base.join("w1")).unwrap();
    assert!(!dst.join("Scenario.bin.bak").exists(), "the preview writes nothing");
    let report = shift_scenario_time_in(&route, folder, 600, opts, &serz, &base.join("w2")).unwrap();
    assert_eq!(preview, report);

    let after = ts_core::editor::open_document(&dst.join("Scenario.bin"), &serz, &base.join("w3")).unwrap();
    let (b, a) = (driver_starts(&before), driver_starts(&after));
    assert_eq!(report.train_starts, b.len());
    assert_eq!(b.len(), a.len());
    for (x, y) in b.iter().zip(&a) {
        assert_eq!(*y, x + 600.0);
    }
    // the relative timetable values are unchanged
    for tag in ["DueTime", "TimingTestTime", "EarliestDepartureTime", "_iHour", "_iMinute", "_iSeconds"] {
        assert_eq!(values(&before, tag), values(&after, tag), "{tag}");
    }
    let old = ts_core::scenario_props::start_time(&props_before).unwrap();
    let props_after = std::fs::read_to_string(dst.join("ScenarioProperties.xml")).unwrap();
    assert_eq!(ts_core::scenario_props::start_time(&props_after), Some(old + 600.0));
    assert_eq!(report.scenario_start, Some((old, old + 600.0)));
    assert!(dst.join("Scenario.bin.bak").is_file() && dst.join("ScenarioProperties.xml.bak").is_file());
    assert_eq!(snapshot(&route.join("Scenarios").join("sibling")), sibling, "the sibling scenario stays byte-identical");
    let _ = std::fs::remove_dir_all(&base);
}
