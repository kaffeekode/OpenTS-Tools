//! All real .dcsv files must survive dcsv -> rows -> dcsv -> rows unchanged. Skipped without RailWorks.
use std::path::PathBuf;
use ts_core::dcsv::{parse_csv, parse_dcsv, read_dcsv_file, rows_to_csv, rows_to_dcsv};

#[test]
fn real_dcsv_files_round_trip() {
    let Some(assets) = ts_core::testenv::railworks().map(|p| p.join("Assets")) else { eprintln!("skipped: set TS_RAILWORKS"); return };
    if !assets.is_dir() {
        eprintln!("skipped");
        return;
    }
    let (mut n, mut rows_total, mut unreadable) = (0, 0, 0);
    for e in walkdir::WalkDir::new(&assets).into_iter().flatten() {
        if e.path().extension().map(|x| x.eq_ignore_ascii_case("dcsv")).unwrap_or(false) {
            let serz = assets.parent().unwrap().join("serz64.exe");
            let rows = match read_dcsv_file(e.path(), &serz, &std::env::temp_dir().join("ts-tools-dcsv")) {
                Ok(r) => r,
                Err(err) => {
                    // A few installed files are malformed (e.g. a `</CSVItem>` where `</cCSVItem>` belongs).
                    eprintln!("unreadable: {}: {err}", e.path().display());
                    unreadable += 1;
                    continue;
                }
            };
            assert_eq!(parse_dcsv(&rows_to_dcsv(&rows)).unwrap(), rows, "{}", e.path().display());
            assert_eq!(parse_csv(&rows_to_csv(&rows)).unwrap(), rows, "{}", e.path().display());
            n += 1;
            rows_total += rows.len();
        }
    }
    eprintln!("{n} dcsv files, {rows_total} rows, {unreadable} unreadable");
    assert!(n > 0 && unreadable * 50 < n + unreadable, "too many unreadable files");
}
