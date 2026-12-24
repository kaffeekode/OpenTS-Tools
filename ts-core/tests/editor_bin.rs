//! Opens and saves a real `.bin` through serz64. Skipped when RailWorks or the sample is missing.
use std::path::PathBuf;
use ts_core::editor::{open_document, replace_all, save_document};

#[test]
fn bin_round_trip_with_an_edit() {
    let Some(serz) = ts_core::testenv::railworks().map(|p| p.join("serz64.exe")) else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let sample = std::env::temp_dir().join("ts-rt").join("out.bin");
    if !serz.is_file() || !sample.is_file() {
        eprintln!("skipped: serz64 or sample missing");
        return;
    }
    let dir = std::env::temp_dir().join("ts-tools-bin-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let copy = dir.join("t.bin");
    std::fs::copy(&sample, &copy).unwrap();
    let text = open_document(&copy, &serz, &dir.join("w")).unwrap();
    assert!(text.contains("GSi_COOP"));
    let (edited, n) = replace_all(&text, "GSi_COOP", "GSi_COOQ", true);
    assert!(n >= 1);
    save_document(&copy, &edited, &serz, &dir.join("w")).unwrap();
    assert!(dir.join("t.bin.bak").is_file());
    let again = open_document(&copy, &serz, &dir.join("w")).unwrap();
    assert!(again.contains("GSi_COOQ") && !again.contains("GSi_COOP"));
}
