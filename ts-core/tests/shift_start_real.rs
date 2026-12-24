//! Shifts service start times in a copy of a real Scenario.bin. Skipped without RailWorks.
use std::path::PathBuf;
use ts_core::scenario_props::{edit_trains_in, Trains};

fn starts(serz: &PathBuf, bin: &PathBuf, out: &PathBuf) -> Vec<f32> {
    let st = std::process::Command::new(serz).arg(bin).arg(format!("/xml:{}", out.display())).output().unwrap();
    assert!(st.status.success());
    let t = String::from_utf8_lossy(&std::fs::read(out).unwrap()).into_owned();
    t.split("<StartTime ").skip(1).filter(|p| p.split("</StartTime>").nth(1).map(|r| r.trim_start().starts_with("<StartSpeed")).unwrap_or(false)).filter_map(|p| p.split('>').nth(1)?.split('<').next()?.trim().parse().ok()).collect()
}

#[test]
fn shifts_real_service_start_times() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = rw.join("serz64.exe");
    let route = rw.join("Content").join("Routes").join("00000037-0000-0000-0000-000000002013");
    let folder = "8c9dd4ea-cc9e-482e-8a84-f9030ea067c1";
    let src = route.join("Scenarios").join(folder).join("Scenario.bin");
    if !serz.is_file() || !src.is_file() {
        eprintln!("skipped");
        return;
    }
    let base = std::env::temp_dir().join("ts-tools-shift-test");
    let _ = std::fs::remove_dir_all(&base);
    let dst = base.join("route").join("Scenarios").join(folder);
    std::fs::create_dir_all(&dst).unwrap();
    std::fs::copy(&src, dst.join("Scenario.bin")).unwrap();
    let before = starts(&serz, &dst.join("Scenario.bin"), &base.join("b.xml"));
    assert!(!before.is_empty());
    let n = edit_trains_in(&base.join("route"), folder, Trains::All, Some(600.0), None, &serz, &base.join("work")).unwrap();
    assert_eq!(n, before.len());
    assert_eq!(before.len(), 17);
    let after = starts(&serz, &dst.join("Scenario.bin"), &base.join("a.xml"));
    for (b, a) in before.iter().zip(&after) {
        assert_eq!(*a, (b + 600.0).rem_euclid(86400.0));
    }
    assert!(dst.join("Scenario.bin.bak").is_file());
}
