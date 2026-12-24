//! Compares our index.csv with the output for Assets\DTS_NL (skipped when files are absent).
#[test]
fn dts_nl_matches_the_reference() {
    let (Some(rw), Some(golden)) = (ts_core::testenv::railworks(), ts_core::testenv::data_file("original_index_DTS_NL.csv")) else { eprintln!("skipped: set TS_RAILWORKS and TS_TEST_DATA"); return };
    let serz = rw.join("serz64.exe");
    if !serz.is_file() || !rw.join("Assets").join("DTS_NL").is_dir() { return; }
    let work = std::env::temp_dir().join("ts-stock-index-test");
    let rows = ts_core::stock_index::read_provider(&rw.join("Assets").join("DTS_NL"), &serz, &work).unwrap();
    let mine = ts_core::stock_index::to_csv(&rows);
    let theirs = std::fs::read_to_string(&golden).unwrap();
    let (m, t): (Vec<_>, Vec<_>) = (mine.lines().collect(), theirs.lines().collect());
    for (i, (a, b)) in m.iter().zip(t.iter()).enumerate() { assert_eq!(a, b, "line {}", i + 1); }
    assert_eq!(m.len(), t.len());
}
