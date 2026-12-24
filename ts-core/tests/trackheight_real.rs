//! Raise/lower on a copy of a real tracks.bin. Skipped without RailWorks.
use std::path::PathBuf;
use ts_core::trackheight::raise_lower_track;

fn heights(serz: &PathBuf, bin: &PathBuf, out: &PathBuf) -> Vec<f32> {
    let st = std::process::Command::new(serz).arg(bin).arg(format!("/xml:{}", out.display())).output().unwrap();
    assert!(st.status.success());
    let t = String::from_utf8_lossy(&std::fs::read(out).unwrap()).into_owned();
    t.split("<_height ").skip(1).take(2000).filter_map(|p| p.split('>').nth(1)?.split('<').next()?.trim().parse().ok()).collect()
}

#[test]
fn lowers_a_real_track_file() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = rw.join("serz64.exe");
    let src = rw.join("Content").join("Routes").join("47b6f7ad-85b8-667f-975a-5aeb7c18d28c").join("Networks").join("tracks.bin");
    if !serz.is_file() || !src.is_file() {
        eprintln!("skipped");
        return;
    }
    let base = std::env::temp_dir().join("ts-tools-trackheight-test");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("route").join("Networks")).unwrap();
    let copy = base.join("route").join("Networks").join("tracks.bin");
    std::fs::copy(&src, &copy).unwrap();
    let before = heights(&serz, &copy, &base.join("b.xml"));
    let n = raise_lower_track(&base.join("route"), &serz, &base.join("work"), -0.25, true).unwrap().0;
    assert!(n > 1000);
    let after = heights(&serz, &copy, &base.join("a.xml"));
    assert_eq!(before.len(), after.len());
    for (b, a) in before.iter().zip(&after) {
        assert!((a - (b - 0.25)).abs() < 1e-3, "{b} -> {a}");
    }
    assert!(base.join("route").join("Networks").join("tracks.bin.bak").is_file());
}
