//! Opt-in: writes a marker set into a temporary Assets folder with the real serz64 and reads it back.
use std::path::PathBuf;

#[test]
fn writes_a_marker_set_that_reads_back() {
    let Some(rw) = std::env::var_os("TS_RAILWORKS").map(PathBuf::from) else { return };
    let base = std::env::temp_dir().join("ts-tools-markerset-test");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("Assets").join("P").join("Q")).unwrap();
    let (assets, serz, work) = (base.join("Assets"), rw.join("serz64.exe"), base.join("work"));
    let rows = ts_core::markers::parse_markers_csv("Start,7.1,50.3\r\nEnd,7.2,50.4\r\n").unwrap();
    let write = || ts_core::markers::write_marker_set(&assets, "P", "Q", "Line", &rows, Some([1.0, 0.0, 0.0, 0.0]), &serz, &work);
    let bin = write().unwrap();
    let xml = ts_core::editor::open_document(&bin, &serz, &work).unwrap();
    assert!(xml.contains("P\\Q\\RouteMarkers\\Line</CsvFile>") && xml.contains(">1</Red>"));
    assert!(bin.with_extension("dcsv").is_file());
    assert!(write().is_err(), "nothing is overwritten");
    let _ = std::fs::remove_dir_all(&base);
}
