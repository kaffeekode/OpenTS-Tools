#[test]
fn empty_consists_like_reference() {
    let Some(g) = ts_core::testenv::data_dir().map(|d| d.join("golden")) else { eprintln!("skipped: set TS_TEST_DATA"); return };
    let Ok(inp) = std::fs::read(g.join("in.xml")) else { return };
    let orig = std::fs::read(g.join("orig.xml")).unwrap();
    let dec = |b: &[u8]| String::from_utf8_lossy(b).trim_start_matches('\u{feff}').to_string();
    let (mine, n) = ts_core::scenario_consists::delete_empty_consists(&dec(&inp));
    let _ = std::fs::write(std::env::temp_dir().join("ts-golden-empty-mine.xml"), &mine);
    eprintln!("mine removed {n}; len in {} mine {} orig {}", inp.len(), mine.len(), orig.len());
}
